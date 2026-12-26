//! Экспорт базы в Excel и импорт из Excel.
//! Экспорт — полная копия: общие пароли подставлены настоящими значениями,
//! чтобы файл читался без приложения. Импорт понимает и свой экспорт, и простую
//! таблицу пользователя со столбцами вроде «Сервис / Логин / Пароль».

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use calamine::{open_workbook_auto, Data, Range, Reader};
use rust_xlsxwriter::{Format, Workbook};

use crate::model::{parse_keys, Account, BackupCode, Category, CategoryKind, Person, Vault};
use crate::totp;
use crate::view::PALETTE_SIZE;

const ACCOUNTS_SHEET: &str = "Аккаунты";
const SHARED_SHEET: &str = "Общие пароли";

const HEADERS: [&str; 17] = [
    "Профиль",
    "Категория",
    "Вид категории",
    "Сервис",
    "Адрес",
    "Логин",
    "Пароль",
    "Версия общего пароля",
    "Телефон",
    "Почта",
    "Привязка",
    "Заметка",
    "Ключ для кодов",
    "Резервные коды",
    "Использованные коды",
    "Ключи",
    "Изменён",
];

pub fn export(v: &Vault, path: &Path) -> Result<usize> {
    let mut wb = Workbook::new();
    let bold = Format::new().set_bold();
    let wrap = Format::new().set_text_wrap();

    let mut accounts: Vec<&Account> = v.accounts.iter().collect();
    let person_pos = |id: u64| v.people.iter().position(|p| p.id == id).unwrap_or(usize::MAX);
    let cat_pos = |id: u64| v.categories.iter().position(|c| c.id == id).unwrap_or(usize::MAX);
    accounts.sort_by_key(|a| (person_pos(a.person_id), cat_pos(a.category_id), a.service.to_lowercase()));

    {
        let ws = wb.add_worksheet();
        ws.set_name(ACCOUNTS_SHEET)?;
        for (c, h) in HEADERS.iter().enumerate() {
            ws.write_string_with_format(0, c as u16, *h, &bold)?;
        }
        for (i, a) in accounts.iter().enumerate() {
            let r = (i + 1) as u32;
            let person = v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or("");
            let cat = v.category(a.category_id);
            let kind = match cat.map(|c| c.kind) {
                Some(CategoryKind::Shared) => "общий пароль",
                _ => "свой пароль",
            };
            let version = v.account_version(a).map(|n| n.to_string()).unwrap_or_default();
            let unused: Vec<&str> = a.backup_codes.iter().filter(|c| !c.used).map(|c| c.code.as_str()).collect();
            let used: Vec<&str> = a.backup_codes.iter().filter(|c| c.used).map(|c| c.code.as_str()).collect();
            let cells = [
                person.to_string(),
                cat.map(|c| c.name.clone()).unwrap_or_default(),
                kind.to_string(),
                a.service.clone(),
                a.url.clone(),
                a.login.clone(),
                v.effective_password(a).unwrap_or_default(),
                version,
                a.phone.clone(),
                a.email.clone(),
                a.bind.clone(),
                a.note.clone(),
                a.totp_secret.clone(),
                unused.join("\n"),
                used.join("\n"),
                a.keys.join("\n"),
                a.updated.clone(),
            ];
            for (c, value) in cells.iter().enumerate() {
                if value.contains('\n') {
                    ws.write_string_with_format(r, c as u16, value, &wrap)?;
                } else {
                    ws.write_string(r, c as u16, value)?;
                }
            }
        }
        for (c, w) in [12, 16, 14, 22, 22, 26, 22, 12, 20, 26, 28, 32, 22, 16, 16, 34, 22].iter().enumerate() {
            ws.set_column_width(c as u16, *w)?;
        }
        ws.set_freeze_panes(1, 0)?;
    }
    {
        let ws = wb.add_worksheet();
        ws.set_name(SHARED_SHEET)?;
        for (c, h) in ["Профиль", "Категория", "Версия", "Пароль", "Создан"].iter().enumerate() {
            ws.write_string_with_format(0, c as u16, *h, &bold)?;
        }
        let mut r = 1u32;
        for sp in &v.shared {
            let person = v.person(sp.person_id).map(|p| p.name.as_str()).unwrap_or("");
            let cat = v.category(sp.category_id).map(|c| c.name.as_str()).unwrap_or("");
            for ver in &sp.versions {
                ws.write_string(r, 0, person)?;
                ws.write_string(r, 1, cat)?;
                ws.write_string(r, 2, ver.version.to_string())?;
                ws.write_string(r, 3, &ver.password)?;
                ws.write_string(r, 4, &ver.created)?;
                r += 1;
            }
        }
        for (c, w) in [14, 18, 10, 26, 24].iter().enumerate() {
            ws.set_column_width(c as u16, *w)?;
        }
        ws.set_freeze_panes(1, 0)?;
    }
    wb.save(path).with_context(|| format!("не удалось сохранить {}", path.display()))?;
    Ok(accounts.len())
}

