//! Установщик SvitloTray: одне вікно, без прав адміністратора.
//!
//! Сама програма вбудована в цей файл. Збирати через `tools/build-release.ps1`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod window;

use std::process::ExitCode;

use svitlo_tray::win32;

/// Вміст `svitlo-tray.exe`; порожній, якщо збирали без `SVITLO_TRAY_EXE`.
static APP: &[u8] = include_bytes!(env!("SVITLO_TRAY_PAYLOAD"));

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => match window::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                win32::show_error(None, &error.message());
                ExitCode::FAILURE
            }
        },
        ["--uninstall"] => win32::uninstall(false),
        ["--uninstall", "--quiet"] => win32::uninstall(true),
        _ => {
            win32::show_error(None, "Невідомий параметр. Підтримується лише --uninstall [--quiet].");
            ExitCode::from(2)
        }
    }
}
