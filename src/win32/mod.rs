//! Графічний режим: приховане головне вікно та цикл повідомлень.

mod animation;
mod app;
pub mod autostart;
pub mod canvas;
mod flyout;
pub mod install;
mod registry;
mod taskbar_widget;
pub mod theme;
mod tray;

use std::{process::ExitCode, sync::OnceLock};

use windows::Win32::{
    Foundation::*,
    System::{
        Console::{ATTACH_PARENT_PROCESS, AttachConsole},
        LibraryLoader::GetModuleHandleW,
        Power::RegisterSuspendResumeNotification,
        Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize},
    },
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent},
        Shell::{NIN_SELECT, NINF_KEY},
        WindowsAndMessaging::*,
    },
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::config::Config;
use app::{App, FetchResult, TIMER_CARD, TIMER_FETCH, TIMER_TICK, with_app, with_card, with_widget};
use tray::{Action, MenuKind};

// Власні повідомлення головного вікна. Іконка, віджет і картка лише ставлять їх у чергу.
const WM_APP_TRAY: u32 = WM_APP;
const WM_APP_WIDGET_CLICK: u32 = WM_APP + 1;
/// `lparam` містить `Box<FetchResult>`.
const WM_APP_FETCHED: u32 = WM_APP + 2;
const WM_APP_SETTINGS: u32 = WM_APP + 3;
const WM_APP_RESUMED: u32 = WM_APP + 4;
const WM_APP_TASKBAR_CREATED: u32 = WM_APP + 5;
const WM_APP_WIDGET_MENU: u32 = WM_APP + 6;
const WM_APP_WIDGET_HOVER: u32 = WM_APP + 7;
// Повідомлення картки: `wparam` містить її HWND.
const WM_APP_CARD_DEACTIVATED: u32 = WM_APP + 8;
const WM_APP_CARD_CLOSE: u32 = WM_APP + 9;
const WM_APP_CARD_REFRESH: u32 = WM_APP + 10;
const WM_APP_CARD_SELECT: u32 = WM_APP + 11;
/// Картка догоріла, її вікно можна знищити.
const WM_APP_CARD_CLOSED: u32 = WM_APP + 12;

/// Програму просять завершитися, наприклад установщик під час оновлення.
const WM_APP_QUIT: u32 = WM_APP + 13;

/// Клас головного вікна; за ним установщик знаходить запущену програму.
const MAIN_CLASS: PCWSTR = w!("SvitloTrayMain");

/// Вибір іконки з клавіатури; у крейті windows цієї константи немає.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

/// Скільки курсор має затриматися на віджеті, щоб відкрилася картка.
const HOVER_MS: u32 = 250;

/// Номер повідомлення, яке Провідник розсилає після створення панелі завдань.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

/// Дає консольному режиму писати в термінал, з якого його запущено.
pub fn attach_parent_console() {
    // У debug-збірці консоль уже є, тож помилка тут очікувана.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Запускає програму в треї й працює до виходу; про помилку повідомляє вікном.
pub fn run() -> Result<(), String> {
    let result = run_message_loop();
    if let Err(error) = &result {
        show_error(None, error);
    }
    result
}

/// Видаляє встановлену програму; про помилку повідомляє вікном, якщо не `quiet`.
pub fn uninstall(quiet: bool) -> ExitCode {
    match install::uninstall(quiet) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if !quiet {
                show_error(None, &error);
            }
            ExitCode::FAILURE
        }
    }
}

fn run_message_loop() -> Result<(), String> {
    // Другий екземпляр одразу завершується. Дескриптор живе до кінця процесу.
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\SvitloTray")) };
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    mutex.map_err(|e| e.to_string())?;
    if already_running {
        return Ok(());
    }

    let config_path = Config::path()?;
    let config = Config::load_or_create(&config_path)?;

    TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    theme::apply_menu_theme();
    taskbar_widget::register_class();
    flyout::register_class();
    let hwnd = create_main_window().map_err(|e| e.to_string())?;
    app::install(App::start(hwnd, config, config_path));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// Створює приховане вікно, яке отримує всі повідомлення програми.
fn create_main_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // Звичайне приховане вікно: вікна HWND_MESSAGE не отримують широкомовних повідомлень.
        let (name, title) = (class.lpszClassName, w!("SvitloTray"));
        let hwnd =
            CreateWindowExW(WS_EX_TOOLWINDOW, name, title, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
        // Без цього ПК із Modern Standby не повідомляють про пробудження.
        let _ = RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        Ok(hwnd)
    }
}

/// Вікно панелі завдань та його DPI.
fn find_taskbar() -> (HWND, u32) {
    unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or_default();
        let dpi = GetDpiForWindow(taskbar);
        (taskbar, if dpi == 0 { 96 } else { dpi })
    }
}

/// Замовляє WM_MOUSELEAVE / WM_MOUSEHOVER для вікна.
fn track_mouse(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) -> bool {
    let mut event = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: flags,
        hwndTrack: hwnd,
        dwHoverTime: HOVER_MS,
    };
    unsafe { TrackMouseEvent(&mut event) }.is_ok()
}

