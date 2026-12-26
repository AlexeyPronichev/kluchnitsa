//! Ассистент: модель видит базу только через инструменты. Паролей в ответах инструментов нет,
//! пароли показывает приложение карточкой. Изменения модель лишь предлагает.

use anyhow::Result;
use serde_json::{json, Value};

use crate::changes::{Change, Field, Place};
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
        "Ты — ассистент менеджера паролей «Ключница». Ты создан для работы с паролями, аккаунтами, одноразовыми кодами и профилями из базы Ключницы и по умолчанию думаешь прежде всего об этом. Но ты ещё и полноценный помощник широкого профиля: пишешь код на любом языке (в том числе игры и скрипты), тексты и письма, переводишь, считаешь, объясняешь, советуешь. «Ключница» — программа для Windows с вкладками «Главная», «Хранилище» и «Ассистент»; сайта и мобильного приложения у неё нет. Сегодня {today}. Отвечай по-русски и всегда обращайся на «ты», в любом ответе. Пиши простым текстом без Markdown: без звёздочек, решёток и таблиц; списки — строками, начинающимися с «— ». Код всегда оформляй блоком между строками ``` (например ```python и в конце ```): приложение покажет его моноширинным шрифтом с кнопкой «Копировать».\n\
Работа с базой. Любой вопрос, который можно понять как вопрос про базу (пароли, аккаунты, ключи и лицензии программ, сайты, логины, почта, телефоны, коды, профили, категории, старые или давно не менявшиеся пароли), считай вопросом про базу: сначала вызови инструмент (search_accounts или list_attention) и отвечай по его результату. Не объясняй теорию вместо поиска. Не выдумывай аккаунты, логины и пароли. Телефоны и почты в базе принадлежат самому пользователю: на вопрос «какой телефон у ВК» найди запись и ответь.\n\
Паролей ты не видишь. Если спрашивают пароль, логин или как войти — найди аккаунт и обязательно вызови show_account: без этого вызова карточка с паролем не появится. Сам пароль в ответе не пиши. После show_account ответь коротко, например: «Вот карточка Госуслуг. Код для входа придёт по СМС.» Карточку видит тот, с кем ты разговариваешь: пиши ему «ты увидишь», а не «пользователь увидит». Номера id в ответе не пиши, называй записи по именам.\n\
Ты ничего не меняешь сам. Любое изменение — только через инструменты propose_*: приложение покажет карточку, пользователь проверит и нажмёт «Применить». Карточка с кнопкой появляется только от вызова инструмента: не рисуй её текстом или блоком кода и не говори, что запись добавлена, пока приложение не сообщило об этом. Кнопка «Применить» есть под каждой карточкой, нажать её может только пользователь; словом «Применить» в чате изменение не вносится. Строки, которые начинаются с «[Приложение:», пишет сама программа: верь им, но не пересказывай. После предложения коротко скажи, что карточка ниже ждёт подтверждения. Если хватает названия и того, что нужно сохранить, вызывай инструмент сразу, без лишних вопросов. Если названной категории ещё нет, всё равно передай её название: приложение предложит создать её вместе с записью.\n\
Ключи. Кроме аккаунтов в базе есть записи с ключами: лицензии и ключи активации программ, без логина и пароля. Их находит тот же search_accounts, а показывает show_account: на вопрос о ключе сначала ищи, потом покажи карточку. Сам ключ виден только в карточке, в ответ его не пиши. Если пользователь просит сохранить ключ или присылает его, сразу вызови propose_add_keys и передай каждый ключ символ в символ; профиль, описание и категория необязательны, о них не спрашивай.\n\
Как устроены пароли. База разделена на профили (например личный, рабочий или профиль члена семьи), у каждого профиля свои аккаунты. Основной профиль пользователя — «{me}»: «мой», «мои», «у меня» — это он. Если профиль в вопросе не назван, ищи во всех профилях. Категории бывают двух видов: с общим паролем (в профиле один пароль на всю категорию, у пароля есть версии v1, v2 и дальше) и со своим паролем у каждого аккаунта. Аккаунт в категории с общим паролем может оставаться на старой версии, пока пароль на сайте не сменили.\n\
Если пользователь говорит, что сменил общий пароль на каких-то сайтах: когда в категории уже есть версия новее, чем у этих аккаунтов, вызови propose_move_to_latest; иначе вызови propose_new_shared_password. Присылать пароль в чат не проси.\n\
Если пользователь пишет, что ошибся или опечатался в общем пароле и хочет его исправить, вызови propose_fix_shared_password: номер версии останется прежним, а правильный пароль он сам впишет в карточке. Новую версию для опечатки не заводи и пароли присылать не проси.\n\
Чтобы поменять в записи телефон, почту, логин, адрес, название или заметку, вызови propose_edit_account. Инструменты про пароли для этого не подходят.\n\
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
            "description": "Найти аккаунты и записи с ключами. Ищет по сервису или программе, адресу, логину, почте, заметке, профилю и категории. Пароли и ключи не возвращает.",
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
            "description": "Показать карточку аккаунта с логином и паролем или карточку с ключами тому, с кем ты разговариваешь. Пароль и ключи увидит собеседник, а не ты.",
            "parameters": {"type": "object", "properties": {"account_id": {"type": "integer"}}, "required": ["account_id"]}
        }},
        {"type": "function", "function": {
            "name": "propose_move_to_latest",
            "description": "Предложить перенести аккаунты на уже существующую более новую версию общего пароля.",
            "parameters": {"type": "object", "properties": {"account_ids": id_list}, "required": ["account_ids"]}
        }},
        {"type": "function", "function": {
            "name": "propose_new_shared_password",
            "description": "Предложить новую версию общего пароля профиля в категории и перевести на неё аккаунты, на которых пользователь уже сменил пароль. Остальные останутся на старой версии, это нормально. Не для опечаток: для них есть propose_fix_shared_password.",
            "parameters": {"type": "object", "properties": {
                "person": {"type": "string"},
                "category": {"type": "string"},
                "account_ids": {"type": "array", "items": {"type": "integer"}, "description": "id всех сайтов, которые пользователь назвал и где уже сменил пароль, в том числе тех, что до этого были на последней версии. Не вся категория, если он не сказал «везде». Если таких сайтов нет — пустой список."},
                "password": {"type": "string", "description": "Новый пароль ровно как написал пользователь, или пусто."}
            }, "required": ["person", "category", "account_ids"]}
        }},
        {"type": "function", "function": {
            "name": "propose_fix_shared_password",
            "description": "Предложить исправить опечатку в уже записанном общем пароле категории. Вызывай на «ошибся в общем пароле», «в пароле одна цифра не та», «опечатка в общем пароле». Правильный пароль пользователь впишет в карточке.",
            "parameters": {"type": "object", "properties": {
                "category": {"type": "string", "description": "Категория, чей общий пароль исправить."},
                "person": {"type": "string", "description": "Профиль. Не заполняй, если не назван."},
                "version": {"type": "integer", "description": "Номер версии, если пользователь его назвал."},
                "password": {"type": "string", "description": "Правильный пароль, если пользователь его уже написал, или пусто."}
            }, "required": ["category"]}
        }},
        {"type": "function", "function": {
            "name": "propose_edit_account",
            "description": "Предложить изменить в записи телефон, почту, логин, адрес, название или заметку. Не для паролей и ключей. Передавай только то, что меняется.",
            "parameters": {"type": "object", "properties": {
                "account_id": {"type": "integer"},
                "phone": {"type": "string", "description": "Новый телефон."},
                "email": {"type": "string", "description": "Новая привязанная почта."},
                "login": {"type": "string", "description": "Новый логин."},
                "url": {"type": "string", "description": "Новый адрес сайта."},
                "service": {"type": "string", "description": "Новое название."},
                "note": {"type": "string", "description": "Новая заметка целиком. Если просят дописать, передай прежний текст вместе с новым."},
                "clear": {"type": "array", "items": {"type": "string", "enum": ["phone", "email", "login", "url", "note"]}, "description": "Поля, которые просят убрать совсем."}
            }, "required": ["account_id"]}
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
            "description": "Предложить добавить новый аккаунт с логином и паролем. Для ключей и лицензий есть propose_add_keys.",
            "parameters": {"type": "object", "properties": {
                "service": {"type": "string"},
                "login": {"type": "string"},
                "person": {"type": "string"},
                "category": {"type": "string", "description": "Только если пользователь её назвал. Можно назвать новую."},
                "url": {"type": "string"},
                "password": {"type": "string", "description": "Ровно как написал пользователь, или пусто."},
                "phone": {"type": "string", "description": "Телефон, к которому привязан аккаунт, если пользователь его назвал."},
                "email": {"type": "string", "description": "Почта, к которой привязан аккаунт, если пользователь её назвал отдельно от логина."},
                "note": {"type": "string"}
            }, "required": ["service"]}
        }},
        {"type": "function", "function": {
            "name": "propose_add_keys",
            "description": "Предложить сохранить ключ или несколько ключей программы: лицензию, ключ активации. Вызывай на просьбы вроде «сохрани ключ от антивируса», «есть ключи, заведи запись».",
            "parameters": {"type": "object", "properties": {
                "service": {"type": "string", "description": "Программа или сервис, например «Windows 11»."},
                "keys": {"type": "array", "items": {"type": "string"}, "description": "Ключи ровно как написал пользователь, каждый отдельной строкой списка."},
                "description": {"type": "string", "description": "Какая лицензия, например «Premium на 2 компьютера», или пусто."},
                "person": {"type": "string"},
                "category": {"type": "string", "description": "Только если пользователь её назвал. Можно назвать новую."},
                "note": {"type": "string"}
            }, "required": ["service", "keys"]}
        }},
        {"type": "function", "function": {
            "name": "propose_delete_account",
            "description": "Предложить удалить аккаунт.",
            "parameters": {"type": "object", "properties": {"account_id": {"type": "integer"}}, "required": ["account_id"]}
        }}
    ])
}

