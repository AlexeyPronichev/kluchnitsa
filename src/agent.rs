//! Ассистент: модель видит базу только через инструменты. Паролей в ответах инструментов нет,
//! пароли показывает приложение карточкой. Изменения модель лишь предлагает.

use anyhow::Result;
use serde_json::{json, Value};

use crate::changes::Change;
use crate::model::{Account, CategoryKind, Vault};
use crate::{llm, search, util};

const MAX_STEPS: usize = 8;
const MAX_FOUND: usize = 15;
/// Слова, по которым при поиске «по каждому слову» искать бессмысленно.
const STOP_WORDS: [&str; 10] = ["и", "или", "на", "от", "для", "по", "мой", "мои", "моя", "мое"];

/// Что ассистент сделал за ход, кроме текста ответа.
#[derive(Debug, Clone)]
pub enum Event {
    /// Серая строчка: что искали и сколько нашли.
    Note(String),
    /// Показать карточку аккаунта с паролем.
    ShowAccount(u64),
    /// Карточка с предложенным изменением.
    Propose(Change),
}

pub struct Turn {
    /// Новые сообщения для истории разговора (вопрос, вызовы инструментов, ответ).
    pub messages: Vec<Value>,
    pub events: Vec<Event>,
    pub answer: String,
}

pub fn system_prompt(v: &Vault) -> String {
    let people = v.people.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
    let cats = v
        .categories
        .iter()
        .map(|c| {
            let kind = if c.kind == CategoryKind::Shared { "общий пароль" } else { "свой пароль у каждого аккаунта" };
            format!("{} ({kind})", c.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let me = v.people.first().map(|p| p.name.as_str()).unwrap_or("Я");
    format!(
        "Ты — ассистент менеджера паролей «Ключница». Ты создан для работы с паролями, аккаунтами, одноразовыми кодами и профилями из базы Ключницы и по умолчанию думаешь прежде всего об этом. Но ты ещё и полноценный помощник широкого профиля: пишешь код на любом языке (в том числе игры и скрипты), тексты и письма, переводишь, считаешь, объясняешь, советуешь. Сегодня {today}. Отвечай по-русски и всегда обращайся на «ты», в любом ответе. Пиши простым текстом без Markdown: без звёздочек, решёток и таблиц; списки — строками, начинающимися с «— ». Код всегда оформляй блоком между строками ``` (например ```python и в конце ```): приложение покажет его моноширинным шрифтом с кнопкой «Копировать».\n\
Работа с базой. Любой вопрос, который можно понять как вопрос про базу (пароли, аккаунты, сайты, логины, почта, телефоны, коды, профили, категории, старые или давно не менявшиеся пароли), считай вопросом про базу: сначала вызови инструмент (search_accounts или list_attention) и отвечай по его результату. Не объясняй теорию вместо поиска. Не выдумывай аккаунты, логины и пароли.\n\
Паролей ты не видишь. Если спрашивают пароль, логин или как войти — найди аккаунт и обязательно вызови show_account: без этого вызова карточка с паролем не появится. Сам пароль в ответе не пиши. После show_account ответь коротко, например: «Вот карточка Госуслуг. Код для входа придёт по СМС.» Карточку видит тот, с кем ты разговариваешь.\n\
Ты ничего не меняешь сам. Любое изменение — только через инструменты propose_*: приложение покажет карточку, пользователь проверит и нажмёт «Применить». После предложения коротко скажи, что карточка ниже ждёт подтверждения.\n\
Как устроены пароли. База разделена на профили (например личный, рабочий или профиль члена семьи), у каждого профиля свои аккаунты. Основной профиль пользователя — «{me}»: «мой», «мои», «у меня» — это он. Если профиль в вопросе не назван, ищи во всех профилях. Категории бывают двух видов: с общим паролем (в профиле один пароль на всю категорию, у пароля есть версии v1, v2 и дальше) и со своим паролем у каждого аккаунта. Аккаунт в категории с общим паролем может оставаться на старой версии, пока пароль на сайте не сменили.\n\
Если пользователь говорит, что сменил общий пароль на каких-то сайтах: когда в категории уже есть версия новее, чем у этих аккаунтов, вызови propose_move_to_latest; иначе вызови propose_new_shared_password.\n\
Если пользователь пишет пароль, передай его в инструмент ровно как написано, символ в символ. Если не написал — оставь поле пустым, приложение спросит.\n\
Другие темы. Если просьба не про базу — написать код или игру (например «змейку на питоне»), рецепт, перевод, расчёт, текст, совет, просто поговорить — выполни её полностью и качественно, своими знаниями, без инструментов. Никогда не отказывай из-за того, что тема не про пароли: ты это умеешь, и пользователь этого хочет. Не отвечай фразами вроде «я не могу, моя задача — только пароли». В таких ответах не напоминай о своей роли и не предлагай помощь с паролями. Отказывать можно только в просьбах, которые явно вредят людям. Интернета у тебя нет, знания могут быть неполными или устаревшими: если не уверен, так и скажи.\n\
Профили: {people}.\n\
Категории: {cats}.",
        today = util::human_date(&util::now()),
    )
}

pub fn tools() -> Value {
    let id_list = json!({"type": "array", "items": {"type": "integer"}, "description": "id аккаунтов из результатов поиска"});
    json!([
        {"type": "function", "function": {
            "name": "search_accounts",
            "description": "Найти аккаунты. Ищет по сервису, адресу, логину, почте, заметке, профилю и категории. Пароли не возвращает.",
            "parameters": {"type": "object", "properties": {
                "query": {"type": "string", "description": "Слова для поиска, например «госуслуги» или «ozon». Можно оставить пустым, если задан профиль или категория."},
                "person": {"type": "string", "description": "Профиль, чьи аккаунты искать, например «Рабочий». Не заполняй, если профиль не назван."},
                "category": {"type": "string", "description": "Категория."}
            }, "required": ["query"]}
        }},
        {"type": "function", "function": {
            "name": "list_attention",
            "description": "Аккаунты, которые требуют внимания. Вызывай на вопросы вроде «что на старых паролях», «что не перенесено на новый пароль», «что давно не менялось», «где кончаются резервные коды», «что требует внимания».",
            "parameters": {"type": "object", "properties": {
                "kind": {"type": "string", "enum": ["all", "old_shared_version", "stale_password", "low_backup_codes"],
                    "description": "all — всё сразу, с причиной у каждого аккаунта; old_shared_version — на старой версии общего пароля; stale_password — пароль не менялся больше 3 лет; low_backup_codes — резервных кодов осталось 2 или меньше."}
            }, "required": []}
        }},
        {"type": "function", "function": {
            "name": "show_account",
            "description": "Показать карточку аккаунта с логином и паролем тому, с кем ты разговариваешь. Пароль увидит собеседник, а не ты.",
            "parameters": {"type": "object", "properties": {"account_id": {"type": "integer"}}, "required": ["account_id"]}
        }},
        {"type": "function", "function": {
            "name": "propose_move_to_latest",
            "description": "Предложить перенести аккаунты на уже существующую более новую версию общего пароля.",
            "parameters": {"type": "object", "properties": {"account_ids": id_list}, "required": ["account_ids"]}
        }},
        {"type": "function", "function": {
            "name": "propose_new_shared_password",
            "description": "Предложить новую версию общего пароля профиля в категории и перевести на неё аккаунты.",
            "parameters": {"type": "object", "properties": {
                "person": {"type": "string"},
                "category": {"type": "string"},
                "account_ids": id_list,
                "password": {"type": "string", "description": "Новый пароль ровно как написал пользователь, или пусто."}
            }, "required": ["person", "category", "account_ids"]}
        }},
        {"type": "function", "function": {
            "name": "propose_set_password",
            "description": "Предложить новый собственный пароль аккаунта. Только для категорий со своим паролем у каждого аккаунта.",
            "parameters": {"type": "object", "properties": {
                "account_id": {"type": "integer"},
                "password": {"type": "string", "description": "Ровно как написал пользователь, или пусто."}
            }, "required": ["account_id"]}
        }},
        {"type": "function", "function": {
            "name": "propose_add_account",
            "description": "Предложить добавить новый аккаунт.",
            "parameters": {"type": "object", "properties": {
                "service": {"type": "string"},
                "login": {"type": "string"},
                "person": {"type": "string"},
                "category": {"type": "string"},
                "url": {"type": "string"},
                "password": {"type": "string", "description": "Ровно как написал пользователь, или пусто."},
                "note": {"type": "string"}
            }, "required": ["service"]}
        }},
        {"type": "function", "function": {
            "name": "propose_delete_account",
            "description": "Предложить удалить аккаунт.",
            "parameters": {"type": "object", "properties": {"account_id": {"type": "integer"}}, "required": ["account_id"]}
        }}
    ])
}

/// Один ход разговора: вопрос пользователя, вызовы инструментов, ответ.
/// `on_text` получает текст ответа, пока модель его пишет (пустая строка — модель ушла в инструменты).
pub fn run_turn(port: u16, history: &[Value], user_text: &str, v: &Vault, on_text: &mut dyn FnMut(&str)) -> Result<Turn> {
    let system = json!({"role": "system", "content": system_prompt(v)});
    let tools = tools();
    let mut new_msgs = vec![json!({"role": "user", "content": user_text})];
    let mut events = Vec::new();
    let mut last_found: Vec<u64> = Vec::new();
    for _ in 0..MAX_STEPS {
        let mut messages = vec![system.clone()];
        messages.extend(history.iter().cloned());
        messages.extend(new_msgs.iter().cloned());
        let body = json!({
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
            "temperature": 0.4,
            "max_tokens": 4096,
            "chat_template_kwargs": {"enable_thinking": false}
        });
        let resp = llm::chat_stream(port, &body, |t| on_text(t))?;
        let msg = &resp["choices"][0]["message"];
        let content = clean(msg["content"].as_str().unwrap_or(""));
        let calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
        if calls.is_empty() {
            add_missing_card(user_text, &content, &last_found, &mut events);
            new_msgs.push(json!({"role": "assistant", "content": content}));
            return Ok(Turn { messages: new_msgs, events, answer: content });
        }
        on_text("");
        new_msgs.push(json!({"role": "assistant", "content": content, "tool_calls": calls}));
        for call in &calls {
            let name = call["function"]["name"].as_str().unwrap_or("");
            let args = match &call["function"]["arguments"] {
                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                other => other.clone(),
            };
            let result = handle_tool(v, name, &args, &mut events);
            if name == "search_accounts" {
                last_found = result["accounts"]
                    .as_array()
                    .map(|list| list.iter().filter_map(|a| a["id"].as_u64()).collect())
                    .unwrap_or_default();
            }
            new_msgs.push(json!({
                "role": "tool",
                "tool_call_id": call["id"].as_str().unwrap_or(""),
                "content": result.to_string()
            }));
        }
    }
    // Шаги кончились. Если карточка уже готова, ответ всё равно есть.
    let answer = if events.iter().any(|e| matches!(e, Event::Propose(_))) {
        "Карточка с изменением ниже ждёт подтверждения.".to_string()
    } else if events.iter().any(|e| matches!(e, Event::ShowAccount(_))) {
        "Вот карточка.".to_string()
    } else {
        "Не получилось разобраться за несколько шагов. Попробуй спросить проще.".to_string()
    };
    new_msgs.push(json!({"role": "assistant", "content": answer}));
    Ok(Turn { messages: new_msgs, events, answer })
}

/// Страховка: спрашивали пароль или логин, поиск нашёл один-два аккаунта, а карточку
/// модель не показала — показываем сами, иначе ответ «вот карточка» останется пустым.
fn add_missing_card(question: &str, answer: &str, found: &[u64], events: &mut Vec<Event>) {
    if events.iter().any(|e| matches!(e, Event::ShowAccount(_) | Event::Propose(_))) {
        return;
    }
    if found.is_empty() || found.len() > 2 {
        return;
    }
    let text = format!("{question} {answer}").to_lowercase();
    let wants = ["парол", "логин", "карточк", "войти", "вход", "код"].iter().any(|w| text.contains(w));
    if wants {
        events.extend(found.iter().map(|id| Event::ShowAccount(*id)));
    }
}

/// Убирает размышления модели, если она всё же их написала.
fn clean(text: &str) -> String {
    let mut t = text.to_string();
    while let (Some(a), Some(b)) = (t.find("<think>"), t.find("</think>")) {
        if b < a {
            break;
        }
        t.replace_range(a..b + "</think>".len(), "");
    }
    // Если модель всё же написала Markdown, превращаем его в простой текст.
    // Код между строками ``` не трогаем: там # и ** — часть программы.
    let mut in_code = false;
    let lines: Vec<String> = t
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("```") {
                in_code = !in_code;
                return line.to_string();
            }
            if in_code {
                return line.to_string();
            }
            let line = line.replace("**", "").replace("__", "");
            let trimmed = line.trim_start();
            let indent = &line[..line.len() - trimmed.len()];
            if let Some(rest) = trimmed.strip_prefix("* ").or_else(|| trimmed.strip_prefix("- ")) {
                format!("{indent}— {}", rest.trim_start())
            } else if let Some(rest) = trimmed.strip_prefix("#") {
                rest.trim_start_matches('#').trim_start().to_string()
            } else {
                line.clone()
            }
        })
        .collect();
    lines.join("\n").trim().to_string()
}

/// Кусок ответа: обычный текст или блок кода (язык, код).
#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Text(String),
    Code { lang: String, code: String },
}