#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    pub added: usize,
    pub duplicates: usize,
    pub people: usize,
    pub categories: usize,
    pub versions: usize,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("Добавлено аккаунтов: {}", self.added)];
        if self.duplicates > 0 {
            parts.push(format!("уже были в базе: {}", self.duplicates));
        }
        if self.people > 0 {
            parts.push(format!("новых профилей: {}", self.people));
        }
        if self.categories > 0 {
            parts.push(format!("новых категорий: {}", self.categories));
        }
        if self.versions > 0 {
            parts.push(format!("версий общих паролей: {}", self.versions));
        }
        parts.join(", ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Col {
    Person,
    Category,
    Kind,
    Service,
    Url,
    Login,
    Password,
    Version,
    Phone,
    Email,
    Bind,
    Note,
    Totp,
    Codes,
    UsedCodes,
    Keys,
    Updated,
}

fn classify(header: &str) -> Option<Col> {
    let h = header.trim().to_lowercase().replace('ё', "е");
    if h.is_empty() {
        return None;
    }
    let has = |w: &str| h.contains(w);
    let is = |w: &str| h == w;
    let col = if has("изменен") || is("updated") || is("modified") {
        Col::Updated
    } else if has("использован") {
        Col::UsedCodes
    } else if has("резервн") || is("коды") || has("backup") {
        Col::Codes
    } else if is("ключ") || is("ключи") || is("лицензия") || is("license") || has("license key") || has("код актив") || (has("ключ") && (has("лиценз") || has("актив") || has("продукт"))) {
        Col::Keys
    } else if has("ключ") || has("totp") || has("аутентиф") || has("2fa") {
        Col::Totp
    } else if has("версия") || is("version") {
        Col::Version
    } else if has("вид категор") || is("вид") || is("kind") {
        Col::Kind
    } else if has("категор") || has("групп") || is("category") || is("group") || is("тип") {
        Col::Category
    } else if has("профил") || has("человек") || has("владел") || is("owner") || is("person") || is("кто") || is("чей") {
        Col::Person
    } else if has("парол") || has("password") || is("pass") {
        Col::Password
    } else if has("логин") || has("login") || has("username") || is("user") || has("пользовател") {
        Col::Login
    } else if has("почта") || has("email") || has("e-mail") {
        Col::Email
    } else if has("адрес") || is("url") || has("ссылк") || is("link") {
        Col::Url
    } else if has("сервис") || has("service") || has("название") || is("name") || has("сайт") || is("site") || is("website") {
        Col::Service
    } else if has("привязк") {
        Col::Bind
    } else if has("телефон") || is("phone") {
        Col::Phone
    } else if has("заметк") || has("примечан") || has("коммент") || has("note") || has("описание") {
        Col::Note
    } else {
        return None;
    };
    Some(col)
}

fn sheet_rows(range: &Range<Data>) -> Vec<Vec<String>> {
    range.rows().map(|r| r.iter().map(|c| c.to_string().trim().to_string()).collect()).collect()
}

fn parse_version(s: &str) -> Option<u32> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse().ok().filter(|n| *n > 0)
}

/// Номер строки перед кодом: «3. 1111 2222» → «1111 2222».
fn without_number(code: &str) -> &str {
    let rest = code.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = code.len() - rest.len();
    match rest.strip_prefix(['.', ')']) {
        Some(tail) if (1..=2).contains(&digits) && tail.starts_with(char::is_whitespace) && !tail.trim().is_empty() => tail.trim(),
        _ => code,
    }
}

fn split_codes(s: &str) -> Vec<String> {
    s.split(['\n', ';', ','])
        .map(|c| without_number(c.trim()).to_string())
        .filter(|c| !c.is_empty())
        .collect()
}

