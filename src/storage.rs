//! Хранение базы в папке data рядом с exe.
//!
//! База хранится одним из двух способов, по выбору пользователя:
//! - без пароля — открытым файлом `база.json`;
//! - с мастер-паролем — зашифрованным файлом `база.enc` (см. `crypto`).
//! Сохранение атомарное: сначала временный файл, потом замена. Перед первым сохранением за сеанс
//! прошлая версия копируется в data/копии; копии хранятся так же, как сама база.
//! При включении шифрования открытые файлы шифруются, затем перезаписываются нулями и удаляются.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{self, Envelope, Key, PinHash, Slot};
use crate::model::Vault;
use crate::util;

pub const VAULT_FILE: &str = "база.enc";
pub const PLAIN_FILE: &str = "база.json";
pub const SETTINGS_FILE: &str = "настройки.json";
pub const BACKUP_DIR: &str = "копии";
const BACKUPS_TO_KEEP: usize = 60;

/// Настройки окна. Лежат отдельно от базы и не шифруются: смена темы — не правка базы.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Светлая тема (по умолчанию тёмная).
    pub light: bool,
}

/// Что нашлось в папке при запуске.
pub enum Opened {
    /// Базы ещё нет: пользователь выбирает, ставить ли мастер-пароль.
    New,
    /// База без пароля: открывается сразу.
    Plain(Vault),
    /// Зашифрованная база: нужен мастер-пароль.
    Locked(Envelope),
}

/// Содержимое зашифрованной части файла.
#[derive(Serialize)]
struct ContentsRef<'a> {
    vault: &'a Vault,
    #[serde(skip_serializing_if = "Option::is_none")]
    pin: Option<&'a PinHash>,
}

#[derive(Deserialize)]
pub struct Contents {
    pub vault: Vault,
    #[serde(default)]
    pub pin: Option<PinHash>,
}

impl Contents {
    pub fn decode(plain: &[u8]) -> Result<Contents> {
        let mut contents: Contents = serde_json::from_slice(plain).context("база расшифрована, но её содержимое не читается")?;
        contents.vault.upgrade();
        Ok(contents)
    }
}

pub struct Store {
    pub dir: PathBuf,
    backed_up_this_session: bool,
    /// База без пароля, открытым файлом.
    plain: bool,
    key: Option<Key>,
    slots: Vec<Slot>,
    pub pin: Option<PinHash>,
}

impl Store {
    /// Файл базы в текущем режиме.
    pub fn file(&self) -> PathBuf {
        self.dir.join(if self.plain { PLAIN_FILE } else { VAULT_FILE })
    }

