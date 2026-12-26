//! Вкладка «Ассистент»: разговор, карточки, запуск модели и применение предложенных изменений.
//! Модель отвечает в отдельном потоке на копии базы; результат возвращается в окно.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::agent::{self, Event};
use crate::changes::Change;
use crate::model::Vault;
use crate::view::model;
use crate::{clipboard, llm, totp, util, view, App, AppWindow, ChatData, ChatItem};

const HIDDEN: &str = "••••••••••••";

pub enum Entry {
    User(String),
    Assistant(String),
    Note(String),
    Error(String),
    Account { id: u64, revealed: bool },
    Proposal(u64),
    Code { lang: String, code: String },
}

pub enum ProposalState {
    Pending,
    Applied(String),
    Closed(String),
}

pub struct Proposal {
    pub id: u64,
    change: Change,
    title: String,
    rows: Vec<String>,
    password_label: String,
    password: String,
    state: ProposalState,
    error: String,
    before: Option<Vault>,
    after_changes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelState {
    Off,
    Loading,
    Ready,
    Failed(String),
}

pub struct Chat {
    /// Строки разговора в окне. Живут всё время: иначе при каждом обновлении слетали бы выделение
    /// и недописанный пароль на карточке.
    items: Rc<VecModel<ChatItem>>,
    pub entries: Vec<Entry>,
    pub history: Vec<Value>,
    /// Что пользователь сделал с карточками после последнего вопроса: модель узнает об этом со следующим.
    notes: Vec<String>,
    /// Сколько пометок ушло с текущим вопросом: если модель не ответит, они уйдут со следующим.
    notes_sent: usize,
    pub proposals: Vec<Proposal>,
    pub busy: bool,
    /// Текст ответа, пока модель его пишет.
    pub live: String,
    live_tick: i32,
    /// Вопрос, на который модель сейчас отвечает.
    asked: String,
    /// Номер разговора. Меняется, когда ответ больше не нужен: по нему поток модели узнаёт, что пора остановиться.
    generation: Arc<AtomicU64>,
    next_proposal: u64,
    pub model: ModelState,
    pub server: Option<llm::Server>,
    pub app_dir: PathBuf,
}

impl Chat {
    pub fn new(app_dir: PathBuf) -> Chat {
        Chat {
            items: Rc::default(),
            entries: Vec::new(),
            history: Vec::new(),
            notes: Vec::new(),
            notes_sent: 0,
            proposals: Vec::new(),
            busy: false,
            live: String::new(),
            live_tick: 0,
            asked: String::new(),
            generation: Arc::default(),
            next_proposal: 1,
            model: ModelState::Off,
            server: None,
            app_dir,
        }
    }
}

fn code_for(secret: &str) -> String {
    totp::code_at(secret, totp::unix_now())
        .map(|c| format!("{} {}", &c[..3], &c[3..]))
        .unwrap_or_default()
}

/// Строка не изменилась. Списки внутри неё сравниваются по содержимому.
fn same(a: &ChatItem, b: &ChatItem) -> bool {
    let equal = |x: &ModelRc<SharedString>, y: &ModelRc<SharedString>| x.iter().eq(y.iter());
    let bare = |x: &ChatItem| ChatItem { keys: ModelRc::default(), rows: ModelRc::default(), ..x.clone() };
    equal(&a.keys, &b.keys) && equal(&a.rows, &b.rows) && bare(a) == bare(b)
}

/// Меняет в списке только то, что изменилось.
fn update(list: &VecModel<ChatItem>, items: Vec<ChatItem>) {
    while list.row_count() > items.len() {
        list.remove(list.row_count() - 1);
    }
    for (i, item) in items.into_iter().enumerate() {
        match list.row_data(i) {
            None => list.push(item),
            Some(old) if !same(&old, &item) => list.set_row_data(i, item),
            Some(_) => {}
        }
    }
}

/// Перерисовывает вкладку ассистента.
pub fn render(app: &App, ui: &AppWindow) {
    let chat = &app.chat;
    let v = &app.vault;
    let items: Vec<ChatItem> = chat
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let index = i as i32;
            match e {
                Entry::User(t) => ChatItem { kind: 0, index, text: t.into(), ..Default::default() },
                Entry::Assistant(t) => ChatItem { kind: 1, index, text: t.into(), ..Default::default() },
                Entry::Note(t) => ChatItem { kind: 2, index, text: t.into(), ..Default::default() },
                Entry::Error(t) => ChatItem { kind: 3, index, text: t.into(), ..Default::default() },
                Entry::Code { lang, code } => ChatItem { kind: 6, index, title: lang.into(), text: code.into(), ..Default::default() },
                Entry::Account { id, revealed } => match v.account(*id) {
                    Some(a) => {
                        let pw = v.effective_password(a).unwrap_or_default();
                        let person = v.person(a.person_id).map(|p| p.name.clone()).unwrap_or_default();
                        ChatItem {
                            kind: 4,
                            index,
                            title: format!("{} · {}", a.service, person).into(),
                            sub: a.login.clone().into(),
                            is_key: a.is_key(),
                            keys: model(a.keys.iter().map(|k| if *revealed { k.into() } else { HIDDEN.into() }).collect()),
                            secret: if pw.is_empty() {
                                "не задан".into()
                            } else if *revealed {
                                pw.into()
                            } else {
                                HIDDEN.into()
                            },
                            revealed: *revealed,
                            account_id: a.id as i32,
                            person_id: a.person_id as i32,
                            has_totp: !a.totp_secret.is_empty(),
                            code: code_for(&a.totp_secret).into(),
                            ..Default::default()
                        }
                    }
                    None => ChatItem { kind: 2, index, text: "Этого аккаунта уже нет в базе".into(), ..Default::default() },
                },
                Entry::Proposal(pid) => match chat.proposals.iter().find(|p| p.id == *pid) {
                    Some(p) => {
                        let (state, result) = match &p.state {
                            ProposalState::Pending => (0, String::new()),
                            ProposalState::Applied(s) => (1, s.clone()),
                            ProposalState::Closed(s) => (2, s.clone()),
                        };
                        ChatItem {
                            kind: 5,
                            index,
                            title: p.title.clone().into(),
                            proposal_id: p.id as i32,
                            rows: model(p.rows.iter().map(|r| SharedString::from(r.as_str())).collect()),
                            state,
                            result: result.into(),
                            password_label: p.password_label.clone().into(),
                            password: p.password.clone().into(),
                            error: p.error.clone().into(),
                            ..Default::default()
                        }
                    }
                    None => ChatItem { kind: 2, index, ..Default::default() },
                },
            }
        })
        .collect();
    let data = ui.global::<ChatData>();
    update(&chat.items, items);
    data.set_items(chat.items.clone().into());
    data.set_busy(chat.busy);
    data.set_live(chat.live.clone().into());
    data.set_live_tick(chat.live_tick);
    let (state, status) = match &chat.model {
        ModelState::Off => (0, "Модель запустится при первом вопросе".to_string()),
        ModelState::Loading => (1, "Загружаю модель…".to_string()),
        ModelState::Ready => (2, "Модель готова · работает на этом компьютере".to_string()),
        ModelState::Failed(e) => (3, e.clone()),
    };
    data.set_model_state(state);
    data.set_model_status(status.into());
}

