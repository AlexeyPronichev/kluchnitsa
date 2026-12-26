// В релизной сборке не показываем чёрное окно консоли.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod changes;
mod chat;
mod clipboard;
mod crypto;
mod demo;
mod excel;
mod home;
mod llm;
mod lock;
mod model;
mod search;
mod storage;
mod totp;
mod util;
mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use model::{Account, BackupCode, Category, CategoryKind, Person, Vault};
use storage::{Opened, Store};

slint::include_modules!();

pub struct App {
    pub vault: Vault,
    pub store: Store,
    pub person: u64,
    pub category: u64,
    pub selected: u64,
    pub search: String,
    pub shown: bool,
    pub form_edit: Option<u64>,
    pub form_people: Vec<u64>,
    pub form_categories: Vec<u64>,
    pub shared_target: (u64, u64),
    /// Версии общего пароля в окне правки, новые первыми.
    pub shared_versions: Vec<u32>,
    /// Что напечатано в окне общего пароля на каждой вкладке и версии и какая из них открыта:
    /// при переключении набранное не теряется.
    pub shared_typed: HashMap<(i32, i32), SharedString>,
    pub shared_shown: (i32, i32),
    pub person_edit: Option<u64>,
    pub category_edit: Option<u64>,
    pub confirm: Confirm,
    /// Окно, из которого спросили подтверждение: «Отмена» возвращает в него.
    pub confirm_from: i32,
    /// Аккаунт, для которого открыто окно кодов: пока оно открыто, выбор в списке мог смениться.
    pub codes_for: u64,
    pub home_query: String,
    pub totp_window: u64,
    pub chat: chat::Chat,
    pub lock: lock::LockState,
}

/// Что удалить, когда в окне подтверждения нажмут «Удалить».
pub enum Confirm {
    Nothing,
    DeleteAccount(u64),
    DeletePerson(u64),
    DeleteCategory(u64),
    RemoveTotp(u64),
}

thread_local! {
    /// Состояние и окно, чтобы фоновые потоки (модель) могли вернуть результат в окно.
    static APP: RefCell<Option<(Rc<RefCell<App>>, slint::Weak<AppWindow>)>> = const { RefCell::new(None) };
}

/// Выполнить действие с состоянием приложения в потоке окна. Если состояние занято
/// (открыт диалог выбора файла), повторить чуть позже.
pub fn with_app(f: impl FnOnce(&mut App, &AppWindow) + 'static) {
    let target = APP.with(|cell| cell.borrow().clone());
    let Some((app, weak)) = target else { return };
    let Some(ui) = weak.upgrade() else { return };
    let postponed = match app.try_borrow_mut() {
        Ok(mut guard) => {
            f(&mut guard, &ui);
            None
        }
        Err(_) => Some(f),
    };
    if let Some(f) = postponed {
        slint::Timer::single_shot(Duration::from_millis(200), move || with_app(f));
    }
}

impl App {
    fn save(&mut self) -> Result<()> {
        self.store.save(&mut self.vault)
    }

    /// Сохранить удаление или замену: прежняя база останется в папке «копии».
    fn save_keeping_copy(&mut self) -> Result<()> {
        self.store.save_keeping_copy(&mut self.vault)
    }

    fn selected_account(&self) -> Result<&Account> {
        self.vault.account(self.selected).ok_or_else(|| anyhow!("аккаунт не выбран"))
    }

    fn selected_account_mut(&mut self) -> Result<&mut Account> {
        let id = self.selected;
        self.vault.account_mut(id).ok_or_else(|| anyhow!("аккаунт не выбран"))
    }
}

struct Args {
    data_dir: PathBuf,
    demo: bool,
    /// Для разработки: сразу открыть аккаунт с таким названием сервиса.
    select: Option<String>,
    /// Для разработки: сразу показать поиск на «Главной».
    query: Option<String>,
    /// Для разработки: задать ассистенту вопросы без окна и напечатать ход разговора.
    ask: Vec<String>,
    /// Для `--ask`: каждый вопрос задаётся в новом разговоре.
    fresh: bool,
    /// Для разработки: открыть вкладку ассистента и сразу задать вопрос.
    chat: Option<String>,
    /// Для разработки и `--ask`: мастер-пароль без окна входа (только на выдуманных данных).
    password: Option<String>,
}

/// Проверка ассистента из командной строки: вопросы по очереди, с общей историей или каждый в новом разговоре.
/// Изменения не применяются: печатаются только карточки, которые увидел бы пользователь.
fn ask_cli(vault: &Vault, app_dir: &std::path::Path, questions: &[String], fresh: bool) -> Result<()> {
    let files = llm::find_files(app_dir)?;
    let server = llm::start(&files)?;
    let started = std::time::Instant::now();
    llm::wait_ready(server.port, Duration::from_secs(300))?;
    println!("модель загружена за {:.1} с", started.elapsed().as_secs_f32());
    let mut history = Vec::new();
    let mut waiting: Option<String> = None;
    for q in questions {
        if fresh {
            history.clear();
            waiting = None;
        }
        println!("\n> {q}");
        if let Some(title) = waiting.as_ref().filter(|_| agent::about_waiting_card(q)) {
            println!("  [та же карточка] {title}\n< {}   (без модели)", agent::PRESS_BUTTON);
            history.push(serde_json::json!({"role": "user", "content": q}));
            history.push(serde_json::json!({"role": "assistant", "content": agent::PRESS_BUTTON}));
            continue;
        }
        let t = std::time::Instant::now();
        let turn = agent::run_turn(server.port, &history, "", q, vault, &mut |_| true)?;
        for e in &turn.events {
            match e {
                agent::Event::Note(n) => println!("  · {n}"),
                agent::Event::ShowAccount(id) => {
                    println!("  [карточка] {}", vault.account(*id).map(|a| a.service.as_str()).unwrap_or("?"))
                }
                agent::Event::Propose(c) => {
                    let card = c.card(vault);
                    println!("  [предложение] {}", card.title);
                    waiting = Some(card.title);
                    for r in card.rows {
                        println!("      {r}");
                    }
                    if card.password_label.is_some() {
                        println!("      пароль в поле: «{}»", card.password);
                    }
                }
            }
        }
        println!("< {}   ({:.1} с)", turn.answer, t.elapsed().as_secs_f32());
        history.extend(turn.messages);
    }
    Ok(())
}

