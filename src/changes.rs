//! Изменения, которые ассистент может только предложить. Применяет их пользователь
//! кнопкой на карточке; до этого база не меняется.

use anyhow::{anyhow, bail, Context, Result};

use crate::model::{Account, Category, CategoryKind, Vault};
use crate::view::PALETTE_SIZE;

/// Категория новой записи: уже есть в базе или появится вместе с записью.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Existing(u64),
    New(String),
}

impl Place {
    fn id(&self, v: &Vault) -> Option<u64> {
        match self {
            Place::Existing(id) => v.category(*id).map(|c| c.id),
            // пока карточка ждала, категорию могли создать вручную
            Place::New(name) => v.find_category_by_name(name),
        }
    }

    fn title(&self, v: &Vault) -> String {
        match (self.id(v).and_then(|id| v.category(id)), self) {
            (Some(c), _) => c.name.clone(),
            (None, Place::New(name)) => format!("{name} (новая, появится вместе с записью)"),
            (None, Place::Existing(_)) => String::new(),
        }
    }

    fn resolve(&self, v: &mut Vault) -> Result<u64> {
        if let Some(id) = self.id(v) {
            return Ok(id);
        }
        let Place::New(name) = self else { bail!("такой категории уже нет") };
        let id = v.alloc_id();
        let color = (v.categories.len() % PALETTE_SIZE as usize) as u8;
        v.categories.push(Category { id, name: name.clone(), color, kind: CategoryKind::Individual });
        Ok(id)
    }
}

/// Поле записи, которое можно поменять отдельно от пароля.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Service,
    Url,
    Login,
    Phone,
    Email,
    Note,
}

impl Field {
    /// Имена полей для инструмента модели.
    pub const ALL: [(&'static str, Field); 6] = [
        ("service", Field::Service),
        ("url", Field::Url),
        ("login", Field::Login),
        ("phone", Field::Phone),
        ("email", Field::Email),
        ("note", Field::Note),
    ];

    fn title(self, a: &Account) -> &'static str {
        match self {
            Field::Service => "Название",
            Field::Url => "Адрес",
            Field::Login if a.is_key() => "Описание",
            Field::Login => "Логин",
            Field::Phone => "Телефон",
            Field::Email => "Почта",
            Field::Note => "Заметка",
        }
    }

    pub fn get(self, a: &Account) -> &str {
        match self {
            Field::Service => &a.service,
            Field::Url => &a.url,
            Field::Login => &a.login,
            Field::Phone => &a.phone,
            Field::Email => &a.email,
            Field::Note => &a.note,
        }
    }

    fn set(self, a: &mut Account, value: &str) {
        let place = match self {
            Field::Service => &mut a.service,
            Field::Url => &mut a.url,
            Field::Login => &mut a.login,
            Field::Phone => &mut a.phone,
            Field::Email => &mut a.email,
            Field::Note => &mut a.note,
        };
        *place = value.to_string();
    }
}

#[derive(Debug, Clone)]
pub enum Change {
    /// Перенести аккаунты на текущую (последнюю) версию общего пароля.
    MoveToLatest { accounts: Vec<u64> },
    /// Новая версия общего пароля профиля в категории; перечисленные аккаунты переходят на неё.
    NewSharedVersion { person: u64, category: u64, accounts: Vec<u64>, password: String },
    /// Опечатка в уже записанном общем пароле: номер версии и аккаунты на ней остаются прежними.
    FixSharedVersion { person: u64, category: u64, version: u32, password: String },
    /// Новые значения полей записи, кроме пароля.
    EditAccount { account: u64, fields: Vec<(Field, String)> },
    /// Свой пароль аккаунта.
    SetOwnPassword { account: u64, password: String },
    AddAccount { person: u64, category: Place, service: String, url: String, login: String, password: String, phone: String, email: String, note: String },
    /// Запись с ключами: без пароля, `login` — описание лицензии.
    AddKeys { person: u64, category: Place, service: String, login: String, keys: Vec<String>, note: String },
    DeleteAccount { account: u64 },
}

/// Как изменение выглядит на карточке.
pub struct Card {
    pub title: String,
    pub rows: Vec<String>,
    /// Нужен ли пароль в поле карточки и как его подписать.
    pub password_label: Option<String>,
    pub password: String,
}

fn name(v: &Vault, a: &Account) -> String {
    let person = v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or("");
    format!("{} · {}", a.service, person)
}

fn ver(n: Option<u32>) -> String {
    n.map(|n| format!("v{n}")).unwrap_or_else(|| "без пароля".into())
}

