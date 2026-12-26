//! Коды из приложения-аутентификатора (TOTP, RFC 6238): 6 цифр, шаг 30 секунд, SHA-1.
//! Ключ принимается текстом (base32, как его показывает сайт) или ссылкой otpauth://.

use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const STEP: u64 = 30;

/// Настройки из ссылки otpauth://, с которыми коды выходили бы неверными: их больше шести цифр,
/// другой шаг или не SHA-1. `None` — обычный ключ.
pub fn unusual(input: &str) -> Option<String> {
    let (_, query) = input.trim().split_once('?')?;
    let mut parts = Vec::new();
    for (key, value) in query.split('&').filter_map(|kv| kv.split_once('=')) {
        match key.to_lowercase().as_str() {
            "digits" if value != "6" => parts.push(format!("цифр: {value}")),
            "period" if value != "30" => parts.push(format!("шаг: {value} с")),
            "algorithm" if !value.replace('-', "").eq_ignore_ascii_case("sha1") => parts.push(value.to_uppercase()),
            _ => {}
        }
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Достаёт ключ из ввода пользователя и проверяет, что он читается.
/// Возвращает ключ в виде base32 без пробелов, заглавными буквами.
pub fn normalize_secret(input: &str) -> Option<String> {
    let raw = input.trim();
    let secret = if raw.to_lowercase().starts_with("otpauth://") {
        if unusual(raw).is_some() {
            return None;
        }
        let query = raw.split_once('?')?.1;
        let value = query
            .split('&')
            .find_map(|kv| kv.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("secret")).map(|(_, v)| v))?;
        percent_decode(value)
    } else {
        raw.to_string()
    };
    let cleaned: String = secret
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_uppercase();
    if cleaned.is_empty() {
        return None;
    }
    let key = base32_decode(&cleaned)?;
    if key.len() < 10 {
        return None;
    }
    Some(cleaned)
}

pub fn code_at(secret: &str, unix_time: u64) -> Option<String> {
    let key = base32_decode(secret)?;
    let counter = unix_time / STEP;
    let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).ok()?;
    mac.update(&counter.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = (hash[hash.len() - 1] & 0x0f) as usize;
    let bin = ((hash[offset] as u32 & 0x7f) << 24)
        | ((hash[offset + 1] as u32) << 16)
        | ((hash[offset + 2] as u32) << 8)
        | (hash[offset + 3] as u32);
    Some(format!("{:06}", bin % 1_000_000))
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Секунд до смены кода.
pub fn seconds_left(unix_time: u64) -> u64 {
    STEP - unix_time % STEP
}

fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut bits: u64 = 0;
    let mut nbits = 0u32;
    let mut out = Vec::new();
    for c in s.chars() {
        let v = match c {
            'A'..='Z' => c as u64 - 'A' as u64,
            '2'..='7' => c as u64 - '2' as u64 + 26,
            'a'..='z' => c as u64 - 'a' as u64,
            _ => return None,
        };
        bits = (bits << 5) | v;
        nbits += 5;
        if nbits >= 8 {
            nbits -= 8;
            out.push(((bits >> nbits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Тестовый ключ из RFC 6238: ASCII "12345678901234567890".
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn rfc6238_vectors() {
        // В RFC коды восьмизначные, шестизначный код — это последние 6 цифр.
        assert_eq!(code_at(RFC_SECRET, 59).unwrap(), "287082");
        assert_eq!(code_at(RFC_SECRET, 1111111109).unwrap(), "081804");
        assert_eq!(code_at(RFC_SECRET, 1234567890).unwrap(), "005924");
        assert_eq!(code_at(RFC_SECRET, 2000000000).unwrap(), "279037");
    }

    #[test]
    fn secret_from_text_and_link() {
        assert_eq!(normalize_secret("jbsw y3dp ehpk 3pxp").as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert_eq!(
            normalize_secret("otpauth://totp/VK:ivan?secret=JBSWY3DPEHPK3PXP&issuer=VK").as_deref(),
            Some("JBSWY3DPEHPK3PXP")
        );
        let odd = "otpauth://totp/X?secret=JBSWY3DPEHPK3PXP&digits=8&period=60";
        assert!(normalize_secret(odd).is_none());
        assert_eq!(unusual(odd).as_deref(), Some("цифр: 8, шаг: 60 с"));
        assert!(normalize_secret("otpauth://totp/X?secret=JBSWY3DPEHPK3PXP&algorithm=SHA1&digits=6&period=30").is_some());
        assert!(normalize_secret("не ключ").is_none());
        assert!(normalize_secret("").is_none());
    }

    #[test]
    fn countdown() {
        assert_eq!(seconds_left(0), 30);
        assert_eq!(seconds_left(29), 1);
        assert_eq!(seconds_left(30), 30);
    }
}
