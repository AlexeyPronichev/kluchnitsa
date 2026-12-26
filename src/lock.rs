//! Мастер-пароль, блокировка и PIN: логика экрана `LockScreen` и окна «Безопасность».
//! Argon2 думает около полсекунды, поэтому пароль проверяется в фоновом потоке,
//! а результат возвращается в окно через `with_app`.
//! Кода восстановления нет: забытый мастер-пароль не восстановить.

use anyhow::Result;
use slint::{ComponentHandle, SharedString};

use crate::crypto::{self, Envelope, Key, Slot, KIND_PASSWORD};
use crate::storage::Contents;
use crate::{chat, demo, view, App, AppWindow, LockData};

pub const OPEN: i32 = 0;
pub const CREATE: i32 = 1;
pub const UNLOCK: i32 = 3;
pub const LOCKED: i32 = 5;

/// Сколько неверных попыток подряд терпит PIN, прежде чем потребовать мастер-пароль.
const PIN_ATTEMPTS: u32 = 5;

#[derive(Default)]
pub struct LockState {
    /// Зашифрованный файл, пока база при запуске ещё не открыта.
    pub envelope: Option<Envelope>,
    /// Заполнить пустую базу выдуманными данными (`--demo`).
    pub demo: bool,
    pub busy: bool,
    pub pin_failures: u32,
}

fn data(ui: &AppWindow) -> LockData<'_> {
    ui.global::<LockData>()
}

/// Выполнить долгую работу в фоне и вернуть результат в поток окна.
fn work<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(&mut App, &AppWindow, T) + Send + 'static,
) {
    std::thread::spawn(move || {
        let result = job();
        let _ = slint::invoke_from_event_loop(move || crate::with_app(move |app, ui| done(app, ui, result)));
    });
}

/// Переключить экран, очистив поля ввода и сообщения.
pub fn show(app: &mut App, ui: &AppWindow, mode: i32) {
    let d = data(ui);
    d.set_password(SharedString::new());
    d.set_password2(SharedString::new());
    d.set_error(SharedString::new());
    d.set_pin_set(app.store.pin.is_some());
    d.set_pin_blocked(app.lock.pin_failures >= PIN_ATTEMPTS);
    d.set_encrypted(app.store.is_encrypted());
    d.set_mode(mode);
}

fn fail(ui: &AppWindow, message: impl Into<SharedString>) {
    data(ui).set_error(message.into());
}

fn set_busy(app: &mut App, ui: &AppWindow, busy: bool) {
    app.lock.busy = busy;
    data(ui).set_busy(busy);
}

fn reset_view(app: &mut App) {
    app.person = app.vault.people.first().map(|p| p.id).unwrap_or(0);
    app.category = 0;
    app.selected = 0;
    app.shown = false;
}

fn open_with(env: &Envelope, secret: &str) -> Result<Option<(Key, Contents)>> {
    match env.unlock(KIND_PASSWORD, secret)? {
        Some((key, plain)) => Ok(Some((key, Contents::decode(&plain)?))),
        None => Ok(None),
    }
}

/// База открыта: показать её.
fn opened(app: &mut App, ui: &AppWindow, vault: crate::model::Vault) {
    if let Err(e) = app.store.secure_leftovers() {
        view::status(ui, format!("Не удалось убрать открытые файлы старой базы: {e:#}"));
    }
    app.vault = vault;
    app.lock.envelope = None;
    app.lock.pin_failures = 0;
    if app.lock.demo && app.vault.accounts.is_empty() {
        app.vault = demo::vault();
        if let Err(e) = app.save() {
            view::status(ui, format!("{e:#}"));
        }
    }
    reset_view(app);
    show(app, ui, OPEN);
    view::refresh(app, ui);
}

/// Главная кнопка экрана (и Enter в последнем поле).
pub fn submit(app: &mut App, ui: &AppWindow) {
    if app.lock.busy {
        return;
    }
    match data(ui).get_mode() {
        CREATE => create(app, ui),
        UNLOCK => unlock(app, ui),
        LOCKED => unlock_locked(app, ui),
        _ => {}
    }
}

fn create(app: &mut App, ui: &AppWindow) {
    let d = data(ui);
    if d.get_create_plain() {
        if app.lock.demo && app.vault.accounts.is_empty() {
            app.vault = demo::vault();
        }
        if let Err(e) = app.store.create_plain(&mut app.vault) {
            return fail(ui, format!("{e:#}"));
        }
        reset_view(app);
        show(app, ui, OPEN);
        view::refresh(app, ui);
        return;
    }
    let password = d.get_password().to_string();
    if let Some(problem) = crypto::new_password_problem(&password, &d.get_password2()) {
        return fail(ui, problem);
    }
    set_busy(app, ui, true);
    work(
        move || crypto::create(&password),
        |app, ui, result| {
            set_busy(app, ui, false);
            let created = result.and_then(|(key, slots)| {
                if app.lock.demo && app.vault.accounts.is_empty() {
                    app.vault = demo::vault();
                }
                app.store.create(key, slots, &mut app.vault)
            });
            match created {
                Ok(()) => {
                    reset_view(app);
                    show(app, ui, OPEN);
                    view::refresh(app, ui);
                    view::status(ui, "База создана и зашифрована");
                }
                Err(e) => fail(ui, format!("{e:#}")),
            }
        },
    );
}