/// Запускает llama-server, если он ещё не запущен. Модель грузится в фоне.
pub fn ensure_server(app: &mut App) {
    let chat = &mut app.chat;
    if let Some(server) = chat.server.as_mut() {
        if server.alive() {
            return;
        }
        chat.server = None;
    }
    match llm::find_files(&chat.app_dir).and_then(|files| llm::start(&files)) {
        Ok(server) => {
            let port = server.port;
            chat.server = Some(server);
            chat.model = ModelState::Loading;
            std::thread::spawn(move || {
                let result = llm::wait_ready(port, Duration::from_secs(300));
                let _ = slint::invoke_from_event_loop(move || {
                    crate::with_app(move |app, ui| {
                        if app.chat.server.as_ref().map(|s| s.port) == Some(port) {
                            app.chat.model = match result {
                                Ok(()) => ModelState::Ready,
                                Err(e) => ModelState::Failed(format!("Модель не загрузилась: {e:#}")),
                            };
                            render(app, ui);
                        }
                    })
                });
            });
        }
        Err(e) => chat.model = ModelState::Failed(format!("Модель не запустилась: {e:#}")),
    }
}

/// Отправляет вопрос модели. Ответ придёт позже и сам появится в разговоре.
pub fn send(app: &mut App, ui: &AppWindow, text: &str) {
    let text = util::plain_lines(text);
    if text.is_empty() || app.chat.busy {
        return;
    }
    ui.global::<ChatData>().set_input(SharedString::new());
    app.chat.entries.push(Entry::User(text.clone()));
    let waiting = app.chat.proposals.iter().rev().find(|p| matches!(p.state, ProposalState::Pending)).map(|p| p.id);
    if let Some(id) = waiting.filter(|_| agent::about_waiting_card(&text)) {
        let chat = &mut app.chat;
        // карточка переезжает вниз, к самому сообщению
        chat.entries.retain(|e| !matches!(e, Entry::Proposal(x) if *x == id));
        chat.entries.push(Entry::Assistant(agent::PRESS_BUTTON.into()));
        chat.entries.push(Entry::Proposal(id));
        chat.history.push(json!({"role": "user", "content": text}));
        chat.history.push(json!({"role": "assistant", "content": agent::PRESS_BUTTON}));
        return;
    }
    ensure_server(app);
    let Some(port) = app.chat.server.as_ref().map(|s| s.port) else {
        if let ModelState::Failed(e) = &app.chat.model {
            app.chat.entries.push(Entry::Error(e.clone()));
        }
        return;
    };
    app.chat.busy = true;
    app.chat.asked = text.clone();
    let current = app.chat.generation.clone();
    let generation = current.load(Ordering::SeqCst);
    let history = app.chat.history.clone();
    app.chat.notes_sent = app.chat.notes.len();
    let notes = app.chat.notes.join("\n");
    let snapshot = app.vault.clone();
    std::thread::spawn(move || {
        let mut last = std::time::Instant::now();
        let mut on_text = move |t: &str| {
            if current.load(Ordering::SeqCst) != generation {
                return false;
            }
            if !t.is_empty() && last.elapsed() < Duration::from_millis(80) {
                return true;
            }
            last = std::time::Instant::now();
            let text = t.to_string();
            let _ = slint::invoke_from_event_loop(move || {
                crate::with_app(move |app, ui| show_live(app, ui, generation, text));
            });
            true
        };
        let result = llm::wait_ready(port, Duration::from_secs(300))
            .and_then(|_| agent::run_turn(port, &history, &notes, &text, &snapshot, &mut on_text));
        let _ = slint::invoke_from_event_loop(move || {
            crate::with_app(move |app, ui| finish_turn(app, ui, generation, result));
        });
    });
}