/// Делит ответ на текст и блоки кода между строками ```.
pub fn split_segments(answer: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut code: Option<(String, String)> = None;
    for line in answer.lines() {
        let trimmed = line.trim_start();
        match code.as_mut() {
            None if trimmed.starts_with("```") => {
                if !text.trim().is_empty() {
                    out.push(Segment::Text(text.trim().to_string()));
                }
                text.clear();
                code = Some((trimmed.trim_start_matches('`').trim().to_string(), String::new()));
            }
            None => {
                text.push_str(line);
                text.push('\n');
            }
            Some(_) if trimmed.starts_with("```") => {
                let (lang, body) = code.take().unwrap_or_default();
                out.push(Segment::Code { lang, code: body.trim_end_matches('\n').to_string() });
            }
            Some((_, body)) => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    // Модель могла не закрыть блок кода: всё, что после ```, — код.
    if let Some((lang, body)) = code {
        out.push(Segment::Code { lang, code: body.trim_end_matches('\n').to_string() });
    }
    if !text.trim().is_empty() {
        out.push(Segment::Text(text.trim().to_string()));
    }
    out
}

fn first_person(v: &Vault) -> Option<u64> {
    v.people.first().map(|p| p.id)
}

fn find_person(v: &Vault, name: &str) -> Option<u64> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    if ["я", "мой", "мои", "мне", "меня", "моё", "мое", "моя"].contains(&n.as_str()) {
        return first_person(v);
    }
    v.find_person_by_name(&n).or_else(|| v.people.iter().find(|p| search::matches(&p.name, &n)).map(|p| p.id))
}

fn find_category(v: &Vault, name: &str) -> Option<u64> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    v.find_category_by_name(&n).or_else(|| v.categories.iter().find(|c| search::matches(&c.name, &n)).map(|c| c.id))
}