fn parse_args() -> Result<Args> {
    let mut data_dir = None;
    let mut demo = false;
    let mut select = None;
    let mut query = None;
    let mut ask = Vec::new();
    let mut fresh = false;
    let mut chat = None;
    let mut password = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data" => data_dir = Some(PathBuf::from(it.next().context("после --data нужен путь к папке")?)),
            "--demo" => demo = true,
            "--select" => select = Some(it.next().context("после --select нужно название сервиса")?),
            "--query" => query = Some(it.next().context("после --query нужен текст поиска")?),
            "--ask" => ask.push(it.next().context("после --ask нужен вопрос")?),
            "--fresh" => fresh = true,
            "--chat" => chat = Some(it.next().context("после --chat нужен вопрос")?),
            "--password" => password = Some(it.next().context("после --password нужен пароль")?),
            other => return Err(anyhow!("непонятный параметр запуска: {other}")),
        }
    }
    let data_dir = match data_dir {
        // Движок запускается из своей папки, поэтому относительный путь к модели он бы не нашёл.
        Some(d) => std::path::absolute(&d).unwrap_or(d),
        None => {
            let exe = std::env::current_exe().context("не удалось узнать, где лежит программа")?;
            exe.parent().map(|p| p.join("data")).context("не удалось найти папку программы")?
        }
    };
    Ok(Args { data_dir, demo, select, query, ask, fresh, chat, password })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e:#}");
        util::error_box(&format!("Ключница не смогла запуститься.\n\n{e:#}"));
    }
}

