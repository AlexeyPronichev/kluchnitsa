//! Поиск по-человечески: «почта рабочего», «вк», «стим» находят то, что нужно.
//! Каждое слово запроса должно найтись в тексте записи. Слово можно писать
//! в другом падеже (отбрасывается окончание) и по-русски вместо латиницы.
//! Телефон находится в любой записи: «+7 900…», «8 (900)…» и «900…» — один и тот же номер.

/// Как сервисы часто называют по-русски, а записывают латиницей, и наоборот.
const ALIASES: &[(&str, &str)] = &[
    ("озон", "ozon"),
    ("вк", "vk"),
    ("вконтакте", "vk"),
    ("контакт", "vk"),
    ("стим", "steam"),
    ("сбер", "сбербанк"),
    ("гугл", "google"),
    ("гугол", "google"),
    ("ютуб", "youtube"),
    ("телеграм", "telegram"),
    ("телега", "telegram"),
    ("вотсап", "whatsapp"),
    ("ватсап", "whatsapp"),
    ("эпл", "apple"),
    ("эппл", "apple"),
    ("майкрософт", "microsoft"),
    ("дискорд", "discord"),
    ("спотифай", "spotify"),
    ("вайлдберриз", "wildberries"),
    ("вб", "wildberries"),
    ("одноклассники", "ok.ru"),
    ("ок", "ok.ru"),
    ("тинькофф", "т-банк"),
];

/// «озон», а также «на озоне», «в стиме»: у названий от четырёх букв бывает окончание.
fn alias(word: &str) -> Option<&'static str> {
    let ending = |from: &str| word.strip_prefix(from).is_some_and(|rest| rest.chars().count() <= 2);
    ALIASES
        .iter()
        .find(|(from, _)| *from == word)
        .or_else(|| ALIASES.iter().find(|(from, _)| from.chars().count() >= 4 && ending(from)))
        .map(|(_, to)| *to)
}

/// Одно слово запроса находится в тексте (уже в нижнем регистре)?
fn word_matches(hay: &str, word: &str) -> bool {
    if hay.contains(word) {
        return true;
    }
    if let Some(a) = alias(word) {
        if hay.contains(a) {
            return true;
        }
    }
    // «мамы» → «мам», «госуслугах» → «госуслуга»: срезаем окончание у длинных слов
    // у чисел окончаний нет: «111-22-99» — это не «111-22-33»
    if word.contains(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let chars: Vec<char> = word.chars().collect();
    if chars.len() >= 4 {
        let cut = if chars.len() >= 7 { 2 } else { 1 };
        let stem: String = chars[..chars.len() - cut].iter().collect();
        if hay.contains(&stem) {
            return true;
        }
    }
    // «рабочего» → «рабоч», «семейного» → «семейн»: окончания прилагательных
    for ending in ["ого", "его", "ому", "ему", "ыми", "ими"] {
        if let Some(stem) = word.strip_suffix(ending) {
            if stem.chars().count() >= 4 && hay.contains(stem) {
                return true;
            }
        }
    }
    false
}

/// Символы, из которых состоит записанный телефон.
fn phone_char(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '+' | '(' | ')' | '-' | '.') || c.is_whitespace()
}

/// Цифры телефона без кода страны: «+7 900 000-12-12» и «8 (900) 000-12-12» → «9000001212».
/// `None`, если это не телефон.
pub fn phone_digits(text: &str) -> Option<String> {
    if !text.chars().all(phone_char) {
        return None;
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    match digits.len() {
        0..=4 => None,
        11 if digits.starts_with(['7', '8']) => Some(digits[1..].to_string()),
        _ => Some(digits),
    }
}

/// Кусок запроса из цифр находится как телефон? В записи номер лежит цифрами подряд, см. `phone_digits`.
fn phone_matches(hay: &str, part: &str) -> bool {
    let Some(digits) = phone_digits(part) else { return false };
    // номер могли набрать не до конца, тогда код страны ещё не отрезан
    let short = ["+7", "8", "7"].iter().any(|x| part.trim_start().starts_with(x)) && digits.len() > 5 && hay.contains(&digits[1..]);
    hay.contains(&digits) || short
}

/// Все слова запроса нашлись в тексте записи.
pub fn matches(hay: &str, query: &str) -> bool {
    let hay = hay.to_lowercase().replace('ё', "е");
    let query = query.to_lowercase().replace('ё', "е");
    // слова из одних цифр и знаков телефона держим вместе: «+7 900 111-22-33» — это один номер
    let mut words: Vec<String> = Vec::new();
    let mut number = false;
    for w in query.split_whitespace() {
        let digits = w.chars().all(phone_char);
        match words.last_mut() {
            Some(last) if digits && number => {
                last.push(' ');
                last.push_str(w);
            }
            _ => words.push(w.to_string()),
        }
        number = digits;
    }
    words.iter().all(|w| phone_matches(&hay, w) || w.split_whitespace().all(|w| word_matches(&hay, w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_case_forms() {
        assert!(matches("Госуслуги gosuslugi.ru Мама", "госуслуги мамы"));
        assert!(matches("Госуслуги gosuslugi.ru Мама", "госуслугах"));
        assert!(matches("Авто.ру auto.ru Папа", "папе"));
        assert!(!matches("Госуслуги Мама", "госуслуги папа"));
        assert!(matches("Корпоративная почта Рабочий", "почта рабочего"));
        assert!(matches("Домашний роутер Семейный", "роутер семейного"));
        assert!(!matches("Рабочий", "семейного"));
    }

    #[test]
    fn russian_names_for_latin_services() {
        assert!(matches("Ozon ozon.ru", "озон"));
        assert!(matches("VK vk.com", "вк"));
        assert!(matches("Steam", "стим"));
        assert!(matches("Ozon ozon.ru", "озоне") && matches("Steam", "стима") && !matches("Ozon", "озонатор"));
        assert!(!matches("Steam", "озон"));
    }

    #[test]
    fn phone_in_any_form() {
        let hay = |phone: &str| format!("ВК {phone} {}", phone_digits(phone).unwrap());
        for phone in ["+7 900 111-22-33", "8 (900) 111-22-33", "89001112233"] {
            for query in ["+79001112233", "89001112233", "8 (900) 111-22-33", "+7 900 111-22-33", "8 900 111-22-33", "900 111-22-33", "111-22-33", "+7 900 111", "вк 9001112233"] {
                assert!(matches(&hay(phone), query), "«{phone}» не нашёлся по «{query}»");
            }
            for query in ["9001112299", "111-22-99", "+7 900 111-22-99"] {
                assert!(!matches(&hay(phone), query), "«{phone}» нашёлся по чужому «{query}»");
            }
        }
        assert_eq!(phone_digits("ivan@example.ru"), None);
        assert!(matches("Офис 2021", "офис 2021"));
    }

    #[test]
    fn empty_query_matches_everything() {
        assert!(matches("что угодно", ""));
        assert!(matches("что угодно", "   "));
    }
}
