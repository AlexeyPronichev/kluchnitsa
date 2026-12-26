//! Мелочи: время, даты по-русски, генератор паролей, окно с ошибкой.

use chrono::{DateTime, Datelike, Local};

pub fn now() -> String {
    Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

const MONTHS: [&str; 12] = [
    "января", "февраля", "марта", "апреля", "мая", "июня",
    "июля", "августа", "сентября", "октября", "ноября", "декабря",
];

/// «12 марта 2026» из строки RFC 3339. Пустая или чужая строка возвращается как есть.
pub fn human_date(s: &str) -> String {
    match DateTime::parse_from_rfc3339(s) {
        Ok(d) => {
            let d = d.with_timezone(&Local);
            format!("{} {} {}", d.day(), MONTHS[d.month0() as usize], d.year())
        }
        Err(_) => s.to_string(),
    }
}

pub fn parse_time(s: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Local))
}

/// «12 марта» в этом году, «12 марта 2025» в другие.
pub fn short_date(s: &str) -> String {
    match parse_time(s) {
        Some(d) if d.year() == Local::now().year() => format!("{} {}", d.day(), MONTHS[d.month0() as usize]),
        Some(_) => human_date(s),
        None => s.to_string(),
    }
}

/// Сколько полных лет прошло с даты.
pub fn years_since(s: &str) -> Option<i64> {
    parse_time(s).map(|d| (Local::now() - d).num_days() / 365)
}

/// Русское окончание по числу: 1 год, 2 года, 5 лет.
pub fn plural<'a>(n: usize, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let (n10, n100) = (n % 10, n % 100);
    if n10 == 1 && n100 != 11 {
        one
    } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
        few
    } else {
        many
    }
}

/// «5 аккаунтов», а если среди них есть записи с ключами — «7 записей». Коротко: строка стоит на плитке профиля.
pub fn count_records(accounts: usize, keys: usize) -> String {
    let n = accounts + keys;
    if keys == 0 {
        format!("{n} {}", plural(n, "аккаунт", "аккаунта", "аккаунтов"))
    } else {
        format!("{n} {}", plural(n, "запись", "записи", "записей"))
    }
}

/// «Ozon и VK», «Ozon, VK и Авито», «Ozon, VK, Авито и ещё 2».
pub fn join_names(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => format!("{} и {}", names[0], names[1]),
        3 => format!("{}, {} и {}", names[0], names[1], names[2]),
        n => format!("{}, {}, {} и ещё {}", names[0], names[1], names[2], n - 3),
    }
}

/// Пароль вида «kT9q-vQ2x-Hm7p-R4wz»: его удобно перепечатывать руками с другого компьютера.
pub fn generate_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut out = String::new();
    let mut buf = [0u8; 64];
    let _ = getrandom::fill(&mut buf);
    let mut i = 0;
    while out.chars().filter(|c| *c != '-').count() < 16 {
        if i >= buf.len() {
            let _ = getrandom::fill(&mut buf);
            i = 0;
        }
        let b = buf[i] as usize;
        i += 1;
        // отбрасываем значения, которые дали бы неравномерное распределение
        let limit = 256 - (256 % ALPHABET.len());
        if b >= limit {
            continue;
        }
        let len = out.chars().filter(|c| *c != '-').count();
        if len > 0 && len % 4 == 0 && !out.ends_with('-') {
            out.push('-');
        }
        out.push(ALPHABET[b % ALPHABET.len()] as char);
    }
    out
}

/// Вставка из буфера, в котором есть переводы строк Windows. Excel добавляет их в конец ячейки, и к паролю
/// прилипали бы невидимые символы, а в заметке строки соединялись бы только со второго нажатия Backspace.
/// rom..to — выделение, которое заменяется. Возвращает новый текст поля и место курсора;
/// None — в буфере ничего лишнего, поле вставит само.
pub fn pasted(text: &str, from: usize, to: usize, clip: &str, one_line: bool) -> Option<(String, usize)> {
    let extra: &[char] = if one_line { &['\r', '\n', '\t'] } else { &['\r'] };
    if !clip.contains(extra) {
        return None;
    }
    let clean = if one_line {
        clip.split(extra).map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ")
    } else {
        clip.replace("\r\n", "\n").replace('\r', "\n")
    };
    let (before, after) = (text.get(..from)?, text.get(to..)?);
    Some((format!("{before}{clean}{after}"), from + clean.len()))
}
/// Многострочный текст: переводы строк «\n», без пустоты по краям.
pub fn plain_lines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").trim().to_string()
}

pub fn initial(s: &str) -> String {
    s.trim().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

pub fn error_box(message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Ключница")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_shape() {
        let p = generate_password();
        let groups: Vec<&str> = p.split('-').collect();
        assert_eq!(groups.len(), 4, "{p}");
        assert!(groups.iter().all(|g| g.len() == 4), "{p}");
        assert_ne!(generate_password(), p);
    }

    #[test]
    fn plurals_and_names() {
        let years = |n| format!("{n} {}", plural(n, "год", "года", "лет"));
        assert_eq!(years(1), "1 год");
        assert_eq!(years(3), "3 года");
        assert_eq!(years(5), "5 лет");
        assert_eq!(years(11), "11 лет");
        assert_eq!(years(21), "21 год");
        assert_eq!(count_records(5, 0), "5 аккаунтов");
        assert_eq!(count_records(2, 1), "3 записи");
        assert_eq!(count_records(0, 1), "1 запись");
        let names = |v: &[&str]| join_names(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["Ozon", "VK"]), "Ozon и VK");
        assert_eq!(names(&["a", "b", "c", "d", "e"]), "a, b, c и ещё 2");
    }

    #[test]
    fn pasted_text_is_cleaned() {
        let line = |text: &str, from, to, clip: &str| pasted(text, from, to, clip, true).unwrap();
        for clip in ["Copper-Fox-18\r\n", "Copper-Fox-18\n", "\nCopper-Fox-18", "Copper-Fox-18\t"] {
            assert_eq!(line("", 0, 0, clip), ("Copper-Fox-18".to_string(), 13), "{clip:?}");
        }
        assert_eq!(line("abcdef", 3, 3, "XY\r\n"), ("abcXYdef".to_string(), 5));
        assert_eq!(line("старый", 0, "старый".len(), "новый\r\n"), ("новый".to_string(), "новый".len()));
        assert_eq!(pasted("", 0, 0, " с пробелом ", true), None, "обычный текст поле вставляет само");
        assert_eq!(pasted("a", 1, 1, "раз\r\nдва", false).unwrap().0, "aраз\nдва");
        assert_eq!(pasted("a", 1, 1, "раз\nдва", false), None);
        assert_eq!(plain_lines("  раз\r\nдва\r\n\r\nтри\n"), "раз\nдва\n\nтри");
    }

    #[test]
    fn russian_date() {
        assert_eq!(human_date("2026-03-12T10:00:00+03:00").ends_with("2026"), true);
        assert!(human_date("2026-03-12T10:00:00+03:00").contains("марта"));
        assert_eq!(human_date("когда-то"), "когда-то");
    }
}