fn finish_turn(app: &mut App, ui: &AppWindow, generation: u64, result: Result<agent::Turn>) {
    if app.chat.generation.load(Ordering::SeqCst) != generation {
        return; // пока модель думала, ответ остановили или начали новый разговор
    }
    app.chat.busy = false;
    app.chat.live.clear();
    match result {
        Ok(turn) => {
            if app.chat.model == ModelState::Loading {
                app.chat.model = ModelState::Ready;
            }
            app.chat.history.extend(turn.messages);
            let sent = app.chat.notes_sent.min(app.chat.notes.len());
            app.chat.notes.drain(..sent);
            let mut cards = Vec::new();
            for event in turn.events {
                match event {
                    Event::Note(t) => app.chat.entries.push(Entry::Note(t)),
                    Event::ShowAccount(id) => {
                        if !cards.iter().any(|c| matches!(c, Entry::Account { id: x, .. } if *x == id)) {
                            cards.push(Entry::Account { id, revealed: false });
                        }
                    }
                    Event::Propose(change) => {
                        let id = app.chat.next_proposal;
                        app.chat.next_proposal += 1;
                        let card = change.card(&app.vault);
                        app.chat.proposals.push(Proposal {
                            id,
                            change,
                            title: card.title,
                            rows: card.rows,
                            password_label: card.password_label.unwrap_or_default(),
                            password: card.password,
                            state: ProposalState::Pending,
                            error: String::new(),
                            before: None,
                            after_changes: 0,
                        });
                        cards.push(Entry::Proposal(id));
                    }
                }
            }
            push_answer(&mut app.chat, &turn.answer);
            app.chat.entries.extend(cards);
        }
        Err(e) => app.chat.entries.push(Entry::Error(format!("Модель не ответила: {e:#}"))),
    }
    render(app, ui);
}

