//! Копирование в буфер обмена с автоочисткой через 30 секунд.

use std::thread;
use std::time::Duration;

use anyhow::{anyhow, Result};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);

pub fn copy(text: &str) -> Result<()> {
    let mut cb = arboard::Clipboard::new().map_err(|e| anyhow!("буфер обмена недоступен: {e}"))?;
    cb.set_text(text.to_string()).map_err(|e| anyhow!("не удалось скопировать: {e}"))?;
    Ok(())
}

/// Копирует секрет и очищает буфер через 30 секунд, если там всё ещё он.
pub fn copy_secret(text: &str) -> Result<()> {
    copy(text)?;
    let secret = text.to_string();
    thread::spawn(move || {
        thread::sleep(CLEAR_AFTER);
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if cb.get_text().map(|t| t == secret).unwrap_or(false) {
                let _ = cb.clear();
            }
        }
    });
    Ok(())
}