fn unlock(app: &mut App, ui: &AppWindow) {
    let password = data(ui).get_password().to_string();
    if password.is_empty() {
        return fail(ui, "Нужен мастер-пароль");
    }
    let Some(env) = app.lock.envelope.clone() else { return };
    set_busy(app, ui, true);
    work(
        move || {
            let result = open_with(&env, &password);
            (env, result)
        },
        |app, ui, (env, result)| {
            set_busy(app, ui, false);
            match result {
                Ok(Some((key, contents))) => {
                    app.store.install(key, env.slots, contents.pin);
                    opened(app, ui, contents.vault);
                }
                Ok(None) => {
                    data(ui).set_password(SharedString::new());
                    fail(ui, "Неверный мастер-пароль");
                }
                Err(e) => fail(ui, format!("{e:#}")),
            }
        },
    );
}

fn unlock_locked(app: &mut App, ui: &AppWindow) {
    let input = data(ui).get_password().to_string();
    if input.is_empty() {
        return fail(ui, if app.store.pin.is_some() { "Нужен PIN или мастер-пароль" } else { "Нужен мастер-пароль" });
    }
    // Мастер-пароль не бывает короче 8 символов, поэтому 4–6 цифр — это PIN.
    if crypto::valid_pin(&input) {
        let Some(pin) = app.store.pin.clone() else {
            return fail(ui, "PIN не задан. Нужен мастер-пароль");
        };
        if app.lock.pin_failures >= PIN_ATTEMPTS {
            return fail(ui, "PIN отключён после 5 неверных попыток. Нужен мастер-пароль");
        }
        if crypto::check_pin(&pin, &input) {
            app.lock.pin_failures = 0;
            show(app, ui, OPEN);
        } else {
            wrong(app, ui);
        }
        return;
    }
    let (Some(slot), Some(key)) = (app.store.slot(KIND_PASSWORD), app.store.key()) else { return };
    set_busy(app, ui, true);
    work(
        move || slot.open(&input).map(|k| k.is_some_and(|k| *k == *key)),
        |app, ui, result| {
            set_busy(app, ui, false);
            match result {
                Ok(true) => {
                    app.lock.pin_failures = 0;
                    show(app, ui, OPEN);
                }
                Ok(false) => wrong(app, ui),
                Err(e) => fail(ui, format!("{e:#}")),
            }
        },
    );
}

fn wrong(app: &mut App, ui: &AppWindow) {
    app.lock.pin_failures += 1;
    let d = data(ui);
    d.set_password(SharedString::new());
    d.set_pin_blocked(app.lock.pin_failures >= PIN_ATTEMPTS);
    let message = match app.store.pin {
        Some(_) if app.lock.pin_failures == PIN_ATTEMPTS => "Неверно. PIN отключён после 5 неверных попыток, теперь нужен мастер-пароль",
        Some(_) if app.lock.pin_failures < PIN_ATTEMPTS => "Неверный PIN или пароль",
        _ => "Неверный мастер-пароль",
    };
    fail(ui, message);
}

/// Замочек в шапке.
pub fn lock(app: &mut App, ui: &AppWindow) {
    // Без мастер-пароля блокировку нечем было бы снять.
    if !app.store.is_encrypted() {
        return;
    }
    app.shown = false;
    chat::hide_secrets(app);
    chat::render(app, ui);
    ui.set_dialog(0);
    show(app, ui, LOCKED);
}

// ---------- окно «Безопасность» ----------

pub fn open_security(app: &mut App, ui: &AppWindow) {
    if !app.store.is_open() {
        return;
    }
    let d = data(ui);
    d.set_sec_current(SharedString::new());
    d.set_sec_new(SharedString::new());
    d.set_sec_repeat(SharedString::new());
    d.set_sec_pin(SharedString::new());
    d.set_sec_error(SharedString::new());
    d.set_sec_busy(false);
    d.set_sec_tab(0);
    d.set_pin_set(app.store.pin.is_some());
    d.set_encrypted(app.store.is_encrypted());
    ui.set_dialog(8);
}

fn sec_fail(ui: &AppWindow, message: impl Into<SharedString>) {
    data(ui).set_sec_error(message.into());
}

