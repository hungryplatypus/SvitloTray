//! Запис і видалення значень у `HKEY_CURRENT_USER`.

use std::ffi::c_void;

use windows::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR},
    System::Registry::{HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegSetKeyValueW},
};
use windows::core::{HSTRING, PCWSTR};

/// Записує рядок; розділ за потреби створюється.
pub fn set_string(key: PCWSTR, name: PCWSTR, value: &str) -> Result<(), String> {
    let value = HSTRING::from(value);
    let size = (value.len() + 1) * 2; // разом із нульовим термінатором
    set(key, name, REG_SZ.0, value.as_ptr().cast(), size)
}

/// Записує число; розділ за потреби створюється.
pub fn set_dword(key: PCWSTR, name: PCWSTR, value: u32) -> Result<(), String> {
    set(key, name, REG_DWORD.0, (&raw const value).cast(), size_of::<u32>())
}

/// Видаляє значення; якщо його немає, це не помилка.
pub fn delete_value(key: PCWSTR, name: PCWSTR) -> Result<(), String> {
    check_delete(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name) })
}

/// Видаляє розділ разом із вмістом; якщо його немає, це не помилка.
pub fn delete_key(key: PCWSTR) -> Result<(), String> {
    check_delete(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key) })
}

fn set(key: PCWSTR, name: PCWSTR, kind: u32, data: *const c_void, size: usize) -> Result<(), String> {
    check(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, kind, Some(data), size as u32) })
}

fn check_delete(result: WIN32_ERROR) -> Result<(), String> {
    if result == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(result) }
}

fn check(result: WIN32_ERROR) -> Result<(), String> {
    result.ok().map_err(|e| format!("Не вдалося змінити реєстр: {}", e.message()))
}
