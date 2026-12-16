//! Автозапуск разом із Windows через розділ реєстру `Run` поточного користувача.

use std::{env, ffi::c_void};

use windows::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
    System::Registry::*,
};
use windows::core::{HSTRING, PCWSTR, w};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// Тут Диспетчер завдань позначає вимкнені ним програми: непарний перший байт значення.
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("SvitloTray");

/// Чи запуститься разом із Windows саме цей файл програми.
pub fn is_enabled() -> bool {
    let registered = read(RUN, RRF_RT_REG_SZ).map(|bytes| {
        let wide: Vec<u16> = bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        String::from_utf16_lossy(&wide).trim_end_matches('\0').to_lowercase()
    });
    let blocked = read(APPROVED, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|b| b & 1 == 1));
    !blocked && registered.is_some() && registered == command().ok().map(|c| c.to_lowercase())
}

/// Вмикає або вимикає автозапуск.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if !enabled {
        return delete(RUN);
    }
    let command = HSTRING::from(command()?);
    let bytes = (command.len() + 1) * 2; // разом із нульовим термінатором
    let data = command.as_ptr().cast::<c_void>();
    check(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(data), bytes as u32) })?;
    // Інакше вимкнення в Диспетчері завдань і далі переважало б.
    delete(APPROVED)
}

/// Шлях до програми в лапках, бо він може містити пробіли.
fn command() -> Result<String, String> {
    let exe = env::current_exe().map_err(|e| format!("Не вдалося визначити шлях до програми: {e}"))?;
    Ok(format!("\"{}\"", exe.display()))
}

/// Читає значення програми з розділу `key`.
fn read(key: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let mut size = 0u32;
    unsafe {
        let result = RegGetValueW(HKEY_CURRENT_USER, key, NAME, kind, None, None, Some(&mut size));
        if result != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        let buffer = Some(data.as_mut_ptr().cast());
        let result = RegGetValueW(HKEY_CURRENT_USER, key, NAME, kind, None, buffer, Some(&mut size));
        data.truncate(size as usize);
        (result == ERROR_SUCCESS).then_some(data)
    }
}

/// Видаляє значення програми; якщо його немає, це не помилка.
fn delete(key: PCWSTR) -> Result<(), String> {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, NAME) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => check(result),
    }
}

fn check(result: WIN32_ERROR) -> Result<(), String> {
    result.ok().map_err(|e| format!("Не вдалося змінити автозапуск: {}", e.message()))
}
