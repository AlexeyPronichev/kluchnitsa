//! Превращает состояние приложения в данные для экрана «Хранилище».

use std::cell::Cell;
use std::time::Duration;

use slint::{Color, ComponentHandle, ModelRc, SharedString, VecModel};

use crate::model::{Account, CategoryKind};
use crate::{totp, util, App, AccountGroup, AccountRow, AppWindow, CodeItem, CodeRow, Detail, NavItem, SharedCard};

/// Палитра: тёмная тема (цвет текста, цвет фона плашки) и светлая. Порядок как в ui\theme.slint.
const PAL_DARK: [(u32, u32); 12] = [
    (0x6FD9C4, 0x12352F),
    (0xC1B3FF, 0x2B2550),
    (0x9DB4FF, 0x1F2A4A),
    (0xF5BE6A, 0x3A2A10),
    (0xF59AC0, 0x3D1F2E),
    (0xC9CCD2, 0x2A2D35),
    (0x8FD989, 0x1E3A1C),
    (0xFF9B94, 0x42201E),
    (0xFFAD7A, 0x40261A),
    (0x7FD3F5, 0x15344A),
    (0xE3D96B, 0x39361A),
    (0xE29BF2, 0x3A1F42),
];
const PAL_LIGHT: [(u32, u32); 12] = [
    (0x0B6B5D, 0xD9F2EC),
    (0x5A3DC8, 0xECE8FD),
    (0x2448C9, 0xE3EAFC),
    (0x8A4F00, 0xFBEBD0),
    (0xB0306A, 0xFBE3EE),
    (0x44474E, 0xE8E8E4),
    (0x2F7A28, 0xE2F3DE),
    (0xB3332B, 0xFBE2E0),
    (0xA84A12, 0xFCE6D8),
    (0x0F6A94, 0xDDF0F9),
    (0x7A6B00, 0xF6F1CC),
    (0x8E2FA6, 0xF4E3F8),
];
pub const PALETTE_SIZE: u8 = PAL_DARK.len() as u8;

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(true) };
}

/// Текущая тема: от неё зависят цвета, которые считает Rust (плашки, значки, аватарки).
pub fn set_dark(dark: bool) {
    DARK.with(|d| d.set(dark));
}

pub fn is_dark() -> bool {
    DARK.with(|d| d.get())
}