pub fn parse_codes(text: &str) -> Vec<String> {
    split_codes(text)
}

struct Importer<'a> {
    v: &'a mut Vault,
    now: String,
    report: ImportReport,
}

impl Importer<'_> {
    fn person(&mut self, name: &str, default: u64) -> u64 {
        if name.trim().is_empty() {
            return default;
        }
        if let Some(id) = self.v.find_person_by_name(name) {
            return id;
        }
        let id = self.v.alloc_id();
        let color = (self.v.people.len() as u8) % PALETTE_SIZE;
        self.v.people.push(Person { id, name: name.trim().to_string(), color });
        self.report.people += 1;
        id
    }

    fn category(&mut self, name: &str, kind: Option<CategoryKind>) -> u64 {
        if let Some(id) = self.v.find_category_by_name(name) {
            return id;
        }
        let id = self.v.alloc_id();
        let color = (self.v.categories.len() as u8) % PALETTE_SIZE;
        self.v.categories.push(Category {
            id,
            name: name.trim().to_string(),
            color,
            kind: kind.unwrap_or(CategoryKind::Individual),
        });
        self.report.categories += 1;
        id
    }

    fn default_category(&mut self) -> u64 {
        if let Some(c) = self.v.categories.iter().find(|c| c.kind == CategoryKind::Individual) {
            return c.id;
        }
        self.category("Разное", Some(CategoryKind::Individual))
    }

    /// Привязывает пароль к версии общего пароля: по номеру версии или по совпадению.
    fn shared_version(&mut self, person: u64, cat: u64, password: &str, version: Option<u32>) -> Option<u32> {
        if let Some(n) = version {
            match self.v.shared_version_password(person, cat, n) {
                Some(existing) if existing == password || password.is_empty() => return Some(n),
                Some(_) => {}
                None if !password.is_empty() => {
                    self.v.insert_shared_version(person, cat, n, password, &self.now.clone());
                    self.report.versions += 1;
                    return Some(n);
                }
                None => {}
            }
        }
        if password.is_empty() {
            return self.v.latest_version(person, cat);
        }
        if let Some(n) = self.v.find_shared_version_by_password(person, cat, password) {
            return Some(n);
        }
        let now = self.now.clone();
        let n = self.v.add_shared_version(person, cat, password, &now);
        self.report.versions += 1;
        Some(n)
    }
}

fn header_map(rows: &[Vec<String>]) -> Option<(usize, HashMap<Col, usize>)> {
    for (i, row) in rows.iter().enumerate().take(10) {
        let mut map = HashMap::new();
        for (c, cell) in row.iter().enumerate() {
            if let Some(col) = classify(cell) {
                map.entry(col).or_insert(c);
            }
        }
        // в простой таблице без столбца «Логин» входят по почте
        if !map.contains_key(&Col::Login) {
            if let Some(c) = map.remove(&Col::Email) {
                map.insert(Col::Login, c);
            }
        }
        if map.contains_key(&Col::Service) {
            return Some((i, map));
        }
    }
    None
}

