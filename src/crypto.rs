//! Шифрование базы.
//!
//! Содержимое базы шифруется случайным ключом данных (32 байта) алгоритмом XChaCha20-Poly1305.
//! Сам ключ данных лежит в файле только в «слоте»: зашифрованный ключом, который получается
//! из мастер-пароля через Argon2id. Смена пароля меняет только слот: данные и резервные копии
//! перешифровывать не нужно, им достаточно нового слота. Кода восстановления нет сознательно:
//! забытый мастер-пароль не восстановить.

use anyhow::{anyhow, bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key as AeadKey, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const FORMAT: &str = "kluchnitsa-encrypted";
pub const VERSION: u32 = 1;
pub const MIN_PASSWORD: usize = 8;

pub const KIND_PASSWORD: &str = "password";

/// Argon2id для мастер-пароля: 128 МиБ памяти, 3 прохода
/// (около полсекунды на обычном компьютере, перебор на видеокартах дорогой).
#[cfg(not(test))]
const KDF: (u32, u32, u32) = (128 * 1024, 3, 1);
#[cfg(test)]
const KDF: (u32, u32, u32) = (1024, 1, 1);

/// PIN проверяется только открытой программой (на диске он лежит внутри зашифрованных данных),
/// поэтому параметры скромнее: проверка не должна заметно задерживать окно.
#[cfg(not(test))]
const PIN_KDF: (u32, u32, u32) = (16 * 1024, 2, 1);
#[cfg(test)]
const PIN_KDF: (u32, u32, u32) = (256, 1, 1);

const DATA_AAD: &[u8] = b"kluchnitsa/data/v1";

pub type Key = Zeroizing<[u8; 32]>;

/// Ключ данных, зашифрованный ключом из мастер-пароля.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slot {
    pub kind: String,
    pub kdf: String,
    pub m: u32,
    pub t: u32,
    pub p: u32,
    pub salt: String,
    pub nonce: String,
    pub key: String,
}

/// Файл базы: слоты и зашифрованное содержимое.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub format: String,
    pub version: u32,
    pub slots: Vec<Slot>,
    pub nonce: String,
    pub data: String,
}

/// Проверочное значение PIN (Argon2id с солью). Хранится внутри зашифрованных данных.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinHash {
    pub salt: String,
    pub hash: String,
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| anyhow!("генератор случайных чисел недоступен: {e}"))?;
    Ok(b)
}

pub fn new_key() -> Result<Key> {
    Ok(Zeroizing::new(random::<32>()?))
}

fn derive(secret: &[u8], salt: &[u8], (m, t, p): (u32, u32, u32)) -> Result<Key> {
    // Параметры читаются из файла: не даём испорченному файлу запросить гигабайты памяти.
    if m > 2 * 1024 * 1024 || t == 0 || t > 64 || p == 0 || p > 16 {
        bail!("файл базы повреждён: неподдерживаемые параметры ключа");
    }
    let params = Params::new(m, t, p, Some(32)).map_err(|e| anyhow!("параметры Argon2: {e}"))?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(secret, salt, &mut out[..])
        .map_err(|e| anyhow!("Argon2: {e}"))?;
    Ok(out)
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(AeadKey::from_slice(&key[..]))
}

fn decode(s: &str, what: &str) -> Result<Vec<u8>> {
    B64.decode(s).with_context(|| format!("файл базы повреждён: {what}"))
}

fn nonce_of(s: &str) -> Result<XNonce> {
    let n = decode(s, "nonce")?;
    if n.len() != 24 {
        bail!("файл базы повреждён: nonce");
    }
    Ok(*XNonce::from_slice(&n))
}

fn slot_aad(kind: &str) -> String {
    format!("kluchnitsa/slot/v1/{kind}")
}

impl Slot {
    /// Зашифровать ключ данных ключом из мастер-пароля.
    pub fn seal(kind: &str, secret: &str, dek: &Key) -> Result<Slot> {
        let salt = random::<16>()?;
        let nonce = random::<24>()?;
        let (m, t, p) = KDF;
        let kek = derive(secret.as_bytes(), &salt, KDF)?;
        let aad = slot_aad(kind);
        let wrapped = cipher(&kek)
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: &dek[..], aad: aad.as_bytes() })
            .map_err(|_| anyhow!("не удалось зашифровать ключ"))?;
        Ok(Slot {
            kind: kind.into(),
            kdf: "argon2id".into(),
            m,
            t,
            p,
            salt: B64.encode(salt),
            nonce: B64.encode(nonce),
            key: B64.encode(wrapped),
        })
    }

    /// Ключ данных, если секрет подходит; `None`, если не подходит.
    pub fn open(&self, secret: &str) -> Result<Option<Key>> {
        if self.kdf != "argon2id" {
            bail!("неизвестный способ получения ключа: {}", self.kdf);
        }
        let salt = decode(&self.salt, "соль")?;
        let nonce = nonce_of(&self.nonce)?;
        let wrapped = decode(&self.key, "ключ")?;
        let kek = derive(secret.as_bytes(), &salt, (self.m, self.t, self.p))?;
        let aad = slot_aad(&self.kind);
        match cipher(&kek).decrypt(&nonce, Payload { msg: &wrapped, aad: aad.as_bytes() }) {
            Ok(plain) => {
                let plain = Zeroizing::new(plain);
                if plain.len() != 32 {
                    bail!("файл базы повреждён: длина ключа");
                }
                let mut key = Zeroizing::new([0u8; 32]);
                key.copy_from_slice(&plain);
                Ok(Some(key))
            }
            Err(_) => Ok(None),
        }
    }
}