    fn ext(&self) -> &'static str {
        if self.plain {
            "json"
        } else {
            "enc"
        }
    }

    /// Смотрит, что лежит в папке. Испорченный файл не трогается: возвращается ошибка.
    pub fn probe(dir: &Path) -> Result<(Store, Opened)> {
        let store = Store { dir: dir.to_path_buf(), backed_up_this_session: false, plain: false, key: None, slots: Vec::new(), pin: None };
        let path = dir.join(VAULT_FILE);
        if path.exists() {
            let text = fs::read_to_string(&path).with_context(|| format!("не удалось прочитать {}", path.display()))?;
            let env = Envelope::parse(&text).with_context(|| {
                format!("файл базы {} не открывается. Прошлые версии лежат в папке «{BACKUP_DIR}» рядом с ним", path.display())
            })?;
            return Ok((store, Opened::Locked(env)));
        }
        let plain = dir.join(PLAIN_FILE);
        if plain.exists() {
            let text = fs::read_to_string(&plain).with_context(|| format!("не удалось прочитать {}", plain.display()))?;
            let mut vault: Vault = serde_json::from_str(&text).with_context(|| {
                format!("файл базы {} повреждён или в неизвестном формате. Прошлые версии лежат в папке «{BACKUP_DIR}» рядом с ним", plain.display())
            })?;
            vault.upgrade();
            return Ok((store, Opened::Plain(vault)));
        }
        Ok((store, Opened::New))
    }

    /// Можно читать и сохранять: база без пароля или пароль уже введён.
    pub fn is_open(&self) -> bool {
        self.plain || self.key.is_some()
    }

    pub fn is_encrypted(&self) -> bool {
        self.key.is_some()
    }

    /// Копия ключа данных для проверки пароля в фоновом потоке.
    pub fn key(&self) -> Option<Key> {
        self.key.clone()
    }

    pub fn slot(&self, kind: &str) -> Option<Slot> {
        self.slots.iter().find(|s| s.kind == kind).cloned()
    }

    /// Работать с базой без пароля.
    pub fn open_plain(&mut self) {
        self.plain = true;
        self.key = None;
        self.slots.clear();
        self.pin = None;
    }

    /// Новая база без пароля.
    pub fn create_plain(&mut self, vault: &mut Vault) -> Result<()> {
        self.open_plain();
        self.save(vault)
    }

    /// Запомнить ключ после того, как пароль подошёл. Слоты других видов отбрасываются:
    /// при следующей записи в файле останется только слот мастер-пароля.
    pub fn install(&mut self, key: Key, slots: Vec<Slot>, pin: Option<PinHash>) {
        self.plain = false;
        self.key = Some(key);
        self.slots = slots.into_iter().filter(|s| s.kind == crypto::KIND_PASSWORD).collect();
        self.pin = pin;
    }

    /// Первое сохранение под новым паролем (новая база или включение шифрования).
    /// Открытая база и её открытые копии, если были, шифруются тем же ключом, а открытые файлы затираются.
    pub fn create(&mut self, key: Key, slots: Vec<Slot>, vault: &mut Vault) -> Result<()> {
        self.install(key, slots, None);
        self.save(vault)?;
        self.migrate_legacy(false)
    }

    /// Выключить шифрование: база и копии переписываются открытыми файлами, зашифрованные удаляются.
    pub fn disable_encryption(&mut self, vault: &Vault) -> Result<()> {
        let key = self.key.clone().context("шифрование уже выключено")?;
        self.open_plain();
        self.write(vault)?;
        let enc = self.dir.join(VAULT_FILE);
        if enc.exists() {
            fs::remove_file(&enc).with_context(|| format!("не удалось удалить {}", enc.display()))?;
        }
        for path in list(&self.dir.join(BACKUP_DIR), "enc") {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let Ok(env) = Envelope::parse(&text) else { continue };
            let Ok(plain) = env.open_data(&key) else { continue };
            let Ok(contents) = Contents::decode(&plain) else { continue };
            write_atomic(&path.with_extension("json"), serde_json::to_string_pretty(&contents.vault)?.as_bytes())?;
            let _ = fs::remove_file(&path);
        }
        Ok(())
    }

    /// После входа: если перенос открытой базы когда-то прервался, рядом с зашифрованной могли
    /// остаться открытые файлы. Их содержимое уходит в зашифрованные копии, сами файлы затираются.
    pub fn secure_leftovers(&self) -> Result<()> {
        self.migrate_legacy(true)
    }

    /// Открыть зашифрованную базу паролем без окна (для `--password`).
    pub fn unlock_with(&mut self, env: &Envelope, password: &str) -> Result<Vault> {
        let Some((key, plain)) = env.unlock(crypto::KIND_PASSWORD, password)? else { bail!("неверный мастер-пароль") };
        let contents = Contents::decode(&plain)?;
        self.install(key, env.slots.clone(), contents.pin);
        self.secure_leftovers()?;
        Ok(contents.vault)
    }

    pub fn save(&mut self, vault: &mut Vault) -> Result<()> {
        if !self.is_open() {
            bail!("база закрыта: сначала нужен мастер-пароль");
        }
        vault.modified = util::now();
        vault.changes += 1;
        fs::create_dir_all(&self.dir).with_context(|| format!("не удалось создать папку {}", self.dir.display()))?;
        let path = self.file();
        if !self.backed_up_this_session && path.exists() {
            self.backup(&path)?;
            self.backed_up_this_session = true;
        }
        self.write(vault)
    }

    /// Сохранение, после которого что-то исчезает: прежняя база с этим обязательно остаётся в копиях.
    pub fn save_keeping_copy(&mut self, vault: &mut Vault) -> Result<()> {
        self.backed_up_this_session = false;
        self.save(vault)
    }

    /// Заменить слот (новый мастер-пароль) и переписать базу и копии.
    pub fn replace_slot(&mut self, slot: Slot, vault: &Vault) -> Result<()> {
        if !self.is_encrypted() {
            bail!("шифрование выключено");
        }
        self.slots.retain(|s| s.kind != slot.kind);
        self.slots.push(slot);
        self.write(vault)?;
        self.rewrite_backup_slots();
        Ok(())
    }

    pub fn set_pin(&mut self, pin: Option<PinHash>, vault: &Vault) -> Result<()> {
        if !self.is_encrypted() {
            bail!("PIN работает только вместе с мастер-паролем");
        }
        self.pin = pin;
        self.write(vault)
    }

    fn write(&self, vault: &Vault) -> Result<()> {
        let text = if self.plain {
            serde_json::to_string_pretty(vault)?
        } else {
            let key = self.key.as_ref().context("база закрыта")?;
            let plain = Zeroizing::new(serde_json::to_vec(&ContentsRef { vault, pin: self.pin.as_ref() })?);
            serde_json::to_string_pretty(&Envelope::seal(key, self.slots.clone(), &plain)?)?
        };
        fs::create_dir_all(&self.dir)?;
        write_atomic(&self.file(), text.as_bytes())
    }

    /// После смены пароля копии должны открываться новым паролем: ключ данных тот же,
    /// поэтому достаточно заменить в них слоты. Нечитаемые копии пропускаются.
    fn rewrite_backup_slots(&self) {
        for path in list(&self.dir.join(BACKUP_DIR), "enc") {
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let Ok(mut env) = Envelope::parse(&text) else { continue };
            env.slots = self.slots.clone();
            if let Ok(text) = serde_json::to_string_pretty(&env) {
                let _ = write_atomic(&path, text.as_bytes());
            }
        }
    }

    /// Зашифровать открытую базу из файла в `target`. `false` — файл не читается как база.
    fn seal_legacy(&self, path: &Path, target: &Path) -> Result<bool> {
        let Ok(text) = fs::read_to_string(path) else { return Ok(false) };
        let Ok(vault) = serde_json::from_str::<Vault>(&text) else { return Ok(false) };
        let key = self.key.as_ref().context("база закрыта")?;
        let plain = Zeroizing::new(serde_json::to_vec(&ContentsRef { vault: &vault, pin: None })?);
        let sealed = serde_json::to_string_pretty(&Envelope::seal(key, self.slots.clone(), &plain)?)?;
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(target, sealed.as_bytes())?;
        Ok(true)
    }

    /// Открытые копии шифруются рядом с собой, открытая база — затирается. `keep_base` — сохранить её
    /// содержимое в зашифрованную копию (когда это остаток, а не только что зашифрованная база).
    fn migrate_legacy(&self, keep_base: bool) -> Result<()> {
        let backups = self.dir.join(BACKUP_DIR);
        for path in list(&backups, "json") {
            if self.seal_legacy(&path, &path.with_extension("enc"))? {
                wipe(&path)?;
            }
        }
        let legacy = self.dir.join(PLAIN_FILE);
        if legacy.exists() {
            let name = format!("база-{}-открытая.enc", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"));
            if !keep_base || self.seal_legacy(&legacy, &backups.join(name))? {
                wipe(&legacy)?;
            }
        }
        let tmp = self.dir.join(format!("{PLAIN_FILE}.tmp"));
        if tmp.exists() {
            wipe(&tmp)?;
        }
        Ok(())
    }

    pub fn load_settings(&self) -> Settings {
        fs::read_to_string(self.dir.join(SETTINGS_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.dir.join(SETTINGS_FILE), serde_json::to_string_pretty(settings)?).context("не удалось сохранить настройки")
    }

    fn backup(&self, path: &Path) -> Result<()> {
        let dir = self.dir.join(BACKUP_DIR);
        fs::create_dir_all(&dir)?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
        let mut target = dir.join(format!("база-{stamp}.{}", self.ext()));
        let mut n = 2;
        while target.exists() {
            target = dir.join(format!("база-{stamp}-{n}.{}", self.ext()));
            n += 1;
        }
        fs::copy(path, target).context("не удалось сделать копию базы")?;
        let mut copies = list(&dir, self.ext());
        copies.sort();
        while copies.len() > BACKUPS_TO_KEEP {
            let oldest = copies.remove(0);
            let _ = fs::remove_file(oldest);
        }
        Ok(())
    }
}

fn list(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == ext).unwrap_or(false))
        .collect()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = File::create(&tmp).with_context(|| format!("не удалось записать {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).with_context(|| format!("не удалось заменить {}", path.display()))
}

/// Перезаписать файл нулями и удалить. На флэшке контроллер может сохранить старые блоки,
/// так что это лучшее, что можно сделать без шифрования всего диска.
fn wipe(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
            let zeros = vec![0u8; 64 * 1024];
            let mut left = meta.len();
            while left > 0 {
                let n = left.min(zeros.len() as u64) as usize;
                if f.write_all(&zeros[..n]).is_err() {
                    break;
                }
                left -= n as u64;
            }
            let _ = f.sync_all();
        }
    }
    fs::remove_file(path).with_context(|| format!("не удалось удалить открытый файл {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kluch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn create_save_reopen_and_backup() {
        let dir = temp("roundtrip");
        let (mut store, opened) = Store::probe(&dir).unwrap();
        assert!(matches!(opened, Opened::New));
        let mut vault = Vault::new_default();
        let (key, slots) = crypto::create("master password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        vault.people[0].name = "Тест".into();
        store.save(&mut vault).unwrap();
        let text = fs::read_to_string(dir.join(VAULT_FILE)).unwrap();
        assert!(!text.contains("Тест") && !text.contains("Доверенные"));

        let (mut store2, opened) = Store::probe(&dir).unwrap();
        let Opened::Locked(env) = opened else { panic!("ожидалась зашифрованная база") };
        assert!(store2.unlock_with(&env, "wrong password").is_err());
        let mut v = store2.unlock_with(&env, "master password").unwrap();
        assert_eq!(v.people[0].name, "Тест");
        assert_eq!(v.changes, 2);
        // каждая сессия делает копию перед первым сохранением, копии тоже зашифрованы;
        // сделанные в одну секунду не затирают друг друга
        store2.save(&mut v).unwrap();
        let copies = list(&dir.join(BACKUP_DIR), "enc");
        assert_eq!(copies.len(), 2);
        for path in &copies {
            let copy = Envelope::parse(&fs::read_to_string(path).unwrap()).unwrap();
            assert!(copy.unlock(crypto::KIND_PASSWORD, "master password").unwrap().is_some());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_password_opens_base_and_backups() {
        let dir = temp("rekey");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        let (key, slots) = crypto::create("first password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Locked(env) = opened else { panic!() };
        let mut vault = store.unlock_with(&env, "first password").unwrap();
        store.save(&mut vault).unwrap(); // появилась копия
        let slot = Slot::seal(crypto::KIND_PASSWORD, "second password", &store.key().unwrap()).unwrap();
        store.replace_slot(slot, &vault).unwrap();
        for path in list(&dir.join(BACKUP_DIR), "enc").into_iter().chain([dir.join(VAULT_FILE)]) {
            let env = Envelope::parse(&fs::read_to_string(&path).unwrap()).unwrap();
            assert!(env.unlock(crypto::KIND_PASSWORD, "first password").unwrap().is_none());
            assert!(env.unlock(crypto::KIND_PASSWORD, "second password").unwrap().is_some());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_deletion_leaves_a_copy() {
        let dir = temp("deletion");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        store.create_plain(&mut vault).unwrap();
        for name in ["Первый", "Второй", "Третий"] {
            vault.people[0].name = name.into();
            store.save(&mut vault).unwrap();
            vault.people[0].name = "Пусто".into();
            store.save_keeping_copy(&mut vault).unwrap();
        }
        let copies: Vec<String> = list(&dir.join(BACKUP_DIR), store.ext()).iter().map(|p| fs::read_to_string(p).unwrap()).collect();
        for name in ["Первый", "Второй", "Третий"] {
            assert!(copies.iter().any(|t| t.contains(name)), "нет копии с «{name}»");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_base_without_password() {
        let dir = temp("plain");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        store.create_plain(&mut vault).unwrap();
        assert!(store.is_open() && !store.is_encrypted());
        vault.people[0].name = "Открытый".into();
        store.save(&mut vault).unwrap();
        let (_, opened) = Store::probe(&dir).unwrap();
        let Opened::Plain(v) = opened else { panic!("ожидалась база без пароля") };
        assert_eq!(v.people[0].name, "Открытый");
        assert!(!dir.join(VAULT_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plain_base_and_copies_are_encrypted_on_request_and_wiped() {
        let dir = temp("encrypt");
        fs::create_dir_all(dir.join(BACKUP_DIR)).unwrap();
        let mut old = Vault::new_default();
        old.people[0].name = "Открытый".into();
        let json = serde_json::to_string_pretty(&old).unwrap();
        fs::write(dir.join(PLAIN_FILE), &json).unwrap();
        fs::write(dir.join(BACKUP_DIR).join("база-2026-01-01_10-00-00.json"), &json).unwrap();

        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Plain(mut vault) = opened else { panic!("ожидалась база без пароля") };
        store.open_plain();
        store.save(&mut vault).unwrap(); // копия прошлой версии, тоже открытая
        assert_eq!(list(&dir.join(BACKUP_DIR), "json").len(), 2);

        let (key, slots) = crypto::create("master password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        assert!(!dir.join(PLAIN_FILE).exists());
        assert!(list(&dir.join(BACKUP_DIR), "json").is_empty());
        let copies = list(&dir.join(BACKUP_DIR), "enc");
        assert_eq!(copies.len(), 2);
        for path in copies {
            let copy = Envelope::parse(&fs::read_to_string(&path).unwrap()).unwrap();
            let (_, plain) = copy.unlock(crypto::KIND_PASSWORD, "master password").unwrap().unwrap();
            assert_eq!(Contents::decode(&plain).unwrap().vault.people[0].name, "Открытый");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabling_encryption_leaves_plain_base_and_copies() {
        let dir = temp("decrypt");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        let (key, slots) = crypto::create("master password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Locked(env) = opened else { panic!() };
        let mut vault = store.unlock_with(&env, "master password").unwrap();
        vault.people[0].name = "Снова открытый".into();
        store.save(&mut vault).unwrap(); // зашифрованная копия
        store.disable_encryption(&vault).unwrap();

        assert!(!dir.join(VAULT_FILE).exists());
        assert!(list(&dir.join(BACKUP_DIR), "enc").is_empty());
        assert_eq!(list(&dir.join(BACKUP_DIR), "json").len(), 1);
        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Plain(mut v) = opened else { panic!("ожидалась база без пароля") };
        assert_eq!(v.people[0].name, "Снова открытый");
        store.open_plain();
        assert!(store.set_pin(Some(crypto::hash_pin("1234").unwrap()), &v).is_err());
        store.save(&mut v).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftover_open_base_is_sealed_into_copies_on_unlock() {
        let dir = temp("leftover");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        let (key, slots) = crypto::create("master password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        // перенос когда-то прервался: открытый файл остался рядом с зашифрованным
        let mut old = Vault::new_default();
        old.people[0].name = "Остаток".into();
        fs::write(dir.join(PLAIN_FILE), serde_json::to_string(&old).unwrap()).unwrap();

        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Locked(env) = opened else { panic!() };
        store.unlock_with(&env, "master password").unwrap();
        assert!(!dir.join(PLAIN_FILE).exists());
        let copies = list(&dir.join(BACKUP_DIR), "enc");
        assert_eq!(copies.len(), 1);
        let copy = Envelope::parse(&fs::read_to_string(&copies[0]).unwrap()).unwrap();
        let (_, plain) = copy.unlock(crypto::KIND_PASSWORD, "master password").unwrap().unwrap();
        assert_eq!(Contents::decode(&plain).unwrap().vault.people[0].name, "Остаток");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn closed_store_refuses_to_save() {
        let dir = temp("closed");
        let (mut store, _) = Store::probe(&dir).unwrap();
        assert!(store.save(&mut Vault::new_default()).is_err());
        assert!(!dir.join(VAULT_FILE).exists());
    }

    #[test]
    fn broken_file_is_not_overwritten() {
        let dir = temp("broken");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(VAULT_FILE), "{ это не json").unwrap();
        assert!(Store::probe(&dir).is_err());
        assert_eq!(fs::read_to_string(dir.join(VAULT_FILE)).unwrap(), "{ это не json");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pin_survives_reopen() {
        let dir = temp("pin");
        let (mut store, _) = Store::probe(&dir).unwrap();
        let mut vault = Vault::new_default();
        let (key, slots) = crypto::create("master password").unwrap();
        store.create(key, slots, &mut vault).unwrap();
        store.set_pin(Some(crypto::hash_pin("1357").unwrap()), &vault).unwrap();
        let (mut store, opened) = Store::probe(&dir).unwrap();
        let Opened::Locked(env) = opened else { panic!() };
        store.unlock_with(&env, "master password").unwrap();
        assert!(crypto::check_pin(store.pin.as_ref().unwrap(), "1357"));
        let _ = fs::remove_dir_all(&dir);
    }
}