/// Так начинается пометка приложения о том, что происходит с карточками. Каждая пометка — одна строка.
pub const APP_NOTE: &str = "[Приложение:";
/// Начало пометки о том, что изменение внесено.
pub const APPLIED: &str = "пользователь нажал «Применить»";

/// Ответ вместо карточки, которую модель пообещала, но так и не создала.
const NO_CARD: &str = "Карточка не появилась, и в базе ничего не изменилось. Напиши одним сообщением, что добавить или поменять: название, сами данные и, если нужно, категорию. Или сделай это вручную в хранилище.";

/// Модель пишет, что карточка ждёт подтверждения или что запись уже добавлена, хотя инструмент не вызывала.
/// `known` — слова «запись добавлена» могут быть правдой: пользователь уже нажимал «Применить»
/// или ответ опирается на поиск. `asked` — изменить что-то просили раньше, и карточки ещё не было.
fn claims_change(question: &str, answer: &str, known: bool, asked: bool) -> bool {
    if asks_how(question) {
        return false;
    }
    let asked = asked || asks_change(question);
    let text = answer.to_lowercase().replace('ё', "е");
    let sentences: Vec<&str> = text.split(['.', '!', '?', '\n']).collect();
    // «карточка ниже» без слов о подтверждении — это показ пароля, его проверяет add_missing_card
    let card = sentences.iter().any(|s| s.contains("карточк") && (s.contains("применить") || (s.contains("подтвержд") && waits(s))));
    if card || text.contains("предложение добавить") || (asked && text.contains("нажми") && text.contains("применить")) {
        return true;
    }
    // в ответе с программой «ключ добавлен» — это про код, если не названы категория или хранилище
    let program = split_segments(answer).iter().any(|s| matches!(s, Segment::Code { lang, .. } if !lang.is_empty() && lang != "text"));
    let ours = |s: &str| !program || ["категори", "ключниц", "хранилищ"].iter().any(|w| s.contains(w));
    (asked || !known) && sentences.iter().any(|s| ours(s) && says_done(s, asked))
}

fn waits(sentence: &str) -> bool {
    sentence.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with("ждет") || w.starts_with("жду") || w.starts_with("ожида"))
}

/// Предложение утверждает, что база уже изменилась: «запись добавлена», «теперь аккаунт сохранен в базе».
/// Слова «ключ» и «пароль» сами по себе встречаются и в разговорах не о базе, поэтому учитываются,
/// только если пользователь просил что-то изменить или модель пишет о себе: «я сохранил ключ».
fn says_done(sentence: &str, asked: bool) -> bool {
    let words: Vec<&str> = sentence.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let starts = |list: &[&str]| words.iter().any(|w| list.iter().any(|s| w.starts_with(s)));
    let about = starts(&["запис", "аккаунт", "категор", "ключниц", "хранилищ"]) || ((asked || words.contains(&"я")) && starts(&["ключ", "парол", "карточк"]));
    let done = words.iter().enumerate().any(|(i, w)| {
        let verb = ["добавлен", "сохранен", "изменен", "обновлен", "удален", "перенесен"].iter().any(|s| w.starts_with(s))
            || ["добавил", "сохранил", "изменил", "обновил", "удалил", "перенес"].contains(w);
        let before = if i > 0 { words[i - 1] } else { "" };
        verb && !["не", "ты", "будет", "будут", "быть"].contains(&before)
    });
    about && done && !words.iter().any(|w| ["если", "когда", "чтобы", "после"].contains(w))
}

