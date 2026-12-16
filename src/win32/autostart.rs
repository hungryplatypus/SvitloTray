//! Автозапуск разом із Windows через розділ реєстру `Run` поточного користувача.

use std::{env, path::Path};

use windows::Win32::{Foundation::ERROR_SUCCESS, System::Registry::*};
use windows::core::{PCWSTR, w};

use super::registry;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// Тут Диспетчер завдань позначає вимкнені ним програми: непарний перший байт значення.
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("SvitloTray");

/// Чи запуститься разом із Windows саме цей файл програми.
pub fn is_enabled() -> bool {
    env::current_exe().is_ok_and(|exe| is_enabled_for(&exe))
}

/// Чи запуститься разом із Windows програма `exe`.
pub fn is_enabled_for(exe: &Path) -> bool {
    let registered = read(RUN, RRF_RT_REG_SZ).map(|bytes| {
        let wide: Vec<u16> = bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        String::from_utf16_lossy(&wide).trim_end_matches('\0').to_lowercase()
    });
    let blocked = read(APPROVED, RRF_RT_REG_BINARY).is_some_and(|b| b.first().is_some_and(|b| b & 1 == 1));
    !blocked && registered == Some(command(exe).to_lowercase())
}

/// Вмикає або вимикає автозапуск цього файлу програми.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    if !enabled {
        return disable();
    }
    let exe = env::current_exe().map_err(|e| format!("Не вдалося визначити шлях до програми: {e}"))?;
    enable(&exe)
}

/// Вмикає автозапуск програми `exe`.
pub fn enable(exe: &Path) -> Result<(), String> {
    registry::set_string(RUN, NAME, &command(exe))?;
    // Інакше вимкнення в Диспетчері завдань і далі переважало б.
    registry::delete_value(APPROVED, NAME)
}

/// Вимикає автозапуск.
pub fn disable() -> Result<(), String> {
    registry::delete_value(RUN, NAME)
}

/// Шлях до програми в лапках, бо він може містити пробіли.
fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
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