fn hex(c: u32) -> Color {
    Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
fn pal(i: u8) -> (u32, u32) {
    let table = if is_dark() { &PAL_DARK } else { &PAL_LIGHT };
    table[i as usize % table.len()]
}
pub(crate) fn fg(i: u8) -> Color {
    hex(pal(i).0)
}
pub(crate) fn bg(i: u8) -> Color {
    hex(pal(i).1)
}
fn warn_fg() -> Color {
    hex(if is_dark() { 0xF5BE6A } else { 0x8A4F00 })
}
fn warn_bg() -> Color {
    hex(if is_dark() { 0x3A2A10 } else { 0xFCEFD6 })
}
fn neutral() -> (Color, Color) {
    if is_dark() {
        (hex(0x6B6F79), hex(0x2A2D35))
    } else {
        (hex(0x8C8F96), hex(0xE8E8E4))
    }
}

/// Цвет значка аккаунта: свой, если выбран, иначе цвет категории.
pub(crate) fn account_color(v: &crate::model::Vault, a: &Account) -> u8 {
    a.color.unwrap_or_else(|| v.category(a.category_id).map(|c| c.color).unwrap_or(5))
}

const HIDDEN: &str = "••••••••••••";

pub(crate) fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Поиск: все слова запроса должны найтись в сервисе, адресе, логине, привязке или заметке.
pub fn matches(a: &Account, query: &str) -> bool {
    let hay = format!("{} {} {} {} {} {}", a.kind_words(), a.service, a.url, a.login, a.bind, a.note);
    crate::search::matches(&hay, query)
}

/// Плашка справа от записи: версия общего пароля, «старый», «свой» или число ключей.
pub(crate) fn chip_for(v: &crate::model::Vault, a: &Account) -> (String, Color, Color) {
    let Some(c) = v.category(a.category_id) else {
        return ("свой".to_string(), fg(5), bg(5));
    };
    if a.is_key() {
        let n = a.keys.len();
        let text = if n == 1 { "ключ".to_string() } else { format!("{n} {}", util::plural(n, "ключ", "ключа", "ключей")) };
        return (text, fg(c.color), bg(c.color));
    }
    if c.kind == CategoryKind::Shared {
        match (v.account_version(a), v.latest_version(a.person_id, a.category_id)) {
            (Some(cur), Some(latest)) if cur < latest => (format!("v{cur} · старый"), warn_fg(), warn_bg()),
            (Some(cur), _) => (format!("v{cur}"), fg(c.color), bg(c.color)),
            _ => ("нет пароля".to_string(), warn_fg(), warn_bg()),
        }
    } else {
        ("свой".to_string(), fg(c.color), bg(c.color))
    }
}

/// Пересчитывает всё, что показывает экран. Поправляет выбранный аккаунт, если он скрылся.
pub fn refresh(app: &mut App, ui: &AppWindow) {
    let v = &app.vault;
    if v.person(app.person).is_none() {
        app.person = v.people.first().map(|p| p.id).unwrap_or(0);
    }
    if app.category != 0 && v.category(app.category).is_none() {
        app.category = 0;
    }
    let person = app.person;

    let people: Vec<NavItem> = v
        .people
        .iter()
        .map(|p| NavItem {
            id: p.id as i32,
            name: p.name.clone().into(),
            initial: util::initial(&p.name).into(),
            count: v.accounts.iter().filter(|a| a.person_id == p.id).count() as i32,
            fg: fg(p.color),
            bg: bg(p.color),
            selected: p.id == person,
        })
        .collect();
    ui.set_people(model(people));

    let mine: Vec<&Account> = v.accounts.iter().filter(|a| a.person_id == person).collect();
    let mut cats = vec![NavItem {
        id: 0,
        name: "Все".into(),
        initial: SharedString::new(),
        count: mine.len() as i32,
        fg: neutral().0,
        bg: neutral().1,
        selected: app.category == 0,
    }];
    for c in &v.categories {
        cats.push(NavItem {
            id: c.id as i32,
            name: c.name.clone().into(),
            initial: SharedString::new(),
            count: mine.iter().filter(|a| a.category_id == c.id).count() as i32,
            fg: fg(c.color),
            bg: bg(c.color),
            selected: app.category == c.id,
        });
    }
    ui.set_categories(model(cats));

    let mut cards = Vec::new();
    for c in v.categories.iter().filter(|c| c.kind == CategoryKind::Shared) {
        let accs: Vec<&&Account> = mine.iter().filter(|a| a.category_id == c.id && !a.is_key()).collect();
        // в категории одни ключи: общий пароль ей не нужен
        let only_keys = accs.is_empty() && mine.iter().any(|a| a.category_id == c.id);
        if only_keys && v.latest_version(person, c.id).is_none() {
            continue;
        }
        match v.latest_version(person, c.id) {
            Some(latest) => {
                let total = accs.len();
                let ok = accs.iter().filter(|a| v.account_version(a) == Some(latest)).count();
                let line = if total == 0 {
                    "Пока нет аккаунтов. Нажми, чтобы сменить пароль".to_string()
                } else if ok == total {
                    format!("Все {total} на текущей версии")
                } else {
                    format!("{ok} из {total} перешли на новую")
                };
                cards.push(SharedCard {
                    person_id: person as i32,
                    category_id: c.id as i32,
                    title: c.name.clone().into(),
                    ver: format!("v{latest}").into(),
                    line: line.into(),
                    ratio: if total == 0 { 1.0 } else { ok as f32 / total as f32 },
                    complete: ok == total,
                    missing: false,
                });
            }
            None => cards.push(SharedCard {
                person_id: person as i32,
                category_id: c.id as i32,
                title: c.name.clone().into(),
                ver: "не задан".into(),
                line: "Нажми, чтобы задать общий пароль".into(),
                ratio: 0.0,
                complete: false,
                missing: true,
            }),
        }
    }
    ui.set_shared_cards(model(cards));

    let query = app.search.trim().to_lowercase();
    let mut visible: Vec<&Account> = mine
        .iter()
        .copied()
        .filter(|a| app.category == 0 || a.category_id == app.category)
        .filter(|a| query.is_empty() || matches(a, &query))
        .collect();
    visible.sort_by_key(|a| a.service.to_lowercase());

    if !visible.iter().any(|a| a.id == app.selected) {
        let first_in_order = v
            .categories
            .iter()
            .find_map(|c| visible.iter().find(|a| a.category_id == c.id))
            .or(visible.first());
        app.selected = first_in_order.map(|a| a.id).unwrap_or(0);
        app.shown = false;
    }
    let selected = app.selected;

    let mut groups = Vec::new();
    for c in &v.categories {
        let rows: Vec<AccountRow> = visible
            .iter()
            .filter(|a| a.category_id == c.id)
            .map(|a| {
                let (chip, chip_fg, chip_bg) = chip_for(v, a);
                AccountRow {
                    id: a.id as i32,
                    name: a.service.clone().into(),
                    login: a.login.clone().into(),
                    initial: util::initial(&a.service).into(),
                    chip: chip.into(),
                    chip_fg,
                    chip_bg,
                    logo_fg: fg(account_color(v, a)),
                    logo_bg: bg(account_color(v, a)),
                    selected: a.id == selected,
                    has_codes: !a.totp_secret.is_empty() || !a.backup_codes.is_empty(),
                }
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        let only_keys = visible.iter().filter(|a| a.category_id == c.id).all(|a| a.is_key());
        let sub = if only_keys {
            "ключи"
        } else if c.kind == CategoryKind::Shared {
            "общий пароль"
        } else {
            "свой пароль у каждого"
        };
        groups.push(AccountGroup { name: c.name.clone().into(), sub: sub.into(), rows: model(rows) });
    }
    ui.set_list_empty(groups.is_empty());
    let empty_text = if !query.is_empty() {
        "Ничего не нашлось. Попробуй другое слово."
    } else if mine.is_empty() {
        "Пока пусто. Добавь первый аккаунт кнопкой «+» или загрузи таблицу через «Импорт из Excel»."
    } else {
        "В этой категории пока нет аккаунтов."
    };
    ui.set_list_empty_text(empty_text.into());
    ui.set_groups(model(groups));

    ui.set_detail(detail(app));
    let pw = app.vault.account(selected).and_then(|a| app.vault.effective_password(a)).unwrap_or_default();
    ui.set_password_text(if pw.is_empty() { "не задан".into() } else if app.shown { pw.into() } else { HIDDEN.into() });
    ui.set_password_shown(app.shown);
    update_totp(app, ui);
    crate::home::refresh(app, ui);
    crate::chat::render(app, ui);
}

/// Каждые полсекунды: обратный отсчёт и код; при смене 30-секундного окна обновляем коды в поиске.
pub fn tick(app: &mut App, ui: &AppWindow) {
    update_totp(app, ui);
    let now = totp::unix_now();
    let secs = totp::seconds_left(now) as i32;
    ui.global::<crate::HomeData>().set_totp_secs(secs);
    ui.global::<crate::ChatData>().set_totp_secs(secs);
    let window = now / totp::STEP;
    if window != app.totp_window {
        app.totp_window = window;
        if !app.home_query.trim().is_empty() {
            crate::home::refresh_results(app, ui);
        }
        crate::chat::render(app, ui);
    }
}

fn detail(app: &App) -> Detail {
    let v = &app.vault;
    let Some(a) = v.account(app.selected) else {
        return Detail::default();
    };
    let cat = v.category(a.category_id);
    let person = v.person(a.person_id).map(|p| p.name.clone()).unwrap_or_default();
    let color = cat.map(|c| c.color).unwrap_or(5);
    let shared = cat.map(|c| c.kind == CategoryKind::Shared).unwrap_or(false);
    let latest = v.latest_version(a.person_id, a.category_id);
    let is_old = v.is_old(a);
    let share_line = if shared {
        match v.account_version(a) {
            Some(cur) => {
                let tail = if is_old {
                    format!(". Есть новая версия v{}", latest.unwrap_or(cur))
                } else {
                    ". Это текущая версия".to_string()
                };
                format!("Общий пароль «{}» ({}), версия v{cur}{tail}", cat.map(|c| c.name.as_str()).unwrap_or(""), person)
            }
            None => "Общий пароль для этой категории ещё не задан: нажми на карточку слева".to_string(),
        }
    } else {
        "Уникальный пароль, только для этого сервиса".to_string()
    };

    let total = a.backup_codes.len();
    let left = a.backup_codes.iter().filter(|c| !c.used).count();
    let mut code_rows = Vec::new();
    for (row_index, chunk) in a.backup_codes.chunks(4).enumerate() {
        let mut items: Vec<CodeItem> = chunk
            .iter()
            .enumerate()
            .map(|(i, c)| CodeItem {
                index: (row_index * 4 + i) as i32,
                text: c.code.clone().into(),
                used: c.used,
                filler: false,
            })
            .collect();
        while items.len() < 4 {
            items.push(CodeItem { index: -1, text: SharedString::new(), used: false, filler: true });
        }
        code_rows.push(CodeRow { items: model(items) });
    }

    Detail {
        present: true,
        name: a.service.clone().into(),
        initial: util::initial(&a.service).into(),
        url: a.url.clone().into(),
        owner: person.into(),
        category: cat.map(|c| c.name.clone()).unwrap_or_default().into(),
        cat_fg: fg(color),
        cat_bg: bg(color),
        logo_fg: fg(account_color(v, a)),
        logo_bg: bg(account_color(v, a)),
        updated: util::human_date(&a.updated).into(),
        login: a.login.clone().into(),
        is_key: a.is_key(),
        keys: model(a.keys.iter().map(|k| if app.shown { k.into() } else { HIDDEN.into() }).collect()),
        share_line: share_line.into(),
        bind: a.bind.clone().into(),
        note: a.note.clone().into(),
        is_old,
        latest_ver: latest.map(|l| format!("v{l}")).unwrap_or_default().into(),
        has_totp: !a.totp_secret.is_empty(),
        has_backup: total > 0,
        code_rows: model(code_rows),
        codes_line: format!("осталось {left} из {total}{}", if left <= 2 { ", пора получить новые" } else { "" }).into(),
        codes_low: total > 0 && left <= 2,
    }
}

/// Обновляет код из приложения и обратный отсчёт. Вызывается каждые полсекунды.
pub fn update_totp(app: &App, ui: &AppWindow) {
    let now = totp::unix_now();
    ui.set_totp_secs(totp::seconds_left(now) as i32);
    let Some(a) = app.vault.account(app.selected) else { return };
    if a.totp_secret.is_empty() {
        return;
    }
    let code = totp::code_at(&a.totp_secret, now).unwrap_or_else(|| "------".into());
    let pretty = format!("{} {}", &code[..3], &code[3..]);
    ui.set_totp_code(pretty.into());
    ui.set_totp_secs(totp::seconds_left(now) as i32);
}

thread_local! {
    static STATUS_SERIAL: Cell<u64> = const { Cell::new(0) };
}

/// Короткое сообщение внизу окна, исчезает через 4 секунды.
pub fn status(ui: &AppWindow, text: impl Into<SharedString>) {
    let serial = STATUS_SERIAL.with(|s| {
        let n = s.get() + 1;
        s.set(n);
        n
    });
    ui.set_status_text(text.into());
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_secs(4), move || {
        if STATUS_SERIAL.with(|s| s.get()) == serial {
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(SharedString::new());
            }
        }
    });
}