impl Envelope {
    pub fn seal(dek: &Key, slots: Vec<Slot>, plain: &[u8]) -> Result<Envelope> {
        let nonce = random::<24>()?;
        let data = cipher(dek)
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: DATA_AAD })
            .map_err(|_| anyhow!("не удалось зашифровать базу"))?;
        Ok(Envelope { format: FORMAT.into(), version: VERSION, slots, nonce: B64.encode(nonce), data: B64.encode(data) })
    }

    pub fn parse(text: &str) -> Result<Envelope> {
        let env: Envelope = serde_json::from_str(text).context("файл повреждён или в неизвестном формате")?;
        if env.format != FORMAT {
            bail!("это не файл базы Ключницы");
        }
        if env.version > VERSION {
            bail!("база сохранена более новой версией Ключницы");
        }
        Ok(env)
    }

    pub fn slot(&self, kind: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.kind == kind)
    }

    pub fn open_data(&self, dek: &Key) -> Result<Zeroizing<Vec<u8>>> {
        let nonce = nonce_of(&self.nonce)?;
        let data = decode(&self.data, "данные")?;
        cipher(dek)
            .decrypt(&nonce, Payload { msg: &data, aad: DATA_AAD })
            .map(Zeroizing::new)
            .map_err(|_| anyhow!("файл базы повреждён: данные не расшифровываются"))
    }

    /// Открыть слотом нужного вида. `None` — пароль не подходит.
    pub fn unlock(&self, kind: &str, secret: &str) -> Result<Option<(Key, Zeroizing<Vec<u8>>)>> {
        let slot = self.slot(kind).context("в файле базы нет нужного ключа")?;
        match slot.open(secret)? {
            Some(dek) => {
                let plain = self.open_data(&dek)?;
                Ok(Some((dek, plain)))
            }
            None => Ok(None),
        }
    }
}

/// Новый ключ данных и слот для мастер-пароля.
pub fn create(password: &str) -> Result<(Key, Vec<Slot>)> {
    let dek = new_key()?;
    let slots = vec![Slot::seal(KIND_PASSWORD, password, &dek)?];
    Ok((dek, slots))
}

/// Что не так с новым паролем, или `None`, если всё в порядке.
pub fn new_password_problem(password: &str, repeat: &str) -> Option<&'static str> {
    if password.chars().count() < MIN_PASSWORD {
        Some("Мастер-пароль должен быть не короче 8 символов")
    } else if password.trim().is_empty() {
        Some("Мастер-пароль не может состоять из одних пробелов")
    } else if password != repeat {
        Some("Пароли не совпадают")
    } else {
        None
    }
}

// ---------- PIN ----------

pub fn valid_pin(pin: &str) -> bool {
    (4..=6).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

pub fn hash_pin(pin: &str) -> Result<PinHash> {
    let salt = random::<16>()?;
    let hash = derive(pin.as_bytes(), &salt, PIN_KDF)?;
    Ok(PinHash { salt: B64.encode(salt), hash: B64.encode(&hash[..]) })
}

pub fn check_pin(stored: &PinHash, pin: &str) -> bool {
    let (Ok(salt), Ok(expected)) = (B64.decode(&stored.salt), B64.decode(&stored.hash)) else { return false };
    let Ok(hash) = derive(pin.as_bytes(), &salt, PIN_KDF) else { return false };
    // сравнение без раннего выхода
    expected.len() == hash.len() && expected.iter().zip(hash.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_opens_the_data() {
        let (dek, slots) = create("correct horse battery").unwrap();
        assert_eq!(slots.len(), 1);
        let env = Envelope::seal(&dek, slots, b"{\"secret\":1}").unwrap();
        let text = serde_json::to_string(&env).unwrap();
        assert!(!text.contains("secret"));
        let env = Envelope::parse(&text).unwrap();

        let (key, plain) = env.unlock(KIND_PASSWORD, "correct horse battery").unwrap().unwrap();
        assert_eq!(&plain[..], b"{\"secret\":1}");
        assert_eq!(*key, *dek);
        assert!(env.unlock(KIND_PASSWORD, "wrong password").unwrap().is_none());
    }

    #[test]
    fn tampered_data_is_rejected() {
        let (dek, slots) = create("password123").unwrap();
        let mut env = Envelope::seal(&dek, slots, b"hello world").unwrap();
        let mut raw = B64.decode(&env.data).unwrap();
        raw[0] ^= 1;
        env.data = B64.encode(raw);
        assert!(env.unlock(KIND_PASSWORD, "password123").is_err());
    }

    #[test]
    fn new_password_slot_keeps_the_data_key() {
        let (dek, mut slots) = create("old password").unwrap();
        slots[0] = Slot::seal(KIND_PASSWORD, "new password", &dek).unwrap();
        let env = Envelope::seal(&dek, slots, b"data").unwrap();
        assert!(env.unlock(KIND_PASSWORD, "old password").unwrap().is_none());
        assert!(env.unlock(KIND_PASSWORD, "new password").unwrap().is_some());
    }

    #[test]
    fn pin_check() {
        assert!(valid_pin("1234") && valid_pin("123456"));
        assert!(!valid_pin("123") && !valid_pin("1234567") && !valid_pin("12a4"));
        let h = hash_pin("2468").unwrap();
        assert!(check_pin(&h, "2468"));
        assert!(!check_pin(&h, "2469"));
    }

    #[test]
    fn password_rules() {
        assert!(new_password_problem("short", "short").is_some());
        assert!(new_password_problem("long enough", "long enougH").is_some());
        assert!(new_password_problem("        ", "        ").is_some());
        assert!(new_password_problem("long enough", "long enough").is_none());
    }
}