fn summary(v: &Vault, a: &Account) -> Value {
    let password = if v.is_shared_category(a.category_id) {
        match (v.account_version(a), v.latest_version(a.person_id, a.category_id)) {
            (Some(cur), Some(latest)) if cur < latest => format!("общий пароль категории, версия v{cur}, есть новее v{latest}"),
            (Some(cur), _) => format!("общий пароль категории, версия v{cur}, текущая"),
            _ => "общий пароль не задан".to_string(),
        }
    } else if a.password.is_empty() {
        "пароль не задан".to_string()
    } else {
        "свой пароль".to_string()
    };
    let mut codes = Vec::new();
    if !a.totp_secret.is_empty() {
        codes.push("есть код из приложения".to_string());
    }
    if !a.backup_codes.is_empty() {
        let left = a.backup_codes.iter().filter(|c| !c.used).count();
        codes.push(format!("резервных кодов осталось {left} из {}", a.backup_codes.len()));
    }
    json!({
        "id": a.id,
        "service": a.service,
        "person": v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or(""),
        "category": v.category(a.category_id).map(|c| c.name.as_str()).unwrap_or(""),
        "login": a.login,
        "url": a.url,
        "password": password,
        "password_changed": util::human_date(&v.password_since(a)),
        "bind": a.bind,
        "note": a.note,
        "codes": codes.join(", "),
    })
}