/// Кнопка «Стоп»: написанное остаётся в разговоре, модель замолкает.
pub fn stop(app: &mut App) {
    let chat = &mut app.chat;
    if !chat.busy {
        return;
    }
    chat.generation.fetch_add(1, Ordering::SeqCst);
    chat.busy = false;
    let written = agent::clean(&std::mem::take(&mut chat.live));
    push_answer(chat, &written);
    chat.entries.push(Entry::Note("Ответ остановлен".into()));
    let answer = if written.is_empty() { "(ответ остановлен)".to_string() } else { format!("{written}\n(ответ остановлен)") };
    chat.history.push(json!({"role": "user", "content": std::mem::take(&mut chat.asked)}));
    chat.history.push(json!({"role": "assistant", "content": answer}));
}

fn push_answer(chat: &mut Chat, answer: &str) {
    for segment in agent::split_segments(answer) {
        match segment {
            agent::Segment::Text(t) => chat.entries.push(Entry::Assistant(t)),
            agent::Segment::Code { lang, code } => chat.entries.push(Entry::Code { lang, code }),
        }
    }
}

/// Блокировка: открытые в разговоре пароли и ключи снова скрыты.
pub fn hide_secrets(app: &mut App) {
    for e in &mut app.chat.entries {
        if let Entry::Account { revealed, .. } = e {
            *revealed = false;
        }
    }
}

/// Пароль на карточке печатают: запоминаем, чтобы он не пропал при переходе на другую вкладку.
pub fn typed(app: &mut App, proposal: u64, password: &str) {
    if let Some(p) = app.chat.proposals.iter_mut().find(|p| p.id == proposal) {
        p.password = password.to_string();
    }
}

pub fn new_chat(app: &mut App) {
    let chat = &mut app.chat;
    chat.generation.fetch_add(1, Ordering::SeqCst);
    chat.entries.clear();
    chat.history.clear();
    chat.notes.clear();
    chat.proposals.clear();
    chat.busy = false;
    chat.live.clear();
}

/// Текст ответа, пока модель его пишет: обновляем только его, без пересборки всего разговора.
fn show_live(app: &mut App, ui: &AppWindow, generation: u64, text: String) {
    if app.chat.generation.load(Ordering::SeqCst) != generation || !app.chat.busy {
        return;
    }
    app.chat.live = text;
    app.chat.live_tick += 1;
    let data = ui.global::<ChatData>();
    data.set_live(app.chat.live.clone().into());
    data.set_live_tick(app.chat.live_tick);
}

/// Копирует блок кода из ответа.
pub fn copy_text(app: &App, ui: &AppWindow, index: usize) -> Result<()> {
    if let Some(Entry::Code { code, .. }) = app.chat.entries.get(index) {
        clipboard::copy(code)?;
        view::status(ui, "Код скопирован");
    }
    Ok(())
}

pub fn toggle_secret(app: &mut App, index: usize) {
    if let Some(Entry::Account { revealed, .. }) = app.chat.entries.get_mut(index) {
        *revealed = !*revealed;
    }
}

pub fn copy_secret(app: &App, ui: &AppWindow, account: u64) -> Result<()> {
    let a = app.vault.account(account).ok_or_else(|| anyhow::anyhow!("аккаунт не найден"))?;
    let pw = app.vault.effective_password(a).unwrap_or_default();
    if pw.is_empty() {
        anyhow::bail!("У этого аккаунта не задан пароль");
    }
    clipboard::copy_secret(&pw)?;
    view::status(ui, format!("Пароль от {} скопирован. Буфер очистится через 30 секунд", a.service));
    Ok(())
}

