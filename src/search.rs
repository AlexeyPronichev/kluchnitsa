//! Поиск по-человечески: «почта рабочего», «вк», «стим» находят то, что нужно.
//! Каждое слово запроса должно найтись в тексте записи. Слово можно писать
//! в другом падеже (отбрасывается окончание) и по-русски вместо латиницы.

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

fn alias(word: &str) -> Option<&'static str> {
    ALIASES.iter().find(|(from, _)| *from == word).map(|(_, to)| *to)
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

/// Все слова запроса нашлись в тексте записи.
pub fn matches(hay: &str, query: &str) -> bool {
    let hay = hay.to_lowercase().replace('ё', "е");
    let query = query.to_lowercase().replace('ё', "е");
    query.split_whitespace().all(|w| word_matches(&hay, w))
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
        assert!(!matches("Steam", "озон"));
    }

    #[test]
    fn empty_query_matches_everything() {
        assert!(matches("что угодно", ""));
        assert!(matches("что угодно", "   "));
    }
}