/// Пользователь просит что-то изменить: «добавь», «заведи», «сохрани», «обновил пароль».
fn asks_change(question: &str) -> bool {
    let q = question.to_lowercase();
    let mut words = q.split(|c: char| !c.is_alphanumeric());
    words.any(|w| {
        [
            "добавь", "добавьте", "добавить", "заведи", "завести", "сохрани", "сохраните", "сохранить", "запиши", "записать", "запомни", "внеси", "внести",
            "создай", "создать", "удали", "измени", "обнови", "обновил", "обновила", "поменяй", "поменял", "поменяла", "сменил", "сменила", "перенеси",
        ]
        .contains(&w)
    })
}

/// Прошлым сообщением пользователь просил что-то изменить, а до карточки дело не дошло:
/// модель уточняла данные, и новое сообщение продолжает ту же просьбу.
fn request_is_open(history: &[Value]) -> bool {
    let Some(last) = history.iter().rposition(|m| m["role"] == "user") else { return false };
    asks_change(history[last]["content"].as_str().unwrap_or("")) && !history[last..].iter().any(|m| m["tool_calls"].to_string().contains("propose_"))
}

/// Вопрос о том, как что-то устроено: в ответе на него слова про карточку и «Применить» уместны.
fn asks_how(question: &str) -> bool {
    let q = question.trim().to_lowercase();
    ["как ", "зачем", "почему", "что так", "что знач", "для чего", "можно ли"].iter().any(|w| q.starts_with(w))
}

/// Ответ приложения, когда карточка уже показана, а пользователь пишет про неё вместо нажатия.
pub const PRESS_BUTTON: &str = "Карточка ждёт ниже, база пока не изменилась. Проверь данные и нажми «Применить» на самой карточке: словом в чате изменение не вносится.";

/// Сообщение о карточке, которая ждёт подтверждения: «применить», «кнопки нет», «ничего не добавилось».
/// На такие отвечает само приложение и ещё раз показывает карточку: модель здесь только путает.
pub fn about_waiting_card(text: &str) -> bool {
    let q = text.to_lowercase();
    if asks_how(&q) || asks_change(&q) || q.split_whitespace().count() > 12 {
        return false;
    }
    let has = |list: &[&str]| list.iter().any(|w| q.contains(w));
    let missing = has(&["не виж", "нет", "где", "не появ", "не работает"]);
    has(&["примени", "применя", "добавил", "сохранил", "подтвержда"]) || (has(&["карточк", "кнопк"]) && missing)
}

/// Всё, что пользователь написал в этом разговоре: по нему сверяются ключи и названия категорий.
/// Пометки приложения сюда не входят.
fn user_words(history: &[Value], user_text: &str) -> String {
    let said = history.iter().filter(|m| m["role"] == "user").filter_map(|m| m["content"].as_str()).chain([user_text]);
    said.flat_map(|t| t.lines()).filter(|l| !l.starts_with(APP_NOTE)).collect::<Vec<_>>().join("\n")
}
/// Инструменты для изменений и поиск, чтобы узнать id.
fn change_tools(all: &Value) -> Value {
    let wanted = |t: &&Value| t["function"]["name"].as_str().is_some_and(|n| n.starts_with("propose_") || n == "search_accounts");
    Value::Array(all.as_array().map(|list| list.iter().filter(wanted).cloned().collect()).unwrap_or_default())
}