impl Change {
    pub fn card(&self, v: &Vault) -> Card {
        match self {
            Change::MoveToLatest { accounts } => {
                let rows = accounts
                    .iter()
                    .filter_map(|id| v.account(*id))
                    .map(|a| format!("{}: {} → {}", name(v, a), ver(v.account_version(a)), ver(v.latest_version(a.person_id, a.category_id))))
                    .collect::<Vec<_>>();
                Card {
                    title: format!("Перенести на текущую версию общего пароля: {}", rows.len()),
                    rows,
                    password_label: None,
                    password: String::new(),
                }
            }
            Change::NewSharedVersion { person, category, accounts, password } => {
                let next = v.latest_version(*person, *category).unwrap_or(0) + 1;
                let cat = v.category(*category).map(|c| c.name.clone()).unwrap_or_default();
                let who = v.person(*person).map(|p| p.name.clone()).unwrap_or_default();
                let mut rows: Vec<String> = accounts
                    .iter()
                    .filter_map(|id| v.account(*id))
                    .map(|a| format!("{}: {} → v{next}", name(v, a), ver(v.account_version(a))))
                    .collect();
                if rows.is_empty() {
                    rows.push("Аккаунты пока остаются на прежней версии".into());
                }
                Card {
                    title: format!("Новый общий пароль «{cat}» ({who}): версия v{next}"),
                    rows,
                    password_label: Some("Новый пароль. Проверь, что он написан точно".into()),
                    password: password.clone(),
                }
            }
            Change::FixSharedVersion { person, category, version, password } => {
                let cat = v.category(*category).map(|c| c.name.clone()).unwrap_or_default();
                let who = v.person(*person).map(|p| p.name.clone()).unwrap_or_default();
                let n = v.accounts_on_version(*person, *category, *version);
                let current = v.shared_version_password(*person, *category, *version).unwrap_or_default();
                Card {
                    title: format!("Исправить опечатку в общем пароле «{cat}» ({who}): версия v{version}"),
                    rows: vec![
                        "Новая версия не появится, исправится сама запись".into(),
                        format!("Аккаунтов на этой версии: {n}. Исправленный пароль сразу появится у всех"),
                    ],
                    password_label: Some("Правильный пароль. Проверь, что он написан точно".into()),
                    password: if password.is_empty() { current.to_string() } else { password.clone() },
                }
            }
            Change::EditAccount { account, fields } => {
                let Some(a) = v.account(*account) else {
                    return Card { title: "Изменить запись".into(), rows: Vec::new(), password_label: None, password: String::new() };
                };
                let shown = |x: &str| if x.is_empty() { "пусто".to_string() } else { x.to_string() };
                let rows = fields
                    .iter()
                    .flat_map(|(field, value)| {
                        let (title, old) = (field.title(a), field.get(a));
                        match field {
                            Field::Note if !old.is_empty() => vec![format!("{title}: {}", shown(value)), format!("Сейчас: {old}")],
                            _ => vec![format!("{title}: {} → {}", shown(old), shown(value))],
                        }
                    })
                    .collect();
                Card { title: format!("Изменить «{}»", name(v, a)), rows, password_label: None, password: String::new() }
            }
            Change::SetOwnPassword { account, password } => {
                let title = v.account(*account).map(|a| name(v, a)).unwrap_or_default();
                Card {
                    title: format!("Новый пароль: {title}"),
                    rows: vec!["Старый пароль останется в прошлой версии базы в папке «копии»".into()],
                    password_label: Some("Новый пароль. Проверь, что он написан точно".into()),
                    password: password.clone(),
                }
            }
            Change::AddAccount { person, category, service, url, login, password, phone, email, note } => {
                let who = v.person(*person).map(|p| p.name.clone()).unwrap_or_default();
                let cat = category.title(v);
                let category = category.id(v).unwrap_or(0);
                let shared = v.is_shared_category(category);
                let mut rows = vec![format!("Сервис: {service}"), format!("Чей: {who}"), format!("Категория: {cat}")];
                if !url.is_empty() {
                    rows.push(format!("Адрес: {url}"));
                }
                if !login.is_empty() {
                    rows.push(format!("Логин: {login}"));
                }
                if !phone.is_empty() {
                    rows.push(format!("Телефон: {phone}"));
                }
                if !email.is_empty() {
                    rows.push(format!("Почта: {email}"));
                }
                if !note.is_empty() {
                    rows.push(format!("Заметка: {note}"));
                }
                let latest = v.latest_version(*person, category);
                let password_label = match (shared, latest) {
                    (true, Some(n)) => {
                        rows.push(format!("Пароль: общий «{cat}», версия v{n}"));
                        None
                    }
                    (true, None) => Some(format!("Общий пароль «{cat}» ещё не задан: впиши его")),
                    (false, _) if password.is_empty() => Some("Пароль не указан: впиши его или оставь поле пустым".into()),
                    (false, _) => Some("Пароль. Проверь, что он написан точно".into()),
                };
                Card { title: format!("Добавить аккаунт «{service}»"), rows, password_label, password: password.clone() }
            }
            Change::AddKeys { person, category, service, login, keys, note } => {
                let who = v.person(*person).map(|p| p.name.clone()).unwrap_or_default();
                let mut rows = vec![format!("Название: {service}"), format!("Чей: {who}"), format!("Категория: {}", category.title(v))];
                if !login.is_empty() {
                    rows.push(format!("Описание: {login}"));
                }
                match keys.as_slice() {
                    [one] => rows.push(format!("Ключ: {one}")),
                    many => rows.extend(many.iter().enumerate().map(|(i, k)| format!("Ключ {}: {k}", i + 1))),
                }
                if !note.is_empty() {
                    rows.push(format!("Заметка: {note}"));
                }
                let title = if keys.len() == 1 { format!("Добавить ключ «{service}»") } else { format!("Добавить ключи «{service}»: {}", keys.len()) };
                Card { title, rows, password_label: None, password: String::new() }
            }
            Change::DeleteAccount { account } => Card {
                title: format!("Удалить «{}»", v.account(*account).map(|a| name(v, a)).unwrap_or_default()),
                rows: vec!["Прошлая версия базы останется в папке «копии»".into()],
                password_label: None,
                password: String::new(),
            },
        }
    }