/// Включить шифрование для базы без пароля.
pub fn enable_encryption(app: &mut App, ui: &AppWindow) {
    let d = data(ui);
    if d.get_sec_busy() || app.store.is_encrypted() {
        return;
    }
    let password = d.get_sec_new().to_string();
    if let Some(problem) = crypto::new_password_problem(&password, &d.get_sec_repeat()) {
        return sec_fail(ui, problem);
    }
    d.set_sec_busy(true);
    d.set_sec_error(SharedString::new());
    work(
        move || crypto::create(&password),
        |app, ui, result| {
            data(ui).set_sec_busy(false);
            match result.and_then(|(key, slots)| app.store.create(key, slots, &mut app.vault)) {
                Ok(()) => {
                    data(ui).set_encrypted(true);
                    data(ui).set_pin_set(false);
                    ui.set_dialog(0);
                    view::status(ui, "Шифрование включено: база и копии зашифрованы, открытые файлы удалены");
                }
                Err(e) => sec_fail(ui, format!("{e:#}")),
            }
        },
    );
}

pub fn disable_encryption(app: &mut App, ui: &AppWindow) {
    with_current_password(
        app,
        ui,
        |_| Ok(()),
        |app, ui, ()| match app.store.disable_encryption(&app.vault) {
            Ok(()) => {
                app.lock.pin_failures = 0;
                data(ui).set_encrypted(false);
                data(ui).set_pin_set(false);
                ui.set_dialog(0);
                view::status(ui, "Шифрование выключено: база и копии хранятся открытыми файлами");
            }
            Err(e) => sec_fail(ui, format!("{e:#}")),
        },
    );
}

/// Проверить текущий пароль в фоне и, если он верный, выполнить `job` с ключом данных.
fn with_current_password<T: Send + 'static>(
    app: &mut App,
    ui: &AppWindow,
    job: impl FnOnce(&Key) -> Result<T> + Send + 'static,
    done: impl FnOnce(&mut App, &AppWindow, T) + Send + 'static,
) {
    let d = data(ui);
    if d.get_sec_busy() {
        return;
    }
    let current = d.get_sec_current().to_string();
    if current.is_empty() {
        return sec_fail(ui, "Нужен текущий мастер-пароль");
    }
    let (Some(slot), Some(key)) = (app.store.slot(KIND_PASSWORD), app.store.key()) else { return };
    d.set_sec_busy(true);
    d.set_sec_error(SharedString::new());
    work(
        move || -> Result<Option<T>> {
            match slot.open(&current)? {
                Some(k) if *k == *key => Ok(Some(job(&key)?)),
                _ => Ok(None),
            }
        },
        move |app, ui, result| {
            data(ui).set_sec_busy(false);
            match result {
                Ok(Some(value)) => done(app, ui, value),
                Ok(None) => sec_fail(ui, "Текущий мастер-пароль неверный"),
                Err(e) => sec_fail(ui, format!("{e:#}")),
            }
        },
    );
}

pub fn change_password(app: &mut App, ui: &AppWindow) {
    let d = data(ui);
    let new = d.get_sec_new().to_string();
    if let Some(problem) = crypto::new_password_problem(&new, &d.get_sec_repeat()) {
        return sec_fail(ui, problem);
    }
    with_current_password(
        app,
        ui,
        move |key| Slot::seal(KIND_PASSWORD, &new, key),
        |app, ui, slot| match app.store.replace_slot(slot, &app.vault) {
            Ok(()) => {
                ui.set_dialog(0);
                view::status(ui, "Мастер-пароль изменён. Копии базы открываются новым паролем");
            }
            Err(e) => sec_fail(ui, format!("{e:#}")),
        },
    );
}

pub fn set_pin(app: &mut App, ui: &AppWindow) {
    let pin = data(ui).get_sec_pin().to_string();
    if !crypto::valid_pin(&pin) {
        return sec_fail(ui, "PIN — от 4 до 6 цифр");
    }
    with_current_password(
        app,
        ui,
        move |_| crypto::hash_pin(&pin),
        |app, ui, hash| match app.store.set_pin(Some(hash), &app.vault) {
            Ok(()) => {
                app.lock.pin_failures = 0;
                data(ui).set_pin_set(true);
                ui.set_dialog(0);
                view::status(ui, "PIN задан. Он снимает блокировку, при запуске нужен мастер-пароль");
            }
            Err(e) => sec_fail(ui, format!("{e:#}")),
        },
    );
}

pub fn clear_pin(app: &mut App, ui: &AppWindow) {
    with_current_password(
        app,
        ui,
        |_| Ok(()),
        |app, ui, ()| match app.store.set_pin(None, &app.vault) {
            Ok(()) => {
                data(ui).set_pin_set(false);
                ui.set_dialog(0);
                view::status(ui, "PIN убран");
            }
            Err(e) => sec_fail(ui, format!("{e:#}")),
        },
    );
}