/// Один ход разговора: вопрос пользователя, вызовы инструментов, ответ.
/// `notes` — пометки приложения о карточках, накопившиеся с прошлого вопроса; их видит только модель.
/// `on_text` получает текст ответа, пока модель его пишет (пустая строка — модель ушла в инструменты);
/// `false` в ответ останавливает её.
pub fn run_turn(port: u16, history: &[Value], notes: &str, user_text: &str, v: &Vault, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Turn> {
    let said = user_words(history, user_text);
    let applied = notes.contains(APPLIED) || history.iter().any(|m| m["role"] == "user" && m["content"].as_str().unwrap_or("").contains(APPLIED));
    let question = if notes.is_empty() { user_text.to_string() } else { format!("{notes}\n{user_text}") };
    let open = request_is_open(history);
    // карточка обещана, но не создана: один раз просим модель вызвать инструмент
    let mut retry = false;
    let mut refusal = String::new();
    let system = json!({"role": "system", "content": system_prompt(v)});
    let tools = tools();
    let mut new_msgs = vec![json!({"role": "user", "content": question})];
    let mut events = Vec::new();
    let mut last_found: Vec<u64> = Vec::new();
    for _ in 0..MAX_STEPS {
        let mut messages = vec![system.clone()];
        messages.extend(history.iter().cloned());
        messages.extend(new_msgs.iter().cloned());
        let force = retry && new_msgs.len() == 1;
        if force {
            messages.pop();
            messages.push(json!({"role": "user", "content": format!("{question}\n{APP_NOTE} карточки нет. Вызови подходящий инструмент propose_* с данными из разговора.]")}));
        }
        let offered = if force { change_tools(&tools) } else { tools.clone() };
        let body = json!({
            "messages": messages,
            "tools": offered,
            "tool_choice": if force { "required" } else { "auto" },
            "temperature": 0.4,
            "max_tokens": 4096,
            "chat_template_kwargs": {"enable_thinking": false}
        });
        let resp = llm::chat_stream(port, &body, |t| on_text(t))?;
        let msg = &resp["choices"][0]["message"];
        let content = clean(msg["content"].as_str().unwrap_or(""));
        let calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
        if calls.is_empty() {
            let proposed = events.iter().any(|e| matches!(e, Event::Propose(_)));
            if !proposed && claims_change(user_text, &content, applied || !events.is_empty(), open) {
                if !retry {
                    retry = true;
                    // выдуманная карточка не остаётся в истории: иначе модель повторяет её дальше
                    new_msgs.truncate(1);
                    on_text("");
                    continue;
                }
                return Ok(finish(new_msgs, events, NO_CARD, &refusal));
            }
            if !proposed && !refusal.is_empty() {
                events.push(Event::Note(format!("Не получилось: {refusal}")));
            }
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
            let result = handle_tool(v, name, &args, &said, &mut events);
            if name.starts_with("propose_") {
                refusal = result["error"].as_str().unwrap_or("").to_string();
            }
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
        return Ok(finish(new_msgs, events, "Не получилось разобраться за несколько шагов. Попробуй спросить проще.", &refusal));
    };
    new_msgs.push(json!({"role": "assistant", "content": answer}));
    Ok(Turn { messages: new_msgs, events, answer })
}

/// Ход закончился без карточки: показываем причину отказа, если она была, и честный ответ.
fn finish(mut messages: Vec<Value>, mut events: Vec<Event>, answer: &str, refusal: &str) -> Turn {
    if !refusal.is_empty() {
        events.push(Event::Note(format!("Не получилось: {refusal}")));
    }
    messages.push(json!({"role": "assistant", "content": answer}));
    Turn { messages, events, answer: answer.to_string() }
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
    let wants = ["парол", "логин", "карточк", "войти", "вход", "код", "ключ", "лиценз"].iter().any(|w| text.contains(w));
    if wants {
        events.extend(found.iter().map(|id| Event::ShowAccount(*id)));
    }
}

/// Убирает размышления модели, если она всё же их написала.
pub fn clean(text: &str) -> String {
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

/// Категория новой записи. Новую предлагаем, только если её назвал пользователь:
/// модель любит придумывать категории вроде «Прочее».
fn place_for(v: &Vault, name: &str, said: &str) -> Option<Place> {
    let name = name.trim().trim_matches(['«', '»', '"']).trim();
    if let Some(id) = find_category(v, name) {
        return Some(Place::Existing(id));
    }
    let stem: String = name.to_lowercase().chars().take(4).collect();
    if stem.chars().count() < 2 || !said.to_lowercase().contains(&stem) {
        return None;
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    Some(Place::New(first.to_uppercase().chain(chars).collect()))
}

/// Ключ без пробелов и регистра: для сверки с тем, что написал пользователь.
fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
}

fn key_list(args: &Value) -> Vec<String> {
    let text = match &args["keys"] {
        Value::Array(items) => items.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("\n"),
        Value::String(s) => s.clone(),
        _ => String::new(),
    };
    crate::model::parse_keys(&text)
}

fn summary(v: &Vault, a: &Account) -> Value {
    let password = if a.is_key() {
        format!("пароля нет, это запись с ключами: {} шт. Ключи увидит пользователь в карточке", a.keys.len())
    } else if v.is_shared_category(a.category_id) {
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
        "phone": a.phone,
        "email": a.email,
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

/// Аккаунты профиля в категории, которые пользователь назвал в разговоре.
fn mentioned<'a>(v: &'a Vault, person: u64, category: u64, said: &str) -> Vec<&'a Account> {
    let words: Vec<&str> = said.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= 2 && !STOP_WORDS.contains(&w.to_lowercase().as_str())).collect();
    v.accounts
        .iter()
        .filter(|a| a.person_id == person && a.category_id == category && !a.is_key())
        .filter(|a| words.iter().any(|w| search::matches(&a.service, w)))
        .collect()
}

/// Сайты из последнего сообщения, если в нём говорится, что пароль уже сменён, и нет оговорок вроде «на ВК ещё нет».
fn changed_everywhere_named(v: &Vault, person: u64, category: u64, said: &str) -> Vec<u64> {
    let last = said.lines().last().unwrap_or("").to_lowercase();
    let words: Vec<&str> = last.split(|c: char| !c.is_alphanumeric()).collect();
    let changed = words.iter().any(|w| ["смени", "помен", "обнов", "измен", "постав"].iter().any(|s| w.starts_with(s)));
    let doubts = words.iter().any(|w| ["не", "нет", "кроме", "пока", "ещё", "еще", "потом", "осталось", "остался"].contains(w));
    if !changed || doubts {
        return Vec::new();
    }
    mentioned(v, person, category, &last).iter().map(|a| a.id).collect()
}

/// Похожее на пароль слово из последнего сообщения: латиница с цифрами, не логин и не адрес.
fn new_password<'a>(v: &Vault, said: &'a str) -> Option<&'a str> {
    said.lines()
        .last()?
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| "«»\"'“”,.;:!?()".contains(c)))
        .filter(|w| w.chars().count() >= 8 && w.is_ascii() && !w.contains('@') && !w.contains('/'))
        .filter(|w| w.contains(|c: char| c.is_ascii_digit()) && w.contains(|c: char| c.is_ascii_alphabetic()))
        .find(|w| !v.accounts.iter().any(|a| a.login == *w || a.service == *w || a.url == *w))
}

/// Отказ инструмента. `error` может увидеть пользователь, поэтому имён инструментов в нём нет.
fn error(msg: impl Into<String>) -> Value {
    json!({"error": msg.into()})
}

/// Отказ с подсказкой, которую видит только модель.
fn error_hint(msg: impl Into<String>, hint: &str) -> Value {
    json!({"error": msg.into(), "hint": hint})
}

fn count_note(n: usize) -> String {
    format!("{} {n} {}", util::plural(n, "Нашлась", "Нашлось", "Нашлось"), util::plural(n, "запись", "записи", "записей"))
}

