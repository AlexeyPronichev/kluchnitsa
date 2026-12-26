//! Копирование в буфер обмена с автоочисткой через 30 секунд.

use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, Result};

pub const CLEAR_AFTER: Duration = Duration::from_secs(30);

/// Номер последнего копирования секрета: таймеры прежних копирований буфер уже не трогают.
static LAST_SECRET: AtomicU64 = AtomicU64::new(0);

/// Текст из буфера, если он там есть.
pub fn text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

pub fn copy(text: &str) -> Result<()> {
    let mut cb = arboard::Clipboard::new().map_err(|e| anyhow!("буфер обмена недоступен: {e}"))?;
    cb.set_text(text.to_string()).map_err(|e| anyhow!("не удалось скопировать: {e}"))?;
    Ok(())
}

/// Копирует секрет и очищает буфер через 30 секунд, если там всё ещё он. Повторное копирование
/// начинает отсчёт заново.
pub fn copy_secret(text: &str) -> Result<()> {
    copy(text)?;
    let secret = text.to_string();
    let number = LAST_SECRET.fetch_add(1, Ordering::SeqCst) + 1;
    thread::spawn(move || {
        thread::sleep(CLEAR_AFTER);
        if LAST_SECRET.load(Ordering::SeqCst) != number {
            return;
        }
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if cb.get_text().map(|t| t == secret).unwrap_or(false) {
                let _ = cb.clear();
            }
        }
    });
    Ok(())
}