/// Показує контекстне меню і виконує вибране.
///
/// Меню та вікна помилок мають власний цикл повідомлень, тому відкриваються, коли стан не позичено.
fn open_menu(hwnd: HWND, x: i32, y: i32, kind: MenuKind) {
    let Some(model) = with_app(|app| app.begin_menu(hwnd)).flatten() else { return };
    let action = tray::show_menu(hwnd, x, y, &model, kind);
    with_app(App::end_menu);
    match action {
        Some(Action::Quit) => {
            quit(hwnd);
            return;
        }
        Some(action) => {
            let rescaled = matches!(action, Action::Scale(_));
            if let Some(Err(error)) = with_app(|app| app.apply(action)) {
                show_error(Some(hwnd), &error);
            }
            if rescaled {
                // Меню забрало фокус і закрило картку; показуємо її вже в новому розмірі.
                with_app(|app| app.open_card(app.widget_center(x), true));
            }
        }
        None => {}
    }
    // Під час анімації повернення сторінок системі спричинило б ривки.
    if with_app(|app| app.has_card()) == Some(false) {
        trim_memory();
    }
}

/// Прибирає іконку, віджет і картку та завершує програму.
fn quit(hwnd: HWND) {
    app::uninstall();
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Меню вибору регіону та черги для кнопки на картці.
fn open_card_menu(card: HWND) {
    let at = with_card(|c| {
        c.pin();
        c.select_anchor()
    });
    let Some(at) = at else { return };
    open_menu(card, at.x, at.y, MenuKind::Selection);
    // Клацання повз меню могло перевести фокус в інше вікно.
    if unsafe { GetForegroundWindow() } != card {
        with_app(App::close_card);
    }
}

/// Екранні координати курсора.
fn cursor() -> POINT {
    let mut at = POINT::default();
    let _ = unsafe { GetCursorPos(&mut at) };
    at
}

/// Показує вікно з повідомленням про помилку.
pub fn show_error(owner: Option<HWND>, message: &str) {
    unsafe { MessageBoxW(owner, &HSTRING::from(message), w!("SvitloTray"), MB_OK | MB_ICONERROR) };
}

/// Повертає системі сторінки, потрібні лише під час завантаження чи показу меню.
fn trim_memory() {
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

/// Обробник повідомлень головного вікна.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let post = |msg| {
        let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
    };
    match msg {
        WM_TIMER if wparam.0 == TIMER_TICK => {
            with_app(App::refresh);
        }
        WM_TIMER if wparam.0 == TIMER_FETCH => {
            with_app(App::start_fetch);
        }
        WM_APP_FETCHED => {
            let result = unsafe { Box::from_raw(lparam.0 as *mut FetchResult) };
            with_app(|app| app.on_fetched(*result));
            trim_memory();
        }
        WM_APP_TRAY => {
            let (x, y) = (i32::from(wparam.0 as i16), i32::from((wparam.0 >> 16) as i16));
            match lparam.0 as u32 & 0xFFFF {
                WM_CONTEXTMENU => open_menu(hwnd, x, y, MenuKind::Full),
                NIN_SELECT | NIN_KEYSELECT => {
                    with_app(|app| app.toggle_card(x));
                }
                _ => {}
            }
        }
        WM_APP_WIDGET_MENU => {
            let at = cursor();
            open_menu(hwnd, at.x, at.y, MenuKind::Full);
        }
        WM_APP_WIDGET_CLICK => {
            with_app(|app| app.toggle_card(app.widget_center(cursor().x)));
        }
        WM_APP_WIDGET_HOVER => {
            with_app(|app| app.on_widget_hover(cursor().x));
        }
        WM_TIMER if wparam.0 == TIMER_CARD => {
            with_app(App::poll_card);
        }
        WM_APP_CARD_DEACTIVATED => {
            with_app(|app| app.on_card_deactivated(HWND(wparam.0 as _)));
        }
        WM_APP_CARD_CLOSED => {
            with_app(|app| app.on_card_closed(HWND(wparam.0 as _)));
        }
        WM_APP_CARD_CLOSE => {
            with_app(App::close_card);
        }
        WM_APP_CARD_REFRESH | WM_APP_RESUMED => {
            with_app(App::fetch_now);
        }
        WM_APP_CARD_SELECT => open_card_menu(HWND(wparam.0 as _)),
        WM_APP_SETTINGS => {
            theme::apply_menu_theme();
            with_app(App::on_settings_changed);
        }
        WM_APP_TASKBAR_CREATED => {
            with_app(App::on_taskbar_created);
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => post(WM_APP_SETTINGS),
        WM_POWERBROADCAST => {
            if wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                post(WM_APP_RESUMED);
            }
            return LRESULT(1);
        }
        WM_APP_QUIT => quit(hwnd),
        WM_CLOSE => post(WM_APP_QUIT),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ if TASKBAR_CREATED.get() == Some(&msg) => post(WM_APP_TASKBAR_CREATED),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}