/// Обработчик кнопки: берёт состояние, выполняет действие, показывает ошибку и обновляет экран.
macro_rules! on {
    ($ui:ident, $app:ident, $setter:ident, |$s:ident, $u:ident $(, $arg:ident)*| $body:block) => {{
        let app = $app.clone();
        let weak = $ui.as_weak();
        $ui.$setter(move |$($arg),*| {
            let Some($u) = weak.upgrade() else { return };
            let mut guard = app.borrow_mut();
            let $s: &mut App = &mut guard;
            #[allow(unused_mut, clippy::redundant_closure_call)]
            let result: Result<()> = (|| -> Result<()> { $body; #[allow(unreachable_code)] Ok(()) })();
            if let Err(e) = result {
                view::status(&$u, format!("{e:#}"));
            }
            view::refresh($s, &$u);
        });
    }};
}

/// То же для обработчиков вкладки «Главная» (глобальный объект HomeData).
macro_rules! on_home {
    ($ui:ident, $app:ident, $setter:ident, |$s:ident, $u:ident $(, $arg:ident)*| $body:block) => {
        on_global!(HomeData, $ui, $app, $setter, |$s, $u $(, $arg)*| $body)
    };
}

/// То же для вкладки «Ассистент» (глобальный объект ChatData).
macro_rules! on_chat {
    ($ui:ident, $app:ident, $setter:ident, |$s:ident, $u:ident $(, $arg:ident)*| $body:block) => {
        on_global!(ChatData, $ui, $app, $setter, |$s, $u $(, $arg)*| $body)
    };
}

/// То же для экрана входа и окна «Безопасность» (глобальный объект LockData).
macro_rules! on_lock {
    ($ui:ident, $app:ident, $setter:ident, |$s:ident, $u:ident $(, $arg:ident)*| $body:block) => {
        on_global!(LockData, $ui, $app, $setter, |$s, $u $(, $arg)*| $body)
    };
}

macro_rules! on_global {
    ($global:ident, $ui:ident, $app:ident, $setter:ident, |$s:ident, $u:ident $(, $arg:ident)*| $body:block) => {{
        let app = $app.clone();
        let weak = $ui.as_weak();
        $ui.global::<$global>().$setter(move |$($arg),*| {
            let Some($u) = weak.upgrade() else { return };
            let mut guard = app.borrow_mut();
            let $s: &mut App = &mut guard;
            #[allow(unused_mut, clippy::redundant_closure_call)]
            let result: Result<()> = (|| -> Result<()> { $body; #[allow(unreachable_code)] Ok(()) })();
            if let Err(e) = result {
                view::status(&$u, format!("{e:#}"));
            }
            view::refresh($s, &$u);
        });
    }};
}

/// Что показывает хранилище, когда всё сразу не помещается.
const PANE_LIST: i32 = 1;
const PANE_CARD: i32 = 2;

/// Что исчезнет вместе с профилем или категорией. `None` — ничего.
fn goes_too(accounts: usize, shared: usize) -> Option<String> {
    let mut parts = Vec::new();
    if accounts > 0 {
        parts.push(format!("аккаунты ({accounts})"));
    }
    if shared > 0 {
        parts.push(format!("общие пароли ({shared})"));
    }
    (!parts.is_empty()).then(|| parts.join(" и "))
}

fn with_accounts(n: usize) -> String {
    if n == 0 { String::new() } else { format!(" вместе с аккаунтами: {n}") }
}

/// Открыть хранилище на нужном профиле, категории и аккаунте.
fn open_in_vault(s: &mut App, ui: &AppWindow, person: u64, category: u64, account: u64) {
    s.person = person;
    s.category = category;
    s.selected = account;
    s.shown = false;
    clear_search(s, ui);
    ui.set_pane(if account == 0 { PANE_LIST } else { PANE_CARD });
    ui.set_tab(1);
}

/// Новая запись должна быть видна: поиск, под который она не подходит, сбрасывается.
fn clear_search(s: &mut App, ui: &AppWindow) {
    s.search.clear();
    ui.set_search_text(SharedString::new());
}

/// Показать окно подтверждения поверх того, что сейчас открыто.
fn ask(s: &mut App, ui: &AppWindow, what: Confirm, title: String, text: String) {
    s.confirm = what;
    s.confirm_from = ui.get_dialog();
    ui.set_confirm_title(title.into());
    ui.set_confirm_text(text.into());
    ui.set_confirm_button("Удалить".into());
    ui.set_dialog(DIALOG_CONFIRM);
}

const DIALOG_CONFIRM: i32 = 7;

fn strings(items: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

/// Вид записи в форме: 0 — аккаунт, 1 — ключ.
const FORM_KEY: i32 = 1;

/// Подсказка в форме аккаунта про общий пароль выбранной категории.
fn form_recalc(s: &App, ui: &AppWindow) {
    if ui.get_form_kind() == FORM_KEY {
        ui.set_form_shared(false);
        ui.set_form_needs_shared(false);
        return;
    }
    let v = &s.vault;
    let person = s.form_people.get(ui.get_form_person_index().max(0) as usize).copied().unwrap_or(0);
    let cat = s.form_categories.get(ui.get_form_category_index().max(0) as usize).copied().unwrap_or(0);
    let shared = v.is_shared_category(cat);
    ui.set_form_shared(shared);
    ui.set_form_needs_shared(false);
    let account = s.form_edit.and_then(|id| v.account(id));
    if !shared {
        ui.set_form_shared_info(SharedString::new());
        // из категории с общим паролем аккаунт уходит со своим нынешним паролем
        if let Some(password) = account.filter(|_| ui.get_form_password().is_empty()).and_then(|a| v.effective_password(a)) {
            ui.set_form_password(password.into());
        }
        return;
    }
    let person_name = v.person(person).map(|p| p.name.clone()).unwrap_or_default();
    let cat_name = v.category(cat).map(|c| c.name.clone()).unwrap_or_default();
    let editing = account.filter(|a| a.person_id == person && a.category_id == cat);
    let own = account.filter(|a| !a.password.is_empty() && !v.is_shared_category(a.category_id)).map(|a| a.password.as_str());
    // свой пароль может оказаться одной из версий общего: аккаунт на ней и останется
    let same = own.and_then(|password| v.find_shared_version_by_password(person, cat, password));
    let info = match (v.latest_version(person, cat), editing) {
        (Some(latest), Some(a)) => {
            let cur = v.account_version(a).unwrap_or(latest);
            if cur < latest {
                format!("Общий пароль «{cat_name}» ({person_name}): аккаунт на v{cur}, текущая v{latest}. Перенести можно в карточке аккаунта.")
            } else {
                format!("Общий пароль «{cat_name}» ({person_name}), версия v{cur}. Сменить его можно на карточке «{cat_name}» слева.")
            }
        }
        (Some(_), None) if same.is_some() => {
            format!("Нынешний пароль аккаунта — это общий пароль «{cat_name}» ({person_name}), версия v{}. На ней он и останется.", same.unwrap_or(0))
        }
        (Some(latest), None) => format!(
            "Аккаунт получит общий пароль «{cat_name}» ({person_name}), текущую версию v{latest}.{}",
            if own.is_some() { " Его нынешний свой пароль заменится." } else { "" }
        ),
        (None, _) => {
            ui.set_form_needs_shared(true);
            format!("В профиле «{person_name}» ещё нет общего пароля для категории «{cat_name}». Задай его: он подойдёт всем аккаунтам этой категории.")
        }
    };
    ui.set_form_shared_info(info.into());
}

/// В окне общего пароля исправляем уже сохранённую версию, а не заводим новую.
const SHARED_FIX: i32 = 1;

/// Подсказка и пароль в окне общего пароля: новая версия или исправление старой.
fn shared_recalc(s: &App, ui: &AppWindow) {
    let v = &s.vault;
    let (person, category) = s.shared_target;
    let person_name = v.person(person).map(|p| p.name.clone()).unwrap_or_default();
    ui.set_dialog_error(SharedString::new());
    if ui.get_shared_mode() == SHARED_FIX {
        let Some(version) = shared_version_in_form(s, ui) else { return };
        let n = v.accounts_on_version(person, category, version);
        let who = match n {
            0 => "Аккаунтов на ней сейчас нет.".to_string(),
            n => format!("Исправленный пароль сразу появится у всех, кто на ней: {n} {}.", util::plural(n, "аккаунт", "аккаунта", "аккаунтов")),
        };
        ui.set_shared_info(
            format!("Если при вводе ошибся, исправь здесь: версия v{version} останется той же. {who} Если пароль сменился на самих сайтах, выбери «Новый пароль».").into(),
        );
        ui.set_shared_password(v.shared_version_password(person, category, version).unwrap_or_default().into());
        return;
    }
    let info = match v.latest_version(person, category) {
        Some(latest) => format!(
            "В профиле «{person_name}» появится версия v{}. Аккаунты останутся на прежнем пароле, пока ты не перенесёшь каждый, сменив пароль на сайте.",
            latest + 1
        ),
        None => format!("Пароль для всех аккаунтов профиля «{person_name}» в этой категории."),
    };
    ui.set_shared_info(info.into());
    ui.set_shared_password(SharedString::new());
}

/// Другая вкладка или версия в окне общего пароля.
fn shared_switch(s: &mut App, ui: &AppWindow) {
    let mode = ui.get_shared_mode();
    let now = (mode, if mode == SHARED_FIX { ui.get_shared_version_index() } else { 0 });
    if now == s.shared_shown {
        return;
    }
    s.shared_typed.insert(s.shared_shown, ui.get_shared_password());
    s.shared_shown = now;
    shared_recalc(s, ui);
    if let Some(typed) = s.shared_typed.get(&now) {
        ui.set_shared_password(typed.clone());
    }
}

fn shared_version_in_form(s: &App, ui: &AppWindow) -> Option<u32> {
    s.shared_versions.get(ui.get_shared_version_index().max(0) as usize).copied()
}

/// Сохранить исправленный пароль версии. Ошибки ввода показываются в самом окне.
fn fix_shared(s: &mut App, ui: &AppWindow, password: &str) -> Result<()> {
    let version = shared_version_in_form(s, ui).context("версия не выбрана")?;
    let (person, category) = s.shared_target;
    if s.vault.shared_version_password(person, category, version) == Some(password) {
        ui.set_dialog_error("Пароль не изменился".into());
        return Ok(());
    }
    let n = s.vault.fix_shared_version(person, category, version, password).context("этой версии уже нет")?;
    s.save_keeping_copy()?;
    ui.set_dialog(0);
    let tail = if n == 0 { String::new() } else { format!(" у {n} {}", util::plural(n, "аккаунта", "аккаунтов", "аккаунтов")) };
    view::status(ui, format!("Пароль версии v{version} исправлен{tail}"));
    Ok(())
}

fn open_form(s: &mut App, ui: &AppWindow, edit: Option<u64>) {
    let v = &s.vault;
    s.form_people = v.people.iter().map(|p| p.id).collect();
    s.form_categories = v.categories.iter().map(|c| c.id).collect();
    ui.set_form_people(strings(v.people.iter().map(|p| p.name.clone()).collect()));
    ui.set_form_categories(strings(v.categories.iter().map(|c| c.name.clone()).collect()));
    let existing = edit.and_then(|id| v.account(id)).cloned();
    s.form_edit = existing.as_ref().map(|a| a.id);
    let (person, cat) = match &existing {
        Some(a) => (a.person_id, a.category_id),
        None => {
            let cat = if s.category != 0 { s.category } else { v.categories.first().map(|c| c.id).unwrap_or(0) };
            (s.person, cat)
        }
    };
    let idx = |list: &Vec<u64>, id: u64| list.iter().position(|x| *x == id).unwrap_or(0) as i32;
    ui.set_form_person_index(idx(&s.form_people, person));
    ui.set_form_category_index(idx(&s.form_categories, cat));
    let a = existing.unwrap_or_default();
    ui.set_form_edit(s.form_edit.is_some());
    ui.set_form_kind(if a.is_key() { FORM_KEY } else { 0 });
    ui.set_form_keys(a.keys.join("\n").into());
    ui.set_form_service(a.service.into());
    ui.set_form_url(a.url.into());
    ui.set_form_login(a.login.into());
    ui.set_form_password(a.password.into());
    ui.set_form_phone(a.phone.into());
    ui.set_form_email(a.email.into());
    ui.set_form_has_bind(!a.bind.is_empty());
    ui.set_form_bind(a.bind.into());
    ui.set_form_color(a.color.map(|c| c as i32).unwrap_or(-1));
    ui.set_form_note(a.note.into());
    ui.set_dialog_error(SharedString::new());
    form_recalc(s, ui);
    ui.set_dialog(1);
}

fn save_form(s: &mut App, ui: &AppWindow) -> Result<()> {
    let service = ui.get_form_service().trim().to_string();
    let is_key = ui.get_form_kind() == FORM_KEY;
    if service.is_empty() {
        return Err(anyhow!(if is_key { "Впиши название программы или сервиса" } else { "Впиши название сервиса" }));
    }
    let keys = if is_key { model::parse_keys(&ui.get_form_keys()) } else { Vec::new() };
    if is_key && keys.is_empty() {
        return Err(anyhow!("Впиши хотя бы один ключ"));
    }
    let person = *s.form_people.get(ui.get_form_person_index().max(0) as usize).context("выбери профиль")?;
    let cat = *s.form_categories.get(ui.get_form_category_index().max(0) as usize).context("выбери категорию")?;
    let password = ui.get_form_password().to_string();
    let now = util::now();
    let shared = !is_key && s.vault.is_shared_category(cat);
    let old = s.form_edit.and_then(|id| s.vault.account(id));
    let old_password = old.and_then(|a| s.vault.effective_password(a));
    let old_since = old.map(|a| s.vault.password_since(a)).unwrap_or_default();
    // свой пароль заменяется общим, другим своим или ключами
    let loses_password = old.is_some_and(|a| !a.password.is_empty() && (shared || is_key || a.password != password));

    let mut version = None;
    if shared {
        match s.vault.latest_version(person, cat) {
            Some(latest) => {
                let keep = s
                    .form_edit
                    .and_then(|id| s.vault.account(id))
                    .filter(|a| a.person_id == person && a.category_id == cat)
                    .and_then(|a| s.vault.account_version(a));
                let same = old
                    .filter(|a| !a.password.is_empty())
                    .and_then(|a| s.vault.find_shared_version_by_password(person, cat, &a.password));
                version = Some(keep.or(same).unwrap_or(latest));
            }
            None => {
                if password.trim().is_empty() {
                    return Err(anyhow!("Задай общий пароль для этой категории или нажми «Сгенерировать»"));
                }
                version = Some(s.vault.add_shared_version(person, cat, &password, &now));
            }
        }
    }

    let fill = |a: &mut Account| {
        a.person_id = person;
        a.category_id = cat;
        a.service = service.clone();
        a.url = ui.get_form_url().trim().to_string();
        a.login = ui.get_form_login().trim().to_string();
        a.password = if shared || is_key { String::new() } else { password.clone() };
        a.keys = keys.clone();
        if !is_key && !shared {
            a.password_changed = if old_password.as_deref() == Some(password.as_str()) { old_since.clone() } else { now.clone() };
        }
        a.shared_version = version;
        a.phone = ui.get_form_phone().trim().to_string();
        a.email = ui.get_form_email().trim().to_string();
        a.bind = ui.get_form_bind().trim().to_string();
        a.note = util::plain_lines(&ui.get_form_note());
        a.color = Some(ui.get_form_color()).filter(|c| *c >= 0).map(|c| c.min(view::PALETTE_SIZE as i32 - 1) as u8);
        a.updated = now.clone();
    };
    let id = match s.form_edit {
        Some(id) => {
            let a = s.vault.account_mut(id).context("аккаунт уже удалён")?;
            fill(a);
            id
        }
        None => {
            let id = s.vault.alloc_id();
            let mut a = Account { id, created: now.clone(), ..Default::default() };
            fill(&mut a);
            s.vault.accounts.push(a);
            id
        }
    };
    if loses_password {
        s.save_keeping_copy()?;
    } else {
        s.save()?;
    }
    s.person = person;
    s.selected = id;
    s.shown = false;
    if s.category != 0 && s.category != cat {
        s.category = 0;
    }
    if s.vault.account(id).is_some_and(|a| !view::matches(a, &s.search)) {
        clear_search(s, ui);
    }
    ui.set_dialog(0);
    ui.set_pane(PANE_CARD);
    ui.set_tab(1);
    view::status(ui, if s.form_edit.is_some() { "Изменения сохранены" } else if is_key { "Ключ добавлен" } else { "Аккаунт добавлен" });
    Ok(())
}

/// Новая база под паролем из командной строки.
fn create_cli(store: &mut Store, password: &str, vault: &mut Vault, demo: bool) -> Result<()> {
    if let Some(problem) = crypto::new_password_problem(password, password) {
        return Err(anyhow!("{problem}"));
    }
    let (key, slots) = crypto::create(password)?;
    if demo && vault.accounts.is_empty() {
        *vault = demo::vault();
    }
    store.create(key, slots, vault)
}

fn run() -> Result<()> {
    let args = parse_args()?;
    let (mut store, opened) = Store::probe(&args.data_dir)?;
    let mut lock_state = lock::LockState { demo: args.demo, ..Default::default() };
    let password = args.password.as_deref();
    let (mut vault, mode) = match opened {
        Opened::Locked(env) => match password {
            Some(pw) => (store.unlock_with(&env, pw)?, lock::OPEN),
            None => {
                lock_state.envelope = Some(env);
                (Vault::new_default(), lock::UNLOCK)
            }
        },
        Opened::New => {
            let mut v = Vault::new_default();
            match password {
                Some(pw) => {
                    create_cli(&mut store, pw, &mut v, args.demo)?;
                    (v, lock::OPEN)
                }
                None => (v, lock::CREATE),
            }
        }
        // База без пароля: пользователь сам так выбрал, открываем сразу.
        Opened::Plain(v) => {
            store.open_plain();
            (v, lock::OPEN)
        }
    };
    if store.is_open() && args.demo && vault.accounts.is_empty() {
        vault = demo::vault();
        store.save(&mut vault)?;
    }

    if !args.ask.is_empty() {
        if !store.is_open() {
            return Err(anyhow!("база зашифрована: для --ask нужен --password"));
        }
        let app_dir = store.dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| store.dir.clone());
        return ask_cli(&vault, &app_dir, &args.ask, args.fresh);
    }

    let settings = store.load_settings();
    view::set_dark(!settings.light);
    let ui = AppWindow::new().context("не удалось открыть окно")?;
    ui.global::<Theme>().set_dark(!settings.light);
    ui.global::<Theme>().set_k(if settings.light { 0.0 } else { 1.0 });
    let first_person = vault.people.first().map(|p| p.id).unwrap_or(0);
    let preselect = args
        .select
        .as_deref()
        .and_then(|name| vault.accounts.iter().find(|a| a.service.eq_ignore_ascii_case(name)))
        .map(|a| (a.person_id, a.id));
    // Модель и движок лежат рядом с папкой data: в папках model и llama.
    let app_dir = store.dir.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| store.dir.clone());
    let app = Rc::new(RefCell::new(App {
        vault,
        store,
        person: preselect.map(|p| p.0).unwrap_or(first_person),
        category: 0,
        selected: preselect.map(|p| p.1).unwrap_or(0),
        search: String::new(),
        shown: false,
        form_edit: None,
        form_people: Vec::new(),
        form_categories: Vec::new(),
        shared_target: (0, 0),
        shared_versions: Vec::new(),
        shared_typed: HashMap::new(),
        shared_shown: (0, 0),
        person_edit: None,
        category_edit: None,
        confirm: Confirm::Nothing,
        confirm_from: 0,
        codes_for: 0,
        home_query: args.query.clone().unwrap_or_default(),
        totp_window: 0,
        chat: chat::Chat::new(app_dir),
        lock: lock_state,
    }));
    APP.with(|cell| *cell.borrow_mut() = Some((app.clone(), ui.as_weak())));
    lock::show(&mut app.borrow_mut(), &ui, mode);
    if let Some(q) = &args.query {
        ui.global::<HomeData>().set_query(q.into());
    }
    if preselect.is_some() {
        ui.set_pane(PANE_CARD);
        ui.set_tab(1);
    }
    ui.global::<Edit>().on_pasted(|text, from, to, one_line| {
        let clean = clipboard::text().and_then(|clip| util::pasted(&text, from.max(0) as usize, to.max(0) as usize, &clip, one_line));
        match clean {
            Some((text, caret)) => Pasted { own: true, text: text.into(), caret: caret as i32 },
            None => Pasted::default(),
        }
    });
    view::refresh(&mut app.borrow_mut(), &ui);

    // ---- навигация ----
    on!(ui, app, on_select_person, |s, u, id| {
        s.person = id as u64;
        s.category = 0;
        s.selected = 0;
        s.shown = false;
    });
    on!(ui, app, on_select_category, |s, u, id| {
        s.category = id as u64;
        s.selected = 0;
        s.shown = false;
    });
    on!(ui, app, on_select_account, |s, u, id| {
        if s.selected != id as u64 {
            s.selected = id as u64;
            s.shown = false;
        }
    });
    on!(ui, app, on_search_changed, |s, u, text| {
        s.search = text.to_string();
    });

    // ---- карточка аккаунта ----
    on!(ui, app, on_toggle_password, |s, u| {
        s.shown = !s.shown;
    });
    on!(ui, app, on_copy_login, |s, u| {
        let login = s.selected_account()?.login.clone();
        clipboard::copy(&login)?;
        view::status(&u, "Логин скопирован");
    });
    on!(ui, app, on_copy_password, |s, u| {
        let a = s.selected_account()?;
        let pw = s.vault.effective_password(a).unwrap_or_default();
        if pw.is_empty() {
            return Err(anyhow!("У этого аккаунта не задан пароль"));
        }
        clipboard::copy_secret(&pw)?;
        view::status(&u, "Пароль скопирован. Буфер очистится через 30 секунд");
    });
    on!(ui, app, on_copy_key, |s, u, index| {
        let key = s.selected_account()?.keys.get(index.max(0) as usize).context("такого ключа уже нет")?.clone();
        clipboard::copy_secret(&key)?;
        view::status(&u, "Ключ скопирован. Буфер очистится через 30 секунд");
    });
    on!(ui, app, on_copy_totp, |s, u| {
        let secret = s.selected_account()?.totp_secret.clone();
        let code = totp::code_at(&secret, totp::unix_now()).context("ключ для кодов не читается")?;
        clipboard::copy_secret(&code)?;
        view::status(&u, format!("Код скопирован, действует ещё {} с", totp::seconds_left(totp::unix_now())));
    });
    on!(ui, app, on_take_code, |s, u, index| {
        let a = s.selected_account_mut()?;
        let code = a.backup_codes.get_mut(index as usize).context("нет такого кода")?;
        if code.used {
            return Ok(());
        }
        code.used = true;
        let text = code.code.clone();
        a.updated = util::now();
        s.save()?;
        clipboard::copy_secret(&text)?;
        view::status(&u, format!("Код {text} скопирован и зачёркнут"));
    });
    on!(ui, app, on_move_to_latest, |s, u| {
        let a = s.selected_account()?;
        let latest = s.vault.latest_version(a.person_id, a.category_id).context("у категории нет общего пароля")?;
        let a = s.selected_account_mut()?;
        a.shared_version = Some(latest);
        a.updated = util::now();
        s.save()?;
        view::status(&u, format!("Аккаунт перенесён на v{latest}"));
    });

    // ---- аккаунт: добавление, правка, удаление ----
    on!(ui, app, on_add_account, |s, u| {
        open_form(s, &u, None);
    });
    on!(ui, app, on_edit_account, |s, u| {
        let id = s.selected;
        open_form(s, &u, Some(id));
    });
    on!(ui, app, on_form_selection_changed, |s, u| {
        form_recalc(s, &u);
    });
    on!(ui, app, on_form_kind_changed, |s, u| {
        // новый ключ удобнее сразу положить к остальным ключам
        if u.get_form_kind() == FORM_KEY && s.category == 0 {
            let v = &s.vault;
            let own = || v.categories.iter().find(|c| c.kind == CategoryKind::Individual).map(|c| c.id);
            if let Some(i) = v.find_category_by_name("Ключи").or_else(own).and_then(|id| s.form_categories.iter().position(|c| *c == id)) {
                u.set_form_category_index(i as i32);
            }
        }
        u.set_dialog_error(SharedString::new());
        form_recalc(s, &u);
    });
    on!(ui, app, on_generate_form_password, |s, u| {
        u.set_form_password(util::generate_password().into());
        u.set_dialog_error(SharedString::new());
    });
    on!(ui, app, on_save_account, |s, u| {
        if let Err(e) = save_form(s, &u) {
            u.set_dialog_error(format!("{e:#}").into());
        }
    });
    on!(ui, app, on_ask_delete_account, |s, u| {
        let id = s.form_edit.unwrap_or(s.selected);
        let a = s.vault.account(id).context("аккаунт не выбран")?;
        let (name, is_key) = (a.service.clone(), a.is_key());
        let title = if is_key { "Удалить запись с ключами?" } else { "Удалить аккаунт?" };
        let text = format!("«{name}» исчезнет из базы. Прошлая версия базы останется в папке «копии» рядом с ней.");
        ask(s, &u, Confirm::DeleteAccount(id), title.into(), text);
    });
    on!(ui, app, on_confirm_yes, |s, u| {
        let message = match std::mem::replace(&mut s.confirm, Confirm::Nothing) {
            Confirm::Nothing => return Ok(()),
            Confirm::RemoveTotp(id) => {
                let a = s.vault.account_mut(id).context("аккаунт уже удалён")?;
                a.totp_secret.clear();
                a.updated = util::now();
                let message = format!("Ключ для кодов «{}» удалён", a.service);
                s.save_keeping_copy()?;
                u.set_dialog(0);
                view::status(&u, message);
                return Ok(());
            }
            Confirm::DeleteAccount(id) => {
                let name = s.vault.account(id).map(|a| a.service.clone()).unwrap_or_default();
                s.vault.delete_account(id);
                s.selected = 0;
                s.form_edit = None;
                format!("«{name}» удалён")
            }
            Confirm::DeletePerson(id) => {
                let name = s.vault.person(id).map(|p| p.name.clone()).unwrap_or_default();
                let n = s.vault.delete_person(id);
                if s.person == id {
                    s.person = s.vault.people.first().map(|p| p.id).unwrap_or(0);
                    s.category = 0;
                }
                s.selected = 0;
                format!("«{name}» удалён{}", with_accounts(n))
            }
            Confirm::DeleteCategory(id) => {
                let name = s.vault.category(id).map(|c| c.name.clone()).unwrap_or_default();
                let n = s.vault.delete_category(id);
                if s.category == id {
                    s.category = 0;
                }
                s.selected = 0;
                format!("Категория «{name}» удалена{}", with_accounts(n))
            }
        };
        s.save_keeping_copy()?;
        u.set_dialog(0);
        u.set_pane(PANE_LIST);
        view::status(&u, message);
    });

    // ---- профили и категории ----
    on!(ui, app, on_add_person, |s, u| {
        s.person_edit = None;
        u.set_person_edit(false);
        u.set_person_name(SharedString::new());
        u.set_person_color((s.vault.people.len() % view::PALETTE_SIZE as usize) as i32);
        u.set_dialog_error(SharedString::new());
        u.set_dialog(2);
    });
    on!(ui, app, on_edit_person, |s, u, id| {
        let p = s.vault.person(id as u64).context("профиль не найден")?;
        u.set_person_name(p.name.clone().into());
        u.set_person_color(p.color as i32);
        s.person_edit = Some(id as u64);
        u.set_person_edit(true);
        u.set_dialog_error(SharedString::new());
        u.set_dialog(2);
    });
    on!(ui, app, on_save_person, |s, u| {
        let name = u.get_person_name().trim().to_string();
        if name.is_empty() {
            u.set_dialog_error("Впиши название профиля".into());
            return Ok(());
        }
        if s.vault.find_person_by_name(&name).is_some_and(|other| Some(other) != s.person_edit) {
            u.set_dialog_error("Профиль с таким названием уже есть".into());
            return Ok(());
        }
        let color = u.get_person_color().clamp(0, view::PALETTE_SIZE as i32 - 1) as u8;
        if let Some(id) = s.person_edit {
            let p = s.vault.people.iter_mut().find(|p| p.id == id).context("профиль уже удалён")?;
            p.name = name.clone();
            p.color = color;
            s.save()?;
            u.set_dialog(0);
            view::status(&u, "Изменения сохранены");
            return Ok(());
        }
        let id = s.vault.alloc_id();
        s.vault.people.push(Person { id, name: name.clone(), color });
        s.save()?;
        s.person = id;
        s.category = 0;
        s.selected = 0;
        clear_search(s, &u);
        u.set_dialog(0);
        u.set_pane(PANE_LIST);
        u.set_tab(1);
        view::status(&u, format!("«{name}» добавлен"));
    });
    on!(ui, app, on_ask_delete_person, |s, u| {
        let id = s.person_edit.context("профиль не выбран")?;
        if s.vault.people.len() <= 1 {
            u.set_dialog_error("Это единственный профиль в базе: его удалить нельзя".into());
            return Ok(());
        }
        let name = s.vault.person(id).map(|p| p.name.clone()).unwrap_or_default();
        let n = s.vault.accounts.iter().filter(|a| a.person_id == id).count();
        let shared = s.vault.shared.iter().filter(|x| x.person_id == id).count();
        let what = goes_too(n, shared).map(|x| format!("Вместе с ним исчезнут {x}.")).unwrap_or("Аккаунтов в этом профиле нет.".into());
        let text = format!("{what} Прошлая версия базы останется в папке «копии».");
        ask(s, &u, Confirm::DeletePerson(id), format!("Удалить «{name}»?"), text);
    });
    on!(ui, app, on_add_category, |s, u| {
        s.category_edit = None;
        u.set_category_edit(false);
        u.set_category_name(SharedString::new());
        u.set_category_shared(true);
        u.set_category_color((s.vault.categories.len() % view::PALETTE_SIZE as usize) as i32);
        u.set_dialog_error(SharedString::new());
        u.set_dialog(3);
    });
    on!(ui, app, on_edit_category, |s, u, id| {
        let c = s.vault.category(id as u64).context("категория не найдена")?;
        u.set_category_name(c.name.clone().into());
        u.set_category_color(c.color as i32);
        u.set_category_shared(c.kind == CategoryKind::Shared);
        let kind = if c.kind == CategoryKind::Shared { "общий пароль на всю категорию" } else { "свой пароль у каждого аккаунта" };
        u.set_category_kind_note(format!("Пароли в этой категории: {kind}. Вид категории после создания не меняется.").into());
        u.set_category_place(s.vault.categories.iter().position(|c| c.id == id as u64).unwrap_or(0) as i32);
        u.set_category_total(s.vault.categories.len() as i32);
        s.category_edit = Some(id as u64);
        u.set_category_edit(true);
        u.set_dialog_error(SharedString::new());
        u.set_dialog(3);
    });
    on!(ui, app, on_save_category, |s, u| {
        let name = u.get_category_name().trim().to_string();
        if name.is_empty() {
            u.set_dialog_error("Впиши название".into());
            return Ok(());
        }
        if name.to_lowercase() == "все" {
            u.set_dialog_error("«Все» — это полный список. Выбери другое название".into());
            return Ok(());
        }
        if s.vault.find_category_by_name(&name).is_some_and(|other| Some(other) != s.category_edit) {
            u.set_dialog_error("Категория с таким названием уже есть".into());
            return Ok(());
        }
        let color = u.get_category_color().clamp(0, view::PALETTE_SIZE as i32 - 1) as u8;
        if let Some(id) = s.category_edit {
            let c = s.vault.categories.iter_mut().find(|c| c.id == id).context("категория уже удалена")?;
            c.name = name.clone();
            c.color = color;
            s.vault.move_category(id, u.get_category_place().max(0) as usize);
            s.save()?;
            u.set_dialog(0);
            view::status(&u, "Изменения сохранены");
            return Ok(());
        }
        let id = s.vault.alloc_id();
        let kind = if u.get_category_shared() { CategoryKind::Shared } else { CategoryKind::Individual };
        s.vault.categories.push(Category { id, name: name.clone(), color, kind });
        s.save()?;
        s.category = id;
        s.selected = 0;
        clear_search(s, &u);
        u.set_dialog(0);
        u.set_pane(PANE_LIST);
        u.set_tab(1);
        view::status(&u, format!("Категория «{name}» создана"));
    });
    on!(ui, app, on_move_category, |s, u, id, place| {
        if s.vault.move_category(id as u64, place.max(0) as usize) {
            s.save()?;
        }
    });
    on!(ui, app, on_ask_delete_category, |s, u| {
        let id = s.category_edit.context("категория не выбрана")?;
        if s.vault.categories.len() <= 1 {
            u.set_dialog_error("Это единственная категория: её удалить нельзя".into());
            return Ok(());
        }
        let name = s.vault.category(id).map(|c| c.name.clone()).unwrap_or_default();
        let n = s.vault.accounts.iter().filter(|a| a.category_id == id).count();
        let shared = s.vault.shared.iter().filter(|x| x.category_id == id).count();
        let what = goes_too(n, shared).map(|x| format!("Вместе с ней во всех профилях исчезнут {x}.")).unwrap_or("Аккаунтов в ней нет.".into());
        let text = format!("{what} Прошлая версия базы останется в папке «копии».");
        ask(s, &u, Confirm::DeleteCategory(id), format!("Удалить категорию «{name}»?"), text);
    });

    // ---- общие пароли ----
    on!(ui, app, on_open_shared, |s, u, person, category| {
        let (person, category) = (person as u64, category as u64);
        s.shared_target = (person, category);
        let v = &s.vault;
        let cat_name = v.category(category).map(|c| c.name.clone()).unwrap_or_default();
        let mut versions: Vec<(u32, String)> = v
            .shared_for(person, category)
            .iter()
            .flat_map(|x| &x.versions)
            .map(|x| {
                let n = v.accounts_on_version(person, category, x.version);
                (x.version, format!("v{} · с {} · {n} {}", x.version, util::human_date(&x.created), util::plural(n, "аккаунт", "аккаунта", "аккаунтов")))
            })
            .collect();
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        u.set_shared_title(format!("Общий пароль «{cat_name}»").into());
        u.set_shared_versions(strings(versions.iter().map(|x| x.1.clone()).collect()));
        u.set_shared_version_index(0);
        u.set_shared_mode(0);
        s.shared_versions = versions.into_iter().map(|x| x.0).collect();
        s.shared_typed.clear();
        s.shared_shown = (0, 0);
        shared_recalc(s, &u);
        u.set_dialog(4);
    });
    on!(ui, app, on_shared_mode_changed, |s, u| {
        shared_switch(s, &u);
    });
    on!(ui, app, on_generate_shared_password, |s, u| {
        u.set_shared_password(util::generate_password().into());
        u.set_dialog_error(SharedString::new());
    });
    on!(ui, app, on_save_shared, |s, u| {
        let password = u.get_shared_password().to_string();
        if password.trim().is_empty() {
            u.set_dialog_error(if u.get_shared_mode() == SHARED_FIX { "Впиши пароль" } else { "Впиши пароль или нажми «Сгенерировать»" }.into());
            return Ok(());
        }
        if u.get_shared_mode() == SHARED_FIX {
            return fix_shared(s, &u, &password);
        }
        let (person, category) = s.shared_target;
        if let Some(latest) = s.vault.latest_version(person, category).filter(|x| s.vault.shared_version_password(person, category, *x) == Some(password.as_str())) {
            u.set_dialog_error(format!("Это и есть текущий пароль, версия v{latest}").into());
            return Ok(());
        }
        let had_accounts = s.vault.accounts.iter().any(|a| a.person_id == person && a.category_id == category && !a.is_key());
        let n = s.vault.add_shared_version(person, category, &password, &util::now());
        if n == 1 {
            // первый общий пароль: аккаунты без пароля сразу на него
            for a in s.vault.accounts.iter_mut().filter(|a| a.person_id == person && a.category_id == category && a.shared_version.is_none() && !a.is_key()) {
                a.shared_version = Some(1);
            }
        }
        s.save()?;
        u.set_dialog(0);
        let msg = if n > 1 && had_accounts {
            format!("Создана версия v{n}. Переноси аккаунты по одному, когда сменишь пароль на сайте")
        } else {
            format!("Общий пароль сохранён, версия v{n}")
        };
        view::status(&u, msg);
    });

    // ---- одноразовые коды ----
    on!(ui, app, on_open_codes, |s, u| {
        let a = s.selected_account()?;
        u.set_codes_owner(a.service.clone().into());
        s.codes_for = a.id;
        u.set_codes_text(SharedString::new());
        u.set_dialog_error(SharedString::new());
        u.set_dialog(5);
    });
    on!(ui, app, on_save_codes, |s, u| {
        let codes = excel::parse_codes(&u.get_codes_text());
        if codes.is_empty() {
            u.set_dialog_error("Не вижу ни одного кода".into());
            return Ok(());
        }
        let n = codes.len();
        let a = s.vault.account_mut(s.codes_for).context("аккаунт уже удалён")?;
        a.backup_codes = codes.into_iter().map(|code| BackupCode { code, used: false }).collect();
        a.updated = util::now();
        s.save_keeping_copy()?;
        u.set_dialog(0);
        view::status(&u, format!("Сохранено резервных кодов: {n}"));
    });
    on!(ui, app, on_open_totp, |s, u| {
        let a = s.selected_account()?;
        u.set_codes_owner(a.service.clone().into());
        u.set_totp_exists(!a.totp_secret.is_empty());
        s.codes_for = a.id;
        u.set_totp_input(SharedString::new());
        u.set_dialog_error(SharedString::new());
        u.set_dialog(6);
    });
    on!(ui, app, on_save_totp, |s, u| {
        if let Some(what) = totp::unusual(&u.get_totp_input()) {
            u.set_dialog_error(format!("Ссылка для кодов другого вида ({what}). Ключница считает только обычные: 6 цифр, шаг 30 секунд, SHA-1").into());
            return Ok(());
        }
        let Some(secret) = totp::normalize_secret(&u.get_totp_input()) else {
            u.set_dialog_error("Ключ не читается. Нужны буквы A–Z и цифры 2–7, как показывает сайт, или ссылка otpauth://".into());
            return Ok(());
        };
        let a = s.vault.account_mut(s.codes_for).context("аккаунт уже удалён")?;
        a.totp_secret = secret;
        a.updated = util::now();
        s.save_keeping_copy()?;
        u.set_dialog(0);
        view::status(&u, "Ключ сохранён. Сверь код с телефоном");
    });
    on!(ui, app, on_remove_totp, |s, u| {
        let a = s.vault.account(s.codes_for).context("аккаунт уже удалён")?;
        let text = format!(
            "Коды для «{}» больше не будут показываться. Если вход на сайте всё ещё спрашивает код, сначала проверь, что он есть в телефоне. Прошлая версия базы останется в папке «копии».",
            a.service
        );
        ask(s, &u, Confirm::RemoveTotp(s.codes_for), "Удалить ключ для кодов?".into(), text);
    });

    // ---- главная ----
    on_home!(ui, app, on_query_edited, |s, u, text| {
        s.home_query = text.to_string();
    });
    on_home!(ui, app, on_accepted, |s, u| {
        match home::first_result(s) {
            Some((person, account)) => open_in_vault(s, &u, person, 0, account),
            None => {
                u.set_tab(2);
                let q = s.home_query.clone();
                chat::send(s, &u, &q);
            }
        }
    });
    on_home!(ui, app, on_ask, |s, u| {
        u.set_tab(2);
        let q = s.home_query.clone();
        if q.trim().is_empty() {
            chat::ensure_server(s);
        } else {
            chat::send(s, &u, &q);
        }
    });

    // ---- вход, блокировка, безопасность ----
    on_lock!(ui, app, on_submit, |s, u| {
        lock::submit(s, &u);
    });
    on_lock!(ui, app, on_lock, |s, u| {
        lock::lock(s, &u);
    });
    on_lock!(ui, app, on_open_security, |s, u| {
        lock::open_security(s, &u);
    });
    on_lock!(ui, app, on_change_password, |s, u| {
        lock::change_password(s, &u);
    });
    on_lock!(ui, app, on_set_pin, |s, u| {
        lock::set_pin(s, &u);
    });
    on_lock!(ui, app, on_clear_pin, |s, u| {
        lock::clear_pin(s, &u);
    });
    on_lock!(ui, app, on_enable_encryption, |s, u| {
        lock::enable_encryption(s, &u);
    });
    on_lock!(ui, app, on_disable_encryption, |s, u| {
        lock::disable_encryption(s, &u);
    });

    // ---- ассистент ----
    on!(ui, app, on_toggle_theme, |s, u| {
        let dark = !view::is_dark();
        view::set_dark(dark);
        u.global::<Theme>().set_dark(dark);
        s.store.save_settings(&storage::Settings { light: !dark })?;
    });
    on!(ui, app, on_assistant_opened, |s, u| {
        chat::ensure_server(s);
    });
    on_chat!(ui, app, on_send, |s, u, text| {
        chat::send(s, &u, &text);
    });
    on_chat!(ui, app, on_stop, |s, u| {
        chat::stop(s);
    });
    on_chat!(ui, app, on_typed, |s, u, id, password| {
        chat::typed(s, id as u64, &password);
    });
    on_chat!(ui, app, on_new_chat, |s, u| {
        chat::new_chat(s);
    });
    on_chat!(ui, app, on_toggle_secret, |s, u, index| {
        chat::toggle_secret(s, index.max(0) as usize);
    });
    on_chat!(ui, app, on_copy_secret, |s, u, id| {
        chat::copy_secret(s, &u, id as u64)?;
    });
    on_chat!(ui, app, on_copy_key, |s, u, id, index| {
        chat::copy_key(s, &u, id as u64, index.max(0) as usize)?;
    });
    on_chat!(ui, app, on_copy_code, |s, u, id| {
        chat::copy_code(s, &u, id as u64)?;
    });
    on_chat!(ui, app, on_open_account, |s, u, person, account| {
        open_in_vault(s, &u, person as u64, 0, account as u64);
    });
    on_chat!(ui, app, on_apply, |s, u, id, password| {
        chat::apply(s, id as u64, &password)?;
    });
    on_chat!(ui, app, on_cancel, |s, u, id| {
        chat::cancel(s, id as u64);
    });
    on_chat!(ui, app, on_copy_text, |s, u, index| {
        chat::copy_text(s, &u, index.max(0) as usize)?;
    });
    on_chat!(ui, app, on_undo, |s, u, id| {
        chat::undo(s, id as u64)?;
    });
    on_home!(ui, app, on_open_account, |s, u, person, account| {
        open_in_vault(s, &u, person as u64, 0, account as u64);
    });
    on_home!(ui, app, on_open_filter, |s, u, person, category, account| {
        open_in_vault(s, &u, person as u64, category as u64, account as u64);
    });
    on_home!(ui, app, on_copy_password, |s, u, id| {
        let a = s.vault.account(id as u64).context("аккаунт не найден")?;
        if a.is_key() {
            clipboard::copy_secret(&a.keys.join("\r\n"))?;
            let what = if a.keys.len() == 1 { "Ключ" } else { "Все ключи" };
            view::status(&u, format!("{what} от {} в буфере. Он очистится через 30 секунд", a.service));
            return Ok(());
        }
        let pw = s.vault.effective_password(a).unwrap_or_default();
        if pw.is_empty() {
            return Err(anyhow!("У этого аккаунта не задан пароль"));
        }
        clipboard::copy_secret(&pw)?;
        view::status(&u, format!("Пароль от {} скопирован. Буфер очистится через 30 секунд", a.service));
    });
    on_home!(ui, app, on_copy_code, |s, u, id| {
        let a = s.vault.account(id as u64).context("аккаунт не найден")?;
        let code = totp::code_at(&a.totp_secret, totp::unix_now()).context("ключ для кодов не читается")?;
        clipboard::copy_secret(&code)?;
        view::status(&u, format!("Код для {} скопирован, действует ещё {} с", a.service, totp::seconds_left(totp::unix_now())));
    });

    on!(ui, app, on_close_dialog, |s, u| {
        // «Отмена» в вопросе об удалении возвращает в окно, из которого спросили, со всем набранным
        let back = if u.get_dialog() == DIALOG_CONFIRM { s.confirm_from } else { 0 };
        s.confirm = Confirm::Nothing;
        u.set_dialog(back);
        u.set_dialog_error(SharedString::new());
    });

    // ---- Excel: окно выбора файла открываем, не держа состояние занятым ----
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_export_excel(move || {
            let Some(ui) = weak.upgrade() else { return };
            let start_dir = app.borrow().store.dir.parent().map(|p| p.to_path_buf());
            let mut dialog = rfd::FileDialog::new()
                .set_title("Куда сохранить таблицу")
                .add_filter("Excel", &["xlsx"])
                .set_file_name("Ключница.xlsx");
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let Some(path) = dialog.save_file() else { return };
            let result = excel::export(&app.borrow().vault, &path);
            match result {
                Ok(n) => view::status(&ui, format!("Выгружено аккаунтов: {n}. Пароли в файле открытым текстом")),
                Err(e) => view::status(&ui, format!("Не удалось выгрузить: {e:#}")),
            }
        });
    }
    {
        let app = app.clone();
        let weak = ui.as_weak();
        ui.on_import_excel(move || {
            let Some(ui) = weak.upgrade() else { return };
            let start_dir = app.borrow().store.dir.parent().map(|p| p.to_path_buf());
            let mut dialog = rfd::FileDialog::new()
                .set_title("Какую таблицу загрузить")
                .add_filter("Excel", &["xlsx", "xlsm", "xls", "ods"]);
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let Some(path) = dialog.pick_file() else { return };
            let mut guard = app.borrow_mut();
            let s: &mut App = &mut guard;
            let person = s.person;
            let result = excel::import(&mut s.vault, &path, person, &util::now()).and_then(|report| {
                s.save()?;
                Ok(report)
            });
            match result {
                Ok(report) => view::status(&ui, report.summary()),
                Err(e) => view::status(&ui, format!("Не удалось загрузить: {e:#}")),
            }
            view::refresh(s, &ui);
        });
    }

    // ---- код из приложения тикает ----
    let timer = slint::Timer::default();
    {
        let app = app.clone();
        let weak = ui.as_weak();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(500), move || {
            if let (Some(ui), Ok(mut s)) = (weak.upgrade(), app.try_borrow_mut()) {
                view::tick(&mut s, &ui);
            }
        });
    }

    if let Some(q) = args.chat.as_ref().filter(|_| app.borrow().store.is_open()) {
        ui.set_tab(2);
        chat::send(&mut app.borrow_mut(), &ui, q);
        view::refresh(&mut app.borrow_mut(), &ui);
    }

    let result = ui.run().context("окно закрылось с ошибкой");
    // Модель выгружаем сразу, не дожидаясь выхода из процесса.
    APP.with(|cell| cell.borrow_mut().take());
    app.borrow_mut().chat.server = None;
    result
}