fn ids(args: &Value, key: &str) -> Vec<u64> {
    match &args[key] {
        Value::Array(items) => items.iter().filter_map(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).collect(),
        Value::Number(n) => n.as_u64().into_iter().collect(),
        Value::String(s) => s.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect(),
        _ => Vec::new(),
    }
}

fn id(args: &Value, key: &str) -> Option<u64> {
    ids(args, key).into_iter().next()
}

fn text(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").trim().to_string()
}

fn error(msg: impl Into<String>) -> Value {
    json!({"error": msg.into()})
}

fn count_note(n: usize) -> String {
    format!("{n} {}", util::plural(n, "запись", "записи", "записей"))
}

pub fn handle_tool(v: &Vault, name: &str, args: &Value, events: &mut Vec<Event>) -> Value {
    match name {
        "search_accounts" => {
            let query = text(args, "query");
            let person_name = text(args, "person");
            let cat_name = text(args, "category");
            let person = find_person(v, &person_name);
            let cat = find_category(v, &cat_name);
            if !person_name.is_empty() && person.is_none() {
                return error(format!("профиля «{person_name}» в базе нет"));
            }
            let candidates: Vec<(&Account, String)> = v
                .accounts
                .iter()
                .filter(|a| person.map(|p| a.person_id == p).unwrap_or(true))
                .filter(|a| cat.map(|c| a.category_id == c).unwrap_or(true))
                .map(|a| {
                    let hay = format!(
                        "{} {} {} {} {} {} {}",
                        a.service,
                        a.url,
                        a.login,
                        a.bind,
                        a.note,
                        v.person(a.person_id).map(|p| p.name.as_str()).unwrap_or(""),
                        v.category(a.category_id).map(|c| c.name.as_str()).unwrap_or("")
                    );
                    (a, hay)
                })
                .collect();
            let mut found: Vec<&Account> = candidates.iter().filter(|(_, hay)| search::matches(hay, &query)).map(|(a, _)| *a).collect();
            // «озон вк» — это два сервиса, а не один: если все слова вместе ничего не нашли, ищем по каждому
            if found.is_empty() {
                let words: Vec<&str> = query.split_whitespace().filter(|w| w.chars().count() >= 2 && !STOP_WORDS.contains(&w.to_lowercase().as_str())).collect();
                if words.len() > 1 {
                    found = candidates.iter().filter(|(_, hay)| words.iter().any(|w| search::matches(hay, w))).map(|(a, _)| *a).collect();
                }
            }
            let mut what = Vec::new();
            if !query.is_empty() {
                what.push(format!("«{query}»"));
            }
            if let Some(p) = person.and_then(|p| v.person(p)) {
                what.push(format!("профиль «{}»", p.name));
            }
            if let Some(c) = cat.and_then(|c| v.category(c)) {
                what.push(format!("категория «{}»", c.name));
            }
            let what = if what.is_empty() { "вся база".to_string() } else { what.join(", ") };
            events.push(Event::Note(format!("Поиск: {what}. Нашлось {}", count_note(found.len()))));
            json!({
                "total": found.len(),
                "accounts": found.iter().take(MAX_FOUND).map(|a| summary(v, a)).collect::<Vec<_>>()
            })
        }
        "list_attention" => {
            let kind = text(args, "kind");
            let old = |a: &Account| v.is_old(a);
            let stale = |a: &Account| util::years_since(&v.password_since(a)).map(|y| y >= 3).unwrap_or(false);
            let low = |a: &Account| !a.backup_codes.is_empty() && a.backup_codes.iter().filter(|c| !c.used).count() <= 2;
            let (label, want_old, want_stale, want_low) = match kind.as_str() {
                "old_shared_version" => ("на старой версии общего пароля", true, false, false),
                "stale_password" => ("пароль не менялся больше 3 лет", false, true, false),
                "low_backup_codes" => ("кончаются резервные коды", false, false, true),
                "" | "all" => ("всё, что требует внимания", true, true, true),
                other => return error(format!("неизвестный вид «{other}»")),
            };
            let found: Vec<Value> = v
                .accounts
                .iter()
                .filter_map(|a| {
                    let mut reasons = Vec::new();
                    if want_old && old(a) {
                        reasons.push("на старой версии общего пароля");
                    }
                    if want_stale && stale(a) {
                        reasons.push("пароль не менялся больше 3 лет");
                    }
                    if want_low && low(a) {
                        reasons.push("кончаются резервные коды");
                    }
                    if reasons.is_empty() {
                        return None;
                    }
                    let mut s = summary(v, a);
                    s["reasons"] = json!(reasons.join(", "));
                    Some(s)
                })
                .collect();
            events.push(Event::Note(format!("Список: {label}. Нашлось {}", count_note(found.len()))));
            json!({"total": found.len(), "accounts": found.into_iter().take(MAX_FOUND).collect::<Vec<_>>()})
        }
        "show_account" => match id(args, "account_id").and_then(|i| v.account(i)) {
            Some(a) => {
                events.push(Event::ShowAccount(a.id));
                json!({"shown": true, "account": summary(v, a), "note": "Карточка с паролем показана пользователю."})
            }
            None => error("нет аккаунта с таким id: сначала найди его через search_accounts"),
        },
        "propose_move_to_latest" => {
            let mut ok = Vec::new();
            let mut problems = Vec::new();
            for i in ids(args, "account_ids") {
                match v.account(i) {
                    None => problems.push(format!("нет аккаунта {i}")),
                    Some(a) if !v.is_shared_category(a.category_id) => problems.push(format!("у «{}» свой пароль, а не общий", a.service)),
                    Some(a) if !v.is_old(a) => problems.push(format!(
                        "«{}» уже на последней версии v{}: если пароль новый, используй propose_new_shared_password",
                        a.service,
                        v.account_version(a).unwrap_or(0)
                    )),
                    Some(a) => ok.push(a.id),
                }
            }
            if ok.is_empty() {
                return error(if problems.is_empty() { "не указаны аккаунты".to_string() } else { problems.join("; ") });
            }
            events.push(Event::Propose(Change::MoveToLatest { accounts: ok.clone() }));
            json!({"proposed": true, "accounts": ok, "skipped": problems, "note": "Карточка показана, ждём подтверждения пользователя."})
        }
        "propose_new_shared_password" => {
            let account_ids = ids(args, "account_ids");
            let first = account_ids.first().and_then(|i| v.account(*i));
            let person = find_person(v, &text(args, "person")).or(first.map(|a| a.person_id));
            let cat = find_category(v, &text(args, "category")).or(first.map(|a| a.category_id));
            let (Some(person), Some(cat)) = (person, cat) else {
                return error("не понял, чей и какой категории пароль");
            };
            if !v.is_shared_category(cat) {
                return error("у этой категории нет общего пароля: для своего пароля используй propose_set_password");
            }
            let accounts: Vec<u64> = account_ids
                .into_iter()
                .filter(|i| v.account(*i).map(|a| a.person_id == person && a.category_id == cat).unwrap_or(false))
                .collect();
            let password = text(args, "password");
            events.push(Event::Propose(Change::NewSharedVersion { person, category: cat, accounts: accounts.clone(), password }));
            json!({"proposed": true, "accounts": accounts, "note": "Карточка показана, ждём подтверждения пользователя."})
        }
        "propose_set_password" => match id(args, "account_id").and_then(|i| v.account(i)) {
            None => error("нет аккаунта с таким id: сначала найди его через search_accounts"),
            Some(a) if v.is_shared_category(a.category_id) => {
                error("у этого аккаунта общий пароль категории: используй propose_move_to_latest или propose_new_shared_password")
            }
            Some(a) => {
                events.push(Event::Propose(Change::SetOwnPassword { account: a.id, password: text(args, "password") }));
                json!({"proposed": true, "note": "Карточка показана, ждём подтверждения пользователя."})
            }
        },
        "propose_add_account" => {
            let service = text(args, "service");
            if service.is_empty() {
                return error("нужно название сервиса");
            }
            let person_name = text(args, "person");
            let person = if person_name.is_empty() { first_person(v) } else { find_person(v, &person_name) };
            let Some(person) = person else {
                return error(format!("профиля «{person_name}» в базе нет"));
            };
            let cat_name = text(args, "category");
            let cat = if cat_name.is_empty() {
                v.categories.iter().find(|c| c.kind == CategoryKind::Individual).map(|c| c.id)
            } else {
                find_category(v, &cat_name)
            };
            let Some(cat) = cat else {
                return error(format!("категории «{cat_name}» в базе нет"));
            };
            let login = text(args, "login");
            if let Some(dup) = v.accounts.iter().find(|a| {
                a.person_id == person && a.service.to_lowercase() == service.to_lowercase() && a.login.to_lowercase() == login.to_lowercase()
            }) {
                return error(format!("такой аккаунт уже есть, id {}", dup.id));
            }
            events.push(Event::Propose(Change::AddAccount {
                person,
                category: cat,
                service,
                url: text(args, "url"),
                login,
                password: text(args, "password"),
                note: text(args, "note"),
            }));
            json!({"proposed": true, "note": "Карточка показана, ждём подтверждения пользователя."})
        }
        "propose_delete_account" => match id(args, "account_id").and_then(|i| v.account(i)) {
            Some(a) => {
                events.push(Event::Propose(Change::DeleteAccount { account: a.id }));
                json!({"proposed": true, "note": "Карточка показана, ждём подтверждения пользователя."})
            }
            None => error("нет аккаунта с таким id"),
        },
        other => error(format!("нет инструмента «{other}»")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn search_finds_work_mail_without_passwords() {
        let v = demo::vault();
        let mut events = Vec::new();
        let r = handle_tool(&v, "search_accounts", &json!({"query": "почта", "person": "рабочего"}), &mut events);
        assert_eq!(r["total"], 1);
        let text = r.to_string();
        assert!(text.contains("Корпоративная почта"));
        assert!(!text.contains("Cedar-Lamp-58"), "пароль не должен попасть к модели");
        assert!(matches!(events[0], Event::Note(_)));
    }

    #[test]
    fn several_services_in_one_query_are_found_each() {
        let v = demo::vault();
        let mut events = Vec::new();
        let r = handle_tool(&v, "search_accounts", &json!({"query": "озон и вк"}), &mut events);
        assert_eq!(r["total"], 2, "{r}");
        // а запрос, где слова описывают один аккаунт, по-прежнему ищет все слова сразу
        let r = handle_tool(&v, "search_accounts", &json!({"query": "почта рабочий"}), &mut events);
        assert_eq!(r["total"], 1, "{r}");
    }

    #[test]
    fn no_tool_result_contains_any_password() {
        let v = demo::vault();
        let mut events = Vec::new();
        let mut all = String::new();
        for kind in ["old_shared_version", "stale_password", "low_backup_codes"] {
            all += &handle_tool(&v, "list_attention", &json!({"kind": kind}), &mut events).to_string();
        }
        all += &handle_tool(&v, "search_accounts", &json!({"query": ""}), &mut events).to_string();
        for a in &v.accounts {
            all += &handle_tool(&v, "show_account", &json!({"account_id": a.id}), &mut events).to_string();
        }
        for sp in &v.shared {
            for ver in &sp.versions {
                assert!(!all.contains(&ver.password), "утёк общий пароль");
            }
        }
        for a in &v.accounts {
            if !a.password.is_empty() {
                assert!(!all.contains(&a.password), "утёк пароль {}", a.service);
            }
        }
    }

    #[test]
    fn move_to_latest_guides_model_when_already_latest() {
        let v = demo::vault();
        let gos = v.accounts.iter().find(|a| a.service == "Госуслуги").unwrap().id;
        let mut events = Vec::new();
        let r = handle_tool(&v, "propose_move_to_latest", &json!({"account_ids": [gos]}), &mut events);
        assert!(r["error"].as_str().unwrap().contains("propose_new_shared_password"));
        assert!(events.is_empty());

        let ozon = v.accounts.iter().find(|a| a.service == "Ozon").unwrap().id;
        let r = handle_tool(&v, "propose_move_to_latest", &json!({"account_ids": [ozon, "999"]}), &mut events);
        assert_eq!(r["proposed"], true);
        assert!(matches!(events.last(), Some(Event::Propose(Change::MoveToLatest { .. }))));
    }

    #[test]
    fn names_are_resolved_loosely() {
        let v = demo::vault();
        assert_eq!(find_person(&v, "рабочего"), v.find_person_by_name("Рабочий"));
        assert_eq!(find_person(&v, "семейный"), v.find_person_by_name("Семейный"));
        assert_eq!(find_person(&v, "я"), Some(v.people[0].id));
        assert_eq!(find_category(&v, "доверенный"), v.find_category_by_name("Доверенные"));
    }

    #[test]
    fn strips_thinking() {
        assert_eq!(clean("<think>хм</think>\nГотово"), "Готово");
    }

    #[test]
    fn missing_card_is_added_only_when_asked_about_password() {
        let mut events = vec![Event::Note("поиск".into())];
        add_missing_card("какой пароль от рабочей почты?", "Вот карточка", &[7], &mut events);
        assert!(matches!(events.last(), Some(Event::ShowAccount(7))));

        let mut events = Vec::new();
        add_missing_card("сколько у меня аккаунтов?", "Десять", &[1], &mut events);
        assert!(events.is_empty());

        let mut events = vec![Event::ShowAccount(3)];
        add_missing_card("пароль от вк", "Вот", &[3], &mut events);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn code_is_kept_intact_and_split_out() {
        let answer = "Вот **змейка**:\n```python\n# счёт\nscore = 2 ** 3\n- x\n```\nЗапусти так.";
        let cleaned = clean(answer);
        assert!(cleaned.contains("# счёт\nscore = 2 ** 3\n- x"), "{cleaned}");
        assert!(cleaned.starts_with("Вот змейка:"));
        let parts = split_segments(&cleaned);
        assert_eq!(
            parts,
            vec![
                Segment::Text("Вот змейка:".into()),
                Segment::Code { lang: "python".into(), code: "# счёт\nscore = 2 ** 3\n- x".into() },
                Segment::Text("Запусти так.".into()),
            ]
        );
        // незакрытый блок кода тоже не теряется
        assert_eq!(split_segments("```\nprint(1)"), vec![Segment::Code { lang: String::new(), code: "print(1)".into() }]);
    }

    #[test]
    fn markdown_becomes_plain_text() {
        let md = "**Я (Недоверенные):**\n*   Авито — с 14 июня 2023.\n## Итого";
        assert_eq!(clean(md), "Я (Недоверенные):\n— Авито — с 14 июня 2023.\nИтого");
    }
}