pub fn copy_key(app: &App, ui: &AppWindow, account: u64, index: usize) -> Result<()> {
    let a = app.vault.account(account).ok_or_else(|| anyhow::anyhow!("запись не найдена"))?;
    let key = a.keys.get(index).ok_or_else(|| anyhow::anyhow!("такого ключа уже нет"))?;
    clipboard::copy_secret(key)?;
    view::status(ui, format!("Ключ от {} скопирован. Буфер очистится через 30 секунд", a.service));
    Ok(())
}

fn tell_model(chat: &mut Chat, what: &str) {
    chat.notes.push(format!("{} {what}]", agent::APP_NOTE));
}

pub fn copy_code(app: &App, ui: &AppWindow, account: u64) -> Result<()> {
    let a = app.vault.account(account).ok_or_else(|| anyhow::anyhow!("аккаунт не найден"))?;
    let code = totp::code_at(&a.totp_secret, totp::unix_now()).ok_or_else(|| anyhow::anyhow!("ключ для кодов не читается"))?;
    clipboard::copy_secret(&code)?;
    view::status(ui, format!("Код для {} скопирован, действует ещё {} с", a.service, totp::seconds_left(totp::unix_now())));
    Ok(())
}

pub fn apply(app: &mut App, proposal: u64, password: &str) -> Result<()> {
    let Some(idx) = app.chat.proposals.iter().position(|p| p.id == proposal) else { return Ok(()) };
    if !matches!(app.chat.proposals[idx].state, ProposalState::Pending) {
        return Ok(());
    }
    let change = app.chat.proposals[idx].change.clone();
    let before = app.vault.clone();
    match change.apply(&mut app.vault, password, &util::now()) {
        Ok(summary) => {
            let saved = if change.replaces_data() {
                app.store.save_keeping_copy(&mut app.vault)
            } else {
                app.store.save(&mut app.vault)
            };
            if let Err(e) = saved {
                app.vault = before;
                app.chat.proposals[idx].error = format!("Не удалось сохранить базу: {e:#}");
                return Ok(());
            }
            tell_model(&mut app.chat, &format!("{}. {summary}.", agent::APPLIED));
            let p = &mut app.chat.proposals[idx];
            p.state = ProposalState::Applied(summary);
            p.error.clear();
            p.before = Some(before);
            p.after_changes = app.vault.changes;
        }
        Err(e) => {
            app.vault = before;
            app.chat.proposals[idx].error = format!("{e:#}");
            // карточка стала выше: показать её низ
            app.chat.live_tick += 1;
        }
    }
    Ok(())
}

pub fn cancel(app: &mut App, proposal: u64) {
    if let Some(p) = app.chat.proposals.iter_mut().find(|p| p.id == proposal) {
        if matches!(p.state, ProposalState::Pending) {
            p.state = ProposalState::Closed("Отменено, база не изменилась".into());
            p.error.clear();
            let title = p.title.clone();
            tell_model(&mut app.chat, &format!("пользователь отменил карточку «{title}», база не изменилась."));
        }
    }
}

pub fn undo(app: &mut App, proposal: u64) -> Result<()> {
    let Some(idx) = app.chat.proposals.iter().position(|p| p.id == proposal) else { return Ok(()) };
    let p = &app.chat.proposals[idx];
    if !matches!(p.state, ProposalState::Applied(_)) {
        return Ok(());
    }
    if app.vault.changes != p.after_changes {
        app.chat.proposals[idx].error = "После этого база ещё менялась: отмени изменение вручную в хранилище".into();
        return Ok(());
    }
    let Some(before) = app.chat.proposals[idx].before.take() else { return Ok(()) };
    let current = std::mem::replace(&mut app.vault, before);
    if let Err(e) = app.store.save(&mut app.vault) {
        let before = std::mem::replace(&mut app.vault, current);
        app.chat.proposals[idx].before = Some(before);
        app.chat.proposals[idx].error = format!("Не удалось сохранить базу: {e:#}");
        return Ok(());
    }
    let title = app.chat.proposals[idx].title.clone();
    tell_model(&mut app.chat, &format!("пользователь отменил уже внесённое изменение «{title}»."));
    app.chat.proposals[idx].state = ProposalState::Closed("Изменение отменено".into());
    Ok(())
}