    /// Прежние данные пропадают из базы: перед сохранением нужна её копия.
    pub fn replaces_data(&self) -> bool {
        !matches!(self, Change::MoveToLatest { .. } | Change::NewSharedVersion { .. } | Change::AddAccount { .. } | Change::AddKeys { .. })
    }

    /// Применяет изменение. `password` — то, что стоит в поле карточки (пользователь мог поправить).
    pub fn apply(&self, v: &mut Vault, password: &str, now: &str) -> Result<String> {
        let password = password.trim();
        match self {
            Change::MoveToLatest { accounts } => {
                let mut done = Vec::new();
                for id in accounts {
                    let a = v.account(*id).context("аккаунт уже удалён")?;
                    let latest = v.latest_version(a.person_id, a.category_id).context("у категории нет общего пароля")?;
                    let service = a.service.clone();
                    let a = v.account_mut(*id).context("аккаунт уже удалён")?;
                    a.shared_version = Some(latest);
                    a.updated = now.to_string();
                    done.push(format!("{service} → v{latest}"));
                }
                Ok(format!("Перенесено: {}", done.join(", ")))
            }
            Change::NewSharedVersion { person, category, accounts, .. } => {
                if password.is_empty() {
                    bail!("впиши новый пароль");
                }
                if !v.is_shared_category(*category) {
                    bail!("у этой категории нет общего пароля");
                }
                let n = v.add_shared_version(*person, *category, password, now);
                for id in accounts {
                    let a = v.account_mut(*id).context("аккаунт уже удалён")?;
                    a.shared_version = Some(n);
                    a.updated = now.to_string();
                }
                Ok(format!("Создана версия v{n}, перенесено аккаунтов: {}", accounts.len()))
            }
            Change::FixSharedVersion { person, category, version, .. } => {
                if password.is_empty() {
                    bail!("впиши правильный пароль");
                }
                if v.shared_version_password(*person, *category, *version) == Some(password) {
                    bail!("пароль не изменился: исправь его в поле");
                }
                let n = v.fix_shared_version(*person, *category, *version, password).context("этой версии уже нет")?;
                Ok(format!("Пароль версии v{version} исправлен, аккаунтов на ней: {n}"))
            }
            Change::EditAccount { account, fields } => {
                let a = v.account_mut(*account).context("аккаунт уже удалён")?;
                for (field, value) in fields {
                    field.set(a, value);
                }
                a.updated = now.to_string();
                Ok(format!("«{}» изменён", a.service))
            }
            Change::SetOwnPassword { account, .. } => {
                if password.is_empty() {
                    bail!("впиши новый пароль");
                }
                if v.account(*account).map(|a| v.is_shared_category(a.category_id)).unwrap_or(false) {
                    bail!("у этого аккаунта общий пароль категории");
                }
                let a = v.account_mut(*account).context("аккаунт уже удалён")?;
                a.password = password.to_string();
                a.password_changed = now.to_string();
                a.updated = now.to_string();
                Ok(format!("Пароль «{}» сохранён", a.service))
            }
            Change::AddAccount { person, category, service, url, login, phone, email, note, .. } => {
                if v.person(*person).is_none() {
                    bail!("такого профиля уже нет");
                }
                let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
                if v.accounts.iter().any(|a| a.person_id == *person && !a.is_key() && same(&a.service, service) && same(&a.login, login)) {
                    bail!("запись «{service}» с таким логином уже есть");
                }
                let category = &category.resolve(v)?;
                let shared = v.is_shared_category(*category);
                let mut version = None;
                if shared {
                    version = match v.latest_version(*person, *category) {
                        Some(n) => Some(n),
                        None if !password.is_empty() => Some(v.add_shared_version(*person, *category, password, now)),
                        None => bail!("впиши общий пароль для этой категории"),
                    };
                }
                let id = v.alloc_id();
                v.accounts.push(Account {
                    id,
                    person_id: *person,
                    category_id: *category,
                    service: service.clone(),
                    url: url.clone(),
                    login: login.clone(),
                    password: if shared { String::new() } else { password.to_string() },
                    shared_version: version,
                    phone: phone.clone(),
                    email: email.clone(),
                    note: note.clone(),
                    created: now.to_string(),
                    updated: now.to_string(),
                    password_changed: now.to_string(),
                    ..Default::default()
                });
                Ok(format!("Аккаунт «{service}» добавлен"))
            }
            Change::AddKeys { person, category, service, login, keys, note } => {
                if v.person(*person).is_none() {
                    bail!("такого профиля уже нет");
                }
                if keys.is_empty() {
                    bail!("в записи нет ни одного ключа");
                }
                if let Some(a) = v.accounts.iter().find(|a| a.person_id == *person && keys.iter().all(|k| a.keys.contains(k))) {
                    bail!("эти ключи уже есть в записи «{}»", a.service);
                }
                let category_id = category.resolve(v)?;
                let id = v.alloc_id();
                v.accounts.push(Account {
                    id,
                    person_id: *person,
                    category_id,
                    service: service.clone(),
                    login: login.clone(),
                    keys: keys.clone(),
                    note: note.clone(),
                    created: now.to_string(),
                    updated: now.to_string(),
                    ..Default::default()
                });
                Ok(if keys.len() == 1 { format!("Ключ «{service}» добавлен") } else { format!("Ключи «{service}» добавлены: {}", keys.len()) })
            }
            Change::DeleteAccount { account } => {
                let service = v.account(*account).map(|a| a.service.clone()).ok_or_else(|| anyhow!("аккаунт уже удалён"))?;
                v.delete_account(*account);
                Ok(format!("«{service}» удалён"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn id(v: &Vault, service: &str) -> u64 {
        v.accounts.iter().find(|a| a.service == service).unwrap().id
    }

    #[test]
    fn move_to_latest_and_new_version() {
        let mut v = demo::vault();
        let (ozon, vk) = (id(&v, "Ozon"), id(&v, "VK"));
        let c = Change::MoveToLatest { accounts: vec![ozon, vk] };
        assert!(c.card(&v).rows[0].contains("v3 → v4"));
        c.apply(&mut v, "", "now").unwrap();
        assert!(!v.is_old(v.account(ozon).unwrap()));

        let a = v.account(ozon).unwrap().clone();
        let c = Change::NewSharedVersion { person: a.person_id, category: a.category_id, accounts: vec![ozon], password: String::new() };
        assert!(c.apply(&mut v, "  ", "now").is_err(), "пустой пароль не принимается");
        c.apply(&mut v, "Brand-New-01", "now").unwrap();
        assert_eq!(v.effective_password(v.account(ozon).unwrap()).as_deref(), Some("Brand-New-01"));
        assert!(v.is_old(v.account(vk).unwrap()));
    }

    #[test]
    fn typo_keeps_version_and_fields_change_alone() {
        let mut v = demo::vault();
        let ozon = v.account(id(&v, "Ozon")).unwrap().clone();
        let version = v.account_version(&ozon).unwrap();
        let latest = v.latest_version(ozon.person_id, ozon.category_id);
        let c = Change::FixSharedVersion { person: ozon.person_id, category: ozon.category_id, version, password: String::new() };
        let card = c.card(&v);
        assert_eq!(Some(card.password.as_str()), v.effective_password(&ozon).as_deref());
        assert!(c.apply(&mut v, &card.password, "now").is_err(), "тот же пароль — не исправление");
        c.apply(&mut v, "Copper-Fox-19", "now").unwrap();
        assert_eq!(v.effective_password(v.account(ozon.id).unwrap()).as_deref(), Some("Copper-Fox-19"));
        assert_eq!(v.latest_version(ozon.person_id, ozon.category_id), latest);

        let c = Change::EditAccount { account: ozon.id, fields: vec![(Field::Phone, "+7 900 000-13-13".into()), (Field::Note, String::new())] };
        assert!(c.card(&v).rows.iter().any(|r| r.contains("Телефон") && r.ends_with("+7 900 000-13-13")));
        c.apply(&mut v, "", "now").unwrap();
        let a = v.account(ozon.id).unwrap();
        assert_eq!((a.phone.as_str(), a.note.as_str(), a.login.as_str()), ("+7 900 000-13-13", "", ozon.login.as_str()));
        assert_eq!(a.shared_version, ozon.shared_version);
        assert!(c.replaces_data());
    }

    #[test]
    fn own_password_only_for_individual() {
        let mut v = demo::vault();
        let ozon = id(&v, "Ozon");
        assert!(Change::SetOwnPassword { account: ozon, password: String::new() }.apply(&mut v, "x", "now").is_err());
        let steam = id(&v, "Steam");
        Change::SetOwnPassword { account: steam, password: String::new() }.apply(&mut v, "New-Steam-9", "now").unwrap();
        assert_eq!(v.account(steam).unwrap().password, "New-Steam-9");
    }

    #[test]
    fn add_account_uses_shared_password() {
        let mut v = demo::vault();
        let me = v.people[0].id;
        let untrusted = v.find_category_by_name("Недоверенные").unwrap();
        let c = Change::AddAccount {
            person: me,
            category: Place::Existing(untrusted),
            service: "hh.ru".into(),
            url: String::new(),
            login: "ivan@example.ru".into(),
            password: String::new(),
            phone: "+7 900 000-12-12".into(),
            email: "ivan@example.ru".into(),
            note: String::new(),
        };
        assert!(c.card(&v).password_label.is_none());
        c.apply(&mut v, "", "now").unwrap();
        let a = v.accounts.iter().find(|a| a.service == "hh.ru").unwrap();
        assert_eq!(v.effective_password(a).as_deref(), Some("Paper-Kite-05"));
        assert_eq!((a.phone.as_str(), a.email.as_str()), ("+7 900 000-12-12", "ivan@example.ru"));
    }

    #[test]
    fn keys_come_with_new_category() {
        let mut v = demo::vault();
        let me = v.people[0].id;
        let before = v.categories.len();
        let keys = |service: &str, second: &str| Change::AddKeys {
            person: me,
            category: Place::New("Ключи".into()),
            service: service.into(),
            login: "Лицензия Premium".into(),
            keys: vec!["AAAA-1111".into(), second.into()],
            note: String::new(),
        };
        let c = keys("Антивирус", "BBBB-2222");
        let card = c.card(&v);
        assert!(card.rows.iter().any(|r| r.contains("Ключи (новая")), "{:?}", card.rows);
        assert!(card.rows.iter().any(|r| r == "Ключ 2: BBBB-2222"), "{:?}", card.rows);
        assert!(card.password_label.is_none());
        assert_eq!(v.categories.len(), before, "карточка сама ничего не создаёт");
        c.apply(&mut v, "", "now").unwrap();
        keys("Архиватор", "CCCC-3333").apply(&mut v, "", "now").unwrap();
        assert!(c.apply(&mut v, "", "now").is_err(), "вторая такая же карточка не создаёт копию");
        assert_eq!(v.categories.len(), before + 1, "вторая запись попадает в ту же категорию");
        let a = v.accounts.iter().find(|a| a.service == "Антивирус").unwrap();
        assert_eq!(a.keys.len(), 2);
        assert_eq!(v.category(a.category_id).unwrap().name, "Ключи");
    }

    #[test]
    fn account_without_password_can_be_added() {
        let mut v = demo::vault();
        let c = Change::AddAccount {
            person: v.people[0].id,
            category: Place::Existing(v.find_category_by_name("Уникальные").unwrap()),
            service: "Вход по СМС".into(),
            url: String::new(),
            login: "+7 900 000-12-12".into(),
            password: String::new(),
            phone: String::new(),
            email: String::new(),
            note: String::new(),
        };
        assert!(c.card(&v).password_label.unwrap().contains("оставь поле пустым"));
        c.apply(&mut v, "", "now").unwrap();
        assert!(v.accounts.iter().any(|a| a.service == "Вход по СМС"));
    }
}