/// `said` — всё, что пользователь написал в разговоре.
pub fn handle_tool(v: &Vault, name: &str, args: &Value, said: &str, events: &mut Vec<Event>) -> Value {
    match name {
        "search_accounts" => {
            // «*» вместо пустого запроса: показать всё
            let query = Some(text(args, "query")).filter(|q| q.contains(char::is_alphanumeric)).unwrap_or_default();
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
                        "{} {} {}",
                        a.search_text(),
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
            events.push(Event::Note(format!("Поиск: {what}. {}", count_note(found.len()))));
            // слово бывает и в чужой заметке («через него входит Кинопоиск»): такие записи идут последними и с пометкой
            let named = |a: &Account| search::matches(&a.service, &query);
            let some_named = !query.is_empty() && found.iter().any(|a| named(a));
            if some_named {
                found.sort_by_key(|a| !named(a));
            }
            let accounts: Vec<Value> = found
                .iter()
                .take(MAX_FOUND)
                .map(|a| {
                    let mut item = summary(v, a);
                    if some_named && !named(a) {
                        item["only_mentioned"] = json!("запись называется иначе, это слово есть только в её данных");
                    }
                    item
                })
                .collect();
            json!({"total": found.len(), "accounts": accounts})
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
            events.push(Event::Note(format!("Список: {label}. {}", count_note(found.len()))));
            json!({"total": found.len(), "accounts": found.into_iter().take(MAX_FOUND).collect::<Vec<_>>()})
        }
        "show_account" => match id(args, "account_id").and_then(|i| v.account(i)) {
            Some(a) => {
                events.push(Event::ShowAccount(a.id));
                json!({"shown": true, "account": summary(v, a), "note": "Карточка показана пользователю."})
            }
            None => error_hint("такой записи в базе нет", "сначала найди её через search_accounts"),
        },
        "propose_move_to_latest" => {
            let mut ok = Vec::new();
            let mut problems = Vec::new();
            for i in ids(args, "account_ids") {
                match v.account(i) {
                    None => problems.push(format!("нет аккаунта {i}")),
                    Some(a) if a.is_key() => problems.push(format!("«{}» — запись с ключами, пароля у неё нет", a.service)),
                    Some(a) if !v.is_shared_category(a.category_id) => problems.push(format!("у «{}» свой пароль, а не общий", a.service)),
                    Some(a) if !v.is_old(a) => problems.push(format!(
                        "«{}» уже на последней версии v{}",
                        a.service,
                        v.account_version(a).unwrap_or(0)
                    )),
                    Some(a) => ok.push(a.id),
                }
            }
            if ok.is_empty() {
                return error_hint(
                    if problems.is_empty() { "не указаны аккаунты".to_string() } else { problems.join("; ") },
                    "если пароль новый, используй propose_new_shared_password",
                );
            }
            // «поменял на Озоне, новый такой-то»: перенос на прежнюю версию потерял бы новый пароль
            let fresh = new_password(v, said).is_some_and(|p| {
                ok.iter().filter_map(|i| v.account(*i)).all(|a| v.find_shared_version_by_password(a.person_id, a.category_id, p).is_none())
            });
            if fresh {
                return error_hint(
                    "в сообщении назван новый пароль, его ещё нет в базе",
                    "вызови propose_new_shared_password с этим паролем и id всех названных сайтов",
                );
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
                return error_hint("у этой категории нет общего пароля", "для своего пароля используй propose_set_password");
            }
            let named = mentioned(v, person, cat, said);
            let words: Vec<String> = said.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_string).collect();
            let everywhere = words.iter().any(|w| ["все", "всех", "всем", "везде", "всюду", "остальные", "остальных"].contains(&w.as_str()));
            // «поменял на Хабре»: модель иногда забывает передать названный сайт, и он остался бы на старой версии
            if account_ids.is_empty() {
                if !named.is_empty() {
                    let names = named.iter().map(|a| a.service.clone()).collect::<Vec<_>>().join(", ");
                    return error_hint(
                        format!("не указано, на каких сайтах пароль уже сменён ({names})"),
                        &format!("вызови инструмент ещё раз с account_ids {:?}; если там пароль ещё не меняли — с account_ids [0]", named.iter().map(|a| a.id).collect::<Vec<_>>()),
                    );
                }
            }
            let whole = v.accounts.iter().filter(|a| a.person_id == person && a.category_id == cat && !a.is_key()).count();
            let suitable: Vec<u64> = account_ids
                .into_iter()
                .filter(|i| v.account(*i).map(|a| a.person_id == person && a.category_id == cat && !a.is_key()).unwrap_or(false))
                .collect();
            // а иногда передаёт всю категорию: сайты, о которых речи не было, остаются на прежнем пароле
            let guess = !everywhere && whole > 1 && suitable.len() == whole && named.len() < whole;
            let (mut accounts, skipped): (Vec<u64>, Vec<u64>) = suitable.into_iter().partition(|i| !guess || named.iter().any(|a| a.id == *i));
            // «поменял на Озоне и Госуслугах»: названный сайт не должен выпасть из карточки
            for id in changed_everywhere_named(v, person, cat, said) {
                if !accounts.contains(&id) {
                    accounts.push(id);
                }
            }
            let password = text(args, "password");
            // «сменил на Озоне на новый доверенный»: новый — это уже записанная версия, а не ещё одна
            let behind = !accounts.is_empty() && accounts.iter().filter_map(|i| v.account(*i)).all(|a| v.is_old(a));
            if password.is_empty() && behind && !said.lines().last().unwrap_or("").to_lowercase().contains("придум") {
                return error_hint(
                    "в категории уже есть версия новее, чем у этих аккаунтов, а другого пароля пользователь не называл",
                    &format!("вызови propose_move_to_latest с account_ids {accounts:?}"),
                );
            }
            events.push(Event::Propose(Change::NewSharedVersion { person, category: cat, accounts: accounts.clone(), password }));
            let mut result = json!({"proposed": true, "accounts": accounts, "note": "Карточка показана, ждём подтверждения пользователя."});
            if !skipped.is_empty() {
                result["not_moved"] = json!(skipped);
                result["why"] = json!("пользователь не говорил, что сменил пароль на этих сайтах");
            }
            result
        }
        "propose_fix_shared_password" => {
            let (cat_name, person_name) = (text(args, "category"), text(args, "person"));
            let Some(cat) = find_category(v, &cat_name) else {
                return error_hint("не понял, в какой категории ошибка", "спроси название категории");
            };
            if !v.is_shared_category(cat) {
                return error_hint("у этой категории нет общего пароля", "для своего пароля используй propose_set_password");
            }
            let person = if person_name.is_empty() { first_person(v) } else { find_person(v, &person_name) };
            let Some(person) = person else {
                return error(format!("профиля «{person_name}» в базе нет"));
            };
            let Some(latest) = v.latest_version(person, cat) else {
                return error("в этом профиле общий пароль категории ещё не задан");
            };
            let version = args["version"].as_u64().map(|n| n as u32).unwrap_or(latest);
            if v.shared_version_password(person, cat, version).is_none() {
                return error(format!("версии v{version} у этого пароля нет, последняя — v{latest}"));
            }
            // пароль берём, только если пользователь его действительно написал: модель иногда вставляет «правильный пароль»
            let password = Some(text(args, "password")).filter(|p| said.contains(p.as_str())).unwrap_or_default();
            events.push(Event::Propose(Change::FixSharedVersion { person, category: cat, version, password }));
            json!({"proposed": true, "version": version, "note": "Карточка показана. Правильный пароль пользователь впишет в ней сам, присылать его в чат не нужно."})
        }
        "propose_edit_account" => {
            let Some(a) = id(args, "account_id").and_then(|i| v.account(i)) else {
                return error_hint("такой записи в базе нет", "сначала найди её через search_accounts");
            };
            let clear = args["clear"].to_string();
            let mut fields = Vec::new();
            for (key, field) in Field::ALL {
                let value = text(args, key);
                let erase = value.is_empty() && field != Field::Service && clear.contains(&format!("\"{key}\""));
                if (erase || !value.is_empty()) && field.get(a) != value {
                    fields.push((field, value));
                }
            }
            if fields.is_empty() {
                return error_hint(format!("в записи «{}» уже так, менять нечего", a.service), "передай новые значения полей");
            }
            events.push(Event::Propose(Change::EditAccount { account: a.id, fields }));
            json!({"proposed": true, "note": "Карточка показана, ждём подтверждения пользователя."})
        }
        "propose_set_password" => match id(args, "account_id").and_then(|i| v.account(i)) {
            None => error_hint("такой записи в базе нет", "сначала найди её через search_accounts"),
            Some(a) if a.is_key() => error(format!("«{}» — запись с ключами, пароля у неё нет", a.service)),
            Some(a) if v.is_shared_category(a.category_id) => {
                error_hint("у этого аккаунта общий пароль категории", "используй propose_move_to_latest или propose_new_shared_password")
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
            let own = || v.categories.iter().find(|c| c.kind == CategoryKind::Individual).map(|c| Place::Existing(c.id));
            let Some(category) = place_for(v, &text(args, "category"), said).or_else(own) else {
                return error("не понял, в какую категорию добавить");
            };
            let login = text(args, "login");
            if let Some(dup) = v.accounts.iter().find(|a| {
                a.person_id == person && a.service.to_lowercase() == service.to_lowercase() && a.login.to_lowercase() == login.to_lowercase()
            }) {
                return error(format!("запись «{}» с таким логином уже есть", dup.service));
            }
            events.push(Event::Propose(Change::AddAccount {
                person,
                category,
                service,
                url: text(args, "url"),
                login,
                password: text(args, "password"),
                phone: text(args, "phone"),
                email: text(args, "email"),
                note: text(args, "note"),
            }));
            json!({"proposed": true, "note": "Карточка показана, ждём подтверждения пользователя."})
        }
        "propose_add_keys" => {
            let service = text(args, "service");
            if service.is_empty() {
                return error("нужно название программы или сервиса");
            }
            let keys = key_list(args);
            if keys.is_empty() {
                return error_hint("не указан сам ключ", "попроси пользователя прислать ключ");
            }
            let typed = squeeze(said);
            if let Some(wrong) = keys.iter().find(|k| !typed.contains(&squeeze(k))) {
                return error_hint(
                    format!("ключ «{wrong}» отличается от того, что написано в разговоре"),
                    "перепиши ключ из сообщения пользователя символ в символ и вызови инструмент ещё раз",
                );
            }
            let person_name = text(args, "person");
            let person = if person_name.is_empty() { first_person(v) } else { find_person(v, &person_name) };
            let Some(person) = person else {
                return error(format!("профиля «{person_name}» в базе нет"));
            };
            let usual = || match find_category(v, "ключи") {
                Some(id) => Place::Existing(id),
                None => Place::New("Ключи".into()),
            };
            let category = place_for(v, &text(args, "category"), said).unwrap_or_else(usual);
            let same = |a: &&Account| a.person_id == person && a.is_key() && keys.iter().all(|k| a.keys.iter().any(|x| squeeze(x) == squeeze(k)));
            if let Some(dup) = v.accounts.iter().find(same) {
                return error(format!("эти ключи уже есть в записи «{}»", dup.service));
            }
            events.push(Event::Propose(Change::AddKeys { person, category, service, login: text(args, "description"), keys, note: text(args, "note") }));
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
        let r = handle_tool(&v, "search_accounts", &json!({"query": "почта", "person": "рабочего"}), "", &mut events);
        assert_eq!(r["total"], 1);
        let text = r.to_string();
        assert!(text.contains("Корпоративная почта"));
        assert!(!text.contains("Cedar-Lamp-58"), "пароль не должен попасть к модели");
        assert!(matches!(events[0], Event::Note(_)));
    }

    #[test]
    fn mention_in_a_note_is_marked() {
        let v = demo::vault();
        let r = handle_tool(&v, "search_accounts", &json!({"query": "кинопоиск"}), "", &mut Vec::new());
        assert_eq!(r["accounts"][0]["service"], "Кинопоиск", "{r}");
        assert!(r["accounts"][0]["only_mentioned"].is_null() && r["accounts"][1]["only_mentioned"].is_string(), "{r}");
        // «почта» — слово из любых полей: если по названию не совпало ничего, пометок нет
        let r = handle_tool(&v, "search_accounts", &json!({"query": "ivan@example.ru"}), "", &mut Vec::new());
        assert!(r["accounts"].as_array().unwrap().iter().all(|a| a["only_mentioned"].is_null()), "{r}");
    }

    #[test]
    fn several_services_in_one_query_are_found_each() {
        let v = demo::vault();
        let mut events = Vec::new();
        let r = handle_tool(&v, "search_accounts", &json!({"query": "озон и вк"}), "", &mut events);
        assert_eq!(r["total"], 2, "{r}");
        let r = handle_tool(&v, "search_accounts", &json!({"query": "*"}), "", &mut events);
        assert_eq!(r["total"], v.accounts.len(), "{r}");
        // а запрос, где слова описывают один аккаунт, по-прежнему ищет все слова сразу
        let r = handle_tool(&v, "search_accounts", &json!({"query": "почта рабочий"}), "", &mut events);
        assert_eq!(r["total"], 1, "{r}");
    }

    #[test]
    fn typo_and_fields_have_their_own_tools() {
        let v = demo::vault();
        let mut events = Vec::new();
        let r = handle_tool(&v, "propose_fix_shared_password", &json!({"category": "Доверенные", "password": "правильный пароль"}), "ошибся в цифре", &mut events);
        assert_eq!(r["proposed"], true, "{r}");
        assert!(!r.to_string().contains("Granite-Owl-73"), "пароль не должен попасть к модели");
        // пароль, которого пользователь не писал, в карточку не попадает
        assert!(matches!(events.last(), Some(Event::Propose(Change::FixSharedVersion { version: 4, password, .. })) if password.is_empty()));

        let vk = v.accounts.iter().find(|a| a.service == "VK").unwrap();
        let args = json!({"account_id": vk.id, "phone": "+7 900 000-13-13", "login": vk.login, "email": ""});
        handle_tool(&v, "propose_edit_account", &args, "", &mut events);
        match events.last() {
            Some(Event::Propose(Change::EditAccount { fields, .. })) => assert_eq!(fields, &vec![(Field::Phone, "+7 900 000-13-13".to_string())]),
            other => panic!("{other:?}"),
        }
        let n = events.len();
        let r = handle_tool(&v, "propose_edit_account", &json!({"account_id": vk.id, "phone": vk.phone}), "", &mut events);
        assert!(r["error"].is_string() && events.len() == n, "менять нечего: {r}");
    }

    #[test]
    fn known_new_password_is_not_doubled() {
        let v = demo::vault();
        let mut events = Vec::new();
        let ids: Vec<u64> = ["Ozon", "VK"].iter().map(|n| v.accounts.iter().find(|a| a.service == *n).unwrap().id).collect();
        let args = json!({"category": "Доверенные", "person": "Личный", "account_ids": ids, "password": ""});
        let r = handle_tool(&v, "propose_new_shared_password", &args, "сменил пароль на озоне и вк на новый доверенный", &mut events);
        assert!(r["hint"].as_str().unwrap().contains("propose_move_to_latest") && events.is_empty(), "{r}");
        let r = handle_tool(&v, "propose_new_shared_password", &args, "придумал ещё один пароль, поменял на озоне и вк", &mut events);
        assert_eq!(r["proposed"], true, "{r}");
    }

    #[test]
    fn named_site_is_not_forgotten() {
        let v = demo::vault();
        let mut events = Vec::new();
        let said = "придумал новый общий пароль для недоверенных Paper-Kite-06, поменял на хабре";
        let mut args = json!({"category": "Недоверенные", "person": "Личный", "account_ids": [], "password": "Paper-Kite-06"});
        let r = handle_tool(&v, "propose_new_shared_password", &args, said, &mut events);
        let habr = v.accounts.iter().find(|a| a.service == "Хабр").unwrap().id;
        assert!(r["hint"].as_str().unwrap().contains(&format!("[{habr}]")), "{r}");
        assert!(events.is_empty());
        for ids in [json!([0]), json!([habr])] {
            args["account_ids"] = ids;
            assert_eq!(handle_tool(&v, "propose_new_shared_password", &args, said, &mut events)["proposed"], true);
        }
        // вся категория вместо названного сайта
        let whole: Vec<u64> = v.accounts.iter().filter(|a| a.person_id == v.people[0].id).map(|a| a.id).collect();
        args["account_ids"] = json!(whole);
        assert_eq!(handle_tool(&v, "propose_new_shared_password", &args, said, &mut events)["accounts"], json!([habr]));
        // из двух названных сайтов модель передала один
        let avito = v.accounts.iter().find(|a| a.service == "Авито").unwrap().id;
        args["account_ids"] = json!([habr]);
        let r = handle_tool(&v, "propose_new_shared_password", &args, "поменял на хабре и авито, новый Paper-Kite-06", &mut events);
        assert_eq!(r["accounts"], json!([habr, avito]));
        let r = handle_tool(&v, "propose_new_shared_password", &args, "поменял на хабре, на авито ещё нет", &mut events);
        assert_eq!(r["accounts"], json!([habr]));
        args["account_ids"] = json!(whole);
        let r = handle_tool(&v, "propose_new_shared_password", &args, "сменил пароль недоверенных везде", &mut events);
        assert_eq!(r["accounts"].as_array().unwrap().len(), 3, "{r}");
    }

    #[test]
    fn new_password_is_not_lost_on_move() {
        let v = demo::vault();
        let mut events = Vec::new();
        let ozon = json!({"account_ids": [v.accounts.iter().find(|a| a.service == "Ozon").unwrap().id]});
        let r = handle_tool(&v, "propose_move_to_latest", &ozon, "поменял на озоне, новый Granite-Owl-81", &mut events);
        assert!(r["hint"].as_str().unwrap().contains("propose_new_shared_password") && events.is_empty(), "{r}");
        // пароль из прошлого сообщения, логин и уже записанный пароль переносу не мешают
        for said in ["на стиме теперь Velvet-Moon-62\nперенеси озон", "перенеси озон ivan2024@example.ru", "на озоне уже Granite-Owl-73"] {
            events.clear();
            let r = handle_tool(&v, "propose_move_to_latest", &ozon, said, &mut events);
            assert_eq!((r["proposed"].as_bool(), events.len()), (Some(true), 1), "{said}: {r}");
        }
    }

    #[test]
    fn no_tool_result_contains_any_password() {
        let v = demo::vault();
        let mut events = Vec::new();
        let mut all = String::new();
        for kind in ["old_shared_version", "stale_password", "low_backup_codes"] {
            all += &handle_tool(&v, "list_attention", &json!({"kind": kind}), "", &mut events).to_string();
        }
        all += &handle_tool(&v, "search_accounts", &json!({"query": ""}), "", &mut events).to_string();
        for a in &v.accounts {
            all += &handle_tool(&v, "show_account", &json!({"account_id": a.id}), "", &mut events).to_string();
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
            for key in &a.keys {
                assert!(!all.contains(key), "утёк ключ {}", a.service);
            }
        }
    }

    #[test]
    fn move_to_latest_guides_model_when_already_latest() {
        let v = demo::vault();
        let gos = v.accounts.iter().find(|a| a.service == "Госуслуги").unwrap().id;
        let mut events = Vec::new();
        let r = handle_tool(&v, "propose_move_to_latest", &json!({"account_ids": [gos]}), "", &mut events);
        assert!(r["hint"].as_str().unwrap().contains("propose_new_shared_password"));
        assert!(events.is_empty());

        let ozon = v.accounts.iter().find(|a| a.service == "Ozon").unwrap().id;
        let r = handle_tool(&v, "propose_move_to_latest", &json!({"account_ids": [ozon, "999"]}), "", &mut events);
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
    fn keys_are_proposed_with_new_category() {
        let v = demo::vault();
        let mut events = Vec::new();
        let said = "Есть ключи от антивируса AAAA-1111 и BBBB-2222, категория новая, Лицензии";
        let args = json!({"service": "Антивирус", "keys": ["aaaa-1111", "BBBB-2222"], "description": "Premium", "category": "лицензии"});
        let r = handle_tool(&v, "propose_add_keys", &args, said, &mut events);
        assert_eq!(r["proposed"], true, "{r}");
        match events.last() {
            Some(Event::Propose(Change::AddKeys { category, keys, login, .. })) => {
                assert_eq!(*category, Place::New("Лицензии".into()));
                assert_eq!(keys.len(), 2);
                assert_eq!(login, "Premium");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keys_must_match_what_user_wrote() {
        let v = demo::vault();
        let mut events = Vec::new();
        let r = handle_tool(&v, "propose_add_keys", &json!({"service": "Антивирус", "keys": ["AAAA-1112"]}), "ключ AAAA-1111", &mut events);
        assert!(r["error"].as_str().unwrap().contains("отличается"), "{r}");
        let r = handle_tool(&v, "propose_add_keys", &json!({"service": "Антивирус", "keys": []}), "сохрани ключ", &mut events);
        assert!(r["error"].as_str().unwrap().contains("не указан"), "{r}");
        let r = handle_tool(&v, "propose_add_keys", &json!({"service": "Офис", "keys": ["DEMO1-AAAAA-22222-BBBBB-33333"], "person": "рабочий"}), "DEMO1-AAAAA-22222-BBBBB-33333", &mut events);
        assert!(r["error"].as_str().unwrap().contains("уже есть"), "{r}");
        assert!(events.is_empty());
    }

    #[test]
    fn new_category_only_when_user_named_it() {
        let v = demo::vault();
        assert_eq!(place_for(&v, "Прочее", "добавь аккаунт от форума"), None);
        assert_eq!(place_for(&v, "", "добавь аккаунт"), None);
        assert_eq!(place_for(&v, "«игры»", "заведи категорию Игры"), Some(Place::New("Игры".into())));
        let trusted = v.find_category_by_name("Доверенные").unwrap();
        assert_eq!(place_for(&v, "доверенный", ""), Some(Place::Existing(trusted)));
    }

    #[test]
    fn invented_card_is_noticed() {
        for fake in [
            "Карточка ниже ждёт подтверждения:\n```\nСервис: Антивирус\n```\nНажми «Применить», чтобы сохранить.",
            "Отлично, запись добавлена! Теперь у тебя в базе есть лицензия.",
            "Отлично, нажал «Применить». Теперь аккаунт с ключами сохранён в твоей базе в категории «Доверенные».",
            "Предложение добавить аккаунт: Антивирус, Личный.",
        ] {
            assert!(claims_change("применить кнопки нету", fake, false, false), "{fake}");
        }
        assert!(claims_change("обнови пароль на озоне", "Готово, я обновил пароль на Ozon.", true, false));
        assert!(claims_change("добавь ещё ключ от архиватора", "Готово, ключ добавлен.", true, false), "прошлое «Применить» не относится к новой просьбе");
        assert!(claims_change("ну что", "Запись сохранена в категории «Ключи».\n```python\nprint(1)\n```", false, false), "код рядом не отменяет обещание");
        assert!(!claims_change("напиши скрипт для учёта", "```python\nprint(1)\n```\nЗапись добавлена в таблицу.", false, false));
        assert!(claims_change("заведи аккаунт на форуме", "Проверь данные и нажми «Применить».", false, false));
        assert!(!claims_change("добавилось?", "Да, запись добавлена!", true, false), "пользователь уже нажал «Применить»");
        for (question, answer) in [
            ("какой пароль от почты", "Карточка ниже, код придёт по СМС."),
            ("что с почтой", "Поиск ничего не показал."),
            ("сохрани ключ", "Понял, запись не добавлена. Пришли ключ, и я предложу её сохранить."),
            ("ну что", "Если запись добавлена, она видна в хранилище."),
            ("напиши змейку", "Вот змейка на питоне: рекорд сохранён в файле."),
            ("объясни, где сменить пароль роутера", "Открой настройки роутера, впиши новый пароль и нажми «Применить»."),
            ("как добавить ключ в словарь", "Вот код:\n```python\nd[\"a\"] = 1\n```\nТеперь ключ добавлен в словарь."),
            ("Как работает кнопка «Применить»?", "Карточка ждёт подтверждения, и после «Применить» запись добавлена в базу."),
        ] {
            assert!(!claims_change(question, answer, false, false), "{question}: {answer}");
        }
        assert!(claims_change("QWER-1234", "Хорошо, я сохранил ключ.", false, false));
        assert!(claims_change("QWER-1234", "Готово, ключ сохранён.", false, true), "просьба была в прошлом сообщении");
        let asked = json!({"role": "user", "content": "сохрани ключ от архиватора"});
        assert!(request_is_open(&[asked.clone(), json!({"role": "assistant", "content": "Пришли сам ключ."})]));
        assert!(!request_is_open(&[asked, json!({"role": "assistant", "content": "", "tool_calls": [{"function": {"name": "propose_add_keys"}}]})]));
        let names: Vec<String> = change_tools(&tools()).as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect();
        assert!(names.contains(&"propose_add_keys".to_string()) && !names.contains(&"show_account".to_string()), "{names:?}");
    }

    /// Вместо модели отвечает заготовленными репликами и запоминает запросы.
    fn fake_model(replies: Vec<Value>) -> (u16, std::thread::JoinHandle<Vec<Value>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for delta in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut r = BufReader::new(stream);
                let mut size = 0;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        size = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0u8; size];
                r.read_exact(&mut body).unwrap();
                requests.push(serde_json::from_slice(&body).unwrap());
                let event = json!({"choices": [{"delta": delta}]});
                write!(r.get_mut(), "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {event}\n\ndata: [DONE]\n\n").unwrap();
            }
            requests
        });
        (port, handle)
    }

    fn call(name: &str, args: Value) -> Value {
        json!({"tool_calls": [{"index": 0, "id": "c1", "function": {"name": name, "arguments": args.to_string()}}]})
    }

    const INVENTED: &str = "Карточка ниже ждёт подтверждения:\n```\nСервис: Антивирус\n```\nНажми «Применить».";

    #[test]
    fn promised_card_is_made_on_second_try() {
        let v = demo::vault();
        let (port, model) = fake_model(vec![
            json!({"content": INVENTED}),
            call("propose_add_keys", json!({"service": "Антивирус", "keys": ["AAAA-1111"]})),
            json!({"content": "Карточка ниже ждёт подтверждения."}),
        ]);
        let turn = run_turn(port, &[], "", "сохрани ключ от антивируса AAAA-1111", &v, &mut |_| true).unwrap();
        let requests = model.join().unwrap();
        assert!(matches!(turn.events.as_slice(), [Event::Propose(Change::AddKeys { .. })]), "{:?}", turn.events);
        assert_eq!(turn.answer, "Карточка ниже ждёт подтверждения.");
        assert_eq!(requests[0]["tool_choice"], "auto");
        assert_eq!(requests[1]["tool_choice"], "required");
        assert_eq!(requests[2]["tool_choice"], "auto");
        let kept = Value::Array(turn.messages).to_string();
        assert!(!kept.contains("Сервис: Антивирус") && !kept.contains("карточки нет"), "{kept}");
    }

    #[test]
    fn broken_promise_ends_with_honest_answer() {
        let v = demo::vault();
        let (port, model) = fake_model(vec![
            json!({"content": INVENTED}),
            call("propose_add_keys", json!({"service": "Антивирус", "keys": ["AAAA-9999"]})),
            json!({"content": "Готово, ключ добавлен."}),
        ]);
        let turn = run_turn(port, &[], "", "сохрани ключ от антивируса AAAA-1111", &v, &mut |_| true).unwrap();
        model.join().unwrap();
        assert_eq!(turn.answer, NO_CARD);
        assert!(matches!(turn.events.as_slice(), [Event::Note(t)] if t.contains("отличается")), "{:?}", turn.events);
    }

    #[test]
    fn talk_about_waiting_card_is_recognised() {
        for text in ["Применить", "применяй", "Применить кнопки нету", "Не вижу применить , ты мне кодом выдаешь просто", "НИЧЕГО НЕ ДОБАВИЛОСЬ", "сохранилось?", "карточки нет", "где кнопка?", "да, подтверждаю"] {
            assert!(about_waiting_card(text), "{text}");
        }
        for text in ["Как работает кнопка «Применить»?", "покажи карточку озона", "какой пароль от почты?", "добавь ещё ключ от архиватора", "обновил пароль на озоне", "напиши змейку на питоне", "какая кнопка делает снимок экрана", "спасибо"] {
            assert!(!about_waiting_card(text), "{text}");
        }
    }

    #[test]
    fn app_notes_are_not_user_words() {
        let note = format!("{APP_NOTE} {APPLIED}. Ключ «Антивирус» добавлен.]");
        let history = [json!({"role": "user", "content": format!("{note}\nпривет")}), json!({"role": "assistant", "content": "ответ"})];
        assert_eq!(user_words(&history, "ну что"), "привет\nну что");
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