pub fn import(v: &mut Vault, path: &Path, default_person: u64, now: &str) -> Result<ImportReport> {
    let mut wb = open_workbook_auto(path).with_context(|| format!("не удалось открыть {}", path.display()))?;
    let names: Vec<String> = wb.sheet_names().to_vec();
    if names.is_empty() {
        bail!("в файле нет листов");
    }
    let mut imp = Importer { v, now: now.to_string(), report: ImportReport::default() };

    // Сначала лист с общими паролями, чтобы сохранились номера версий.
    if let Some(name) = names.iter().find(|n| n.to_lowercase().contains("общие")) {
        let range = wb.worksheet_range(name)?;
        let rows = sheet_rows(&range);
        if let Some(head) = rows.first() {
            let find = |w: &str| head.iter().position(|h| h.to_lowercase().contains(w));
            if let (Some(pc), Some(cc), Some(vc), Some(pwc)) = (find("профил").or_else(|| find("человек")), find("категор"), find("версия"), find("пароль")) {
                for row in rows.iter().skip(1) {
                    let get = |i: usize| row.get(i).cloned().unwrap_or_default();
                    let (Some(n), pw) = (parse_version(&get(vc)), get(pwc)) else { continue };
                    if pw.is_empty() || get(cc).is_empty() {
                        continue;
                    }
                    let person = imp.person(&get(pc), default_person);
                    let cat = imp.category(&get(cc), Some(CategoryKind::Shared));
                    if !imp.v.is_shared_category(cat) {
                        continue;
                    }
                    if imp.v.shared_version_password(person, cat, n).is_none() {
                        let now = imp.now.clone();
                        imp.v.insert_shared_version(person, cat, n, &pw, &now);
                        imp.report.versions += 1;
                    }
                }
            }
        }
    }

    let main = names
        .iter()
        .find(|n| n.to_lowercase().contains("аккаунт"))
        .unwrap_or(&names[0])
        .clone();
    let range = wb.worksheet_range(&main)?;
    let rows = sheet_rows(&range);
    let Some((head_row, cols)) = header_map(&rows) else {
        bail!("не нашёл строку заголовков: нужен хотя бы столбец «Сервис» (или «Сайт», «Название»)");
    };

    for row in rows.iter().skip(head_row + 1) {
        let get = |c: Col| cols.get(&c).and_then(|i| row.get(*i)).cloned().unwrap_or_default();
        let service = get(Col::Service);
        if service.is_empty() {
            continue;
        }
        let person = imp.person(&get(Col::Person), default_person);
        let kind_text = get(Col::Kind).to_lowercase();
        let kind = if kind_text.contains("общ") {
            Some(CategoryKind::Shared)
        } else if kind_text.is_empty() {
            None
        } else {
            Some(CategoryKind::Individual)
        };
        let cat_name = get(Col::Category);
        let cat = if cat_name.is_empty() { imp.default_category() } else { imp.category(&cat_name, kind) };
        let login = get(Col::Login);
        let password = get(Col::Password);
        let keys = parse_keys(&get(Col::Keys));
        // Пароль и ключ в одной строке таблицы: это аккаунт, а ключи не теряем, кладём в заметку.
        let (keys, spare_keys) = if password.is_empty() { (keys, Vec::new()) } else { (Vec::new(), keys) };

        let duplicate = imp.v.accounts.iter().any(|a| {
            a.person_id == person
                && a.category_id == cat
                && a.service.trim().to_lowercase() == service.trim().to_lowercase()
                && a.login.trim().to_lowercase() == login.trim().to_lowercase()
                && a.keys == keys
        });
        if duplicate {
            imp.report.duplicates += 1;
            continue;
        }

        // Дата из таблицы, если она есть и читается: иначе «давно не менялся» потеряется.
        let updated = Some(get(Col::Updated)).filter(|s| crate::util::parse_time(s).is_some()).unwrap_or_else(|| imp.now.clone());
        let mut account = Account {
            id: 0,
            person_id: person,
            category_id: cat,
            service: service.clone(),
            url: get(Col::Url),
            login,
            phone: get(Col::Phone),
            email: get(Col::Email),
            bind: get(Col::Bind),
            note: [get(Col::Note), spare_keys.join(", ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". Ключи: "),
            keys,
            created: imp.now.clone(),
            updated: updated.clone(),
            password_changed: updated,
            ..Default::default()
        };
        if account.is_key() {
            // у записи с ключами нет пароля
        } else if imp.v.is_shared_category(cat) {
            account.shared_version = imp.shared_version(person, cat, &password, parse_version(&get(Col::Version)));
        } else {
            account.password = password;
        }
        if let Some(secret) = totp::normalize_secret(&get(Col::Totp)) {
            account.totp_secret = secret;
        }
        account.backup_codes = split_codes(&get(Col::Codes))
            .into_iter()
            .map(|code| BackupCode { code, used: false })
            .chain(split_codes(&get(Col::UsedCodes)).into_iter().map(|code| BackupCode { code, used: true }))
            .collect();
        account.split_bind();
        account.id = imp.v.alloc_id();
        imp.v.accounts.push(account);
        imp.report.added += 1;
    }
    Ok(imp.report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kluch-{}-{}.xlsx", name, std::process::id()))
    }

    #[test]
    fn export_import_roundtrip_keeps_passwords_and_versions() {
        let source = demo::vault();
        let path = tmp("roundtrip");
        let n = export(&source, &path).unwrap();
        assert_eq!(n, source.accounts.len());

        let mut target = Vault::new_default();
        let me = target.people[0].id;
        let report = import(&mut target, &path, me, "2026-12-11T10:00:00+03:00").unwrap();
        assert_eq!(report.added, source.accounts.len());

        for a in &source.accounts {
            let person = &source.person(a.person_id).unwrap().name;
            let cat = &source.category(a.category_id).unwrap().name;
            let b = target
                .accounts
                .iter()
                .find(|b| {
                    b.service == a.service
                        && &target.person(b.person_id).unwrap().name == person
                        && &target.category(b.category_id).unwrap().name == cat
                })
                .unwrap_or_else(|| panic!("нет {}", a.service));
            assert_eq!(target.effective_password(b), source.effective_password(a), "{}", a.service);
            assert_eq!(target.is_old(b), source.is_old(a), "{}", a.service);
            assert_eq!(b.backup_codes.len(), a.backup_codes.len(), "{}", a.service);
            assert_eq!(b.totp_secret, a.totp_secret);
            assert_eq!(b.keys, a.keys, "{}", a.service);
            assert_eq!((&b.phone, &b.email, &b.bind), (&a.phone, &a.email, &a.bind), "{}", a.service);
        }

        // Повторный импорт ничего не задваивает.
        let again = import(&mut target, &path, me, "2026-12-11T10:00:00+03:00").unwrap();
        assert_eq!(again.added, 0);
        assert_eq!(again.duplicates, source.accounts.len());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn simple_user_table() {
        let path = tmp("simple");
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        for (c, h) in ["Сайт", "Логин", "Пароль", "Группа"].iter().enumerate() {
            ws.write_string(0, c as u16, *h).unwrap();
        }
        let rows = [
            ["Ozon", "me@example.ru", "Same-Pass-1", "Доверенные"],
            ["VK", "me@example.ru", "Same-Pass-1", "Доверенные"],
            ["Почта", "me@example.ru", "Old-Pass-0", "Доверенные"],
            ["Форум", "me", "x1", ""],
        ];
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                ws.write_string((r + 1) as u32, c as u16, *v).unwrap();
            }
        }
        wb.save(&path).unwrap();

        let mut v = Vault::new_default();
        let me = v.people[0].id;
        let report = import(&mut v, &path, me, "2026-12-11T10:00:00+03:00").unwrap();
        assert_eq!(report.added, 4);
        let trusted = v.find_category_by_name("Доверенные").unwrap();
        // два разных пароля в категории с общим паролем дали две версии
        assert_eq!(v.latest_version(me, trusted), Some(2));
        let ozon = v.accounts.iter().find(|a| a.service == "Ozon").unwrap();
        let vk = v.accounts.iter().find(|a| a.service == "VK").unwrap();
        assert_eq!(ozon.shared_version, vk.shared_version);
        let forum = v.accounts.iter().find(|a| a.service == "Форум").unwrap();
        assert_eq!(forum.password, "x1");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn header_detection() {
        assert_eq!(classify("Сервис"), Some(Col::Service));
        assert_eq!(classify("Версия общего пароля"), Some(Col::Version));
        assert_eq!(classify("Использованные коды"), Some(Col::UsedCodes));
        assert_eq!(classify("Резервные коды"), Some(Col::Codes));
        assert_eq!(classify("Ключ для кодов"), Some(Col::Totp));
        assert_eq!(classify("Ключи"), Some(Col::Keys));
        assert_eq!(classify("Лицензионный ключ"), Some(Col::Keys));
        assert_eq!(classify("Вид категории"), Some(Col::Kind));
        assert_eq!(classify("E-mail"), Some(Col::Email));
        assert_eq!(classify("Логин или почта"), Some(Col::Login));
        assert_eq!(classify("Телефон"), Some(Col::Phone));
        assert_eq!(classify("Привязка"), Some(Col::Bind));
        // без столбца «Логин» почта и есть логин
        let row = |cells: &[&str]| vec![cells.iter().map(|c| c.to_string()).collect::<Vec<_>>()];
        let (_, map) = header_map(&row(&["Сайт", "Почта", "Пароль"])).unwrap();
        assert_eq!((map.get(&Col::Login), map.get(&Col::Email)), (Some(&1), None));
        let (_, map) = header_map(&row(&["Сайт", "Логин", "Почта"])).unwrap();
        assert_eq!((map.get(&Col::Login), map.get(&Col::Email)), (Some(&1), Some(&2)));
        assert_eq!(classify("Изменён"), Some(Col::Updated));
        assert_eq!(classify("что-то"), None);
    }
}
