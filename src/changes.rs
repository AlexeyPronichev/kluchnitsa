//! Изменения, которые ассистент может только предложить. Применяет их пользователь
//! кнопкой на карточке; до этого база не меняется.

use anyhow::{anyhow, bail, Context, Result};

use crate::model::{Account, Vault};

#[derive(Debug, Clone)]
pub enum Change {
    /// Перенести аккаунты на текущую (последнюю) версию общего пароля.
    MoveToLatest { accounts: Vec<u64> },
    /// Новая версия общего пароля профиля в категории; перечисленные аккаунты переходят на неё.
    NewSharedVersion { person: u64, category: u64, accounts: Vec<u64>, password: String },
    /// Свой пароль аккаунта.
    SetOwnPassword { account: u64, password: String },
    AddAccount { person: u64, category: u64, service: String, url: String, login: String, password: String, note: String },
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
            Change::SetOwnPassword { account, password } => {
                let title = v.account(*account).map(|a| name(v, a)).unwrap_or_default();
                Card {
                    title: format!("Новый пароль: {title}"),
                    rows: vec!["Старый пароль останется в прошлой версии базы в папке «копии»".into()],
                    password_label: Some("Новый пароль. Проверь, что он написан точно".into()),
                    password: password.clone(),
                }
            }
            Change::AddAccount { person, category, service, url, login, password, note } => {
                let who = v.person(*person).map(|p| p.name.clone()).unwrap_or_default();
                let cat = v.category(*category).map(|c| c.name.clone()).unwrap_or_default();
                let shared = v.is_shared_category(*category);
                let mut rows = vec![format!("Сервис: {service}"), format!("Чей: {who}"), format!("Категория: {cat}")];
                if !url.is_empty() {
                    rows.push(format!("Адрес: {url}"));
                }
                if !login.is_empty() {
                    rows.push(format!("Логин: {login}"));
                }
                if !note.is_empty() {
                    rows.push(format!("Заметка: {note}"));
                }
                let latest = v.latest_version(*person, *category);
                let password_label = match (shared, latest) {
                    (true, Some(n)) => {
                        rows.push(format!("Пароль: общий «{cat}», версия v{n}"));
                        None
                    }
                    (true, None) => Some(format!("Общий пароль «{cat}» ещё не задан: впиши его")),
                    (false, _) => Some("Пароль. Проверь, что он написан точно".into()),
                };
                Card { title: format!("Добавить аккаунт «{service}»"), rows, password_label, password: password.clone() }
            }
            Change::DeleteAccount { account } => Card {
                title: format!("Удалить «{}»", v.account(*account).map(|a| name(v, a)).unwrap_or_default()),
                rows: vec!["Прошлая версия базы останется в папке «копии»".into()],
                password_label: None,
                password: String::new(),
            },
        }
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
            Change::AddAccount { person, category, service, url, login, note, .. } => {
                if v.person(*person).is_none() || v.category(*category).is_none() {
                    bail!("такого профиля или категории уже нет");
                }
                let shared = v.is_shared_category(*category);
                let mut version = None;
                if shared {
                    version = match v.latest_version(*person, *category) {
                        Some(n) => Some(n),
                        None if !password.is_empty() => Some(v.add_shared_version(*person, *category, password, now)),
                        None => bail!("впиши общий пароль для этой категории"),
                    };
                } else if password.is_empty() {
                    bail!("впиши пароль");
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
                    note: note.clone(),
                    created: now.to_string(),
                    updated: now.to_string(),
                    password_changed: now.to_string(),
                    ..Default::default()
                });
                Ok(format!("Аккаунт «{service}» добавлен"))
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
            category: untrusted,
            service: "hh.ru".into(),
            url: String::new(),
            login: "ivan@example.ru".into(),
            password: String::new(),
            note: String::new(),
        };
        assert!(c.card(&v).password_label.is_none());
        c.apply(&mut v, "", "now").unwrap();
        let a = v.accounts.iter().find(|a| a.service == "hh.ru").unwrap();
        assert_eq!(v.effective_password(a).as_deref(), Some("Paper-Kite-05"));
    }
}
