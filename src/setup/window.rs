//! Вікно установщика.
//!
//! Галочка й кнопка — стандартні елементи Windows, тож працюють із клавіатури та екранними
//! дикторами. Власний лише їхній вигляд: його малює обробник `NM_CUSTOMDRAW`.

use std::{cell::Cell, thread};

use svitlo_tray::win32::{
    autostart,
    canvas::{Canvas, coverage, mix},
    install, show_error,
    theme::{Font, Palette, scale},
};
use windows::Win32::{
    Foundation::*,
    Graphics::{
        Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::*,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::*,
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{EnableWindow, SetFocus},
        WindowsAndMessaging::*,
    },
};
use windows::core::{PCWSTR, Result, w};

/// Розмір вмісту вікна; тут і далі в одиницях, незалежних від DPI.
const CLIENT: SIZE = SIZE { cx: 400, cy: 232 };
const PADDING: i32 = 24;
const FOOTER_Y: i32 = 176;
/// Поле навколо елемента, де з'являється рамка фокуса.
const FOCUS: i32 = 3;

const ID_BUTTON: i32 = 1; // IDOK
const ID_CANCEL: i32 = 2; // IDCANCEL надсилає клавіша Esc
const ID_AUTOSTART: i32 = 3;
/// `lparam` містить `Box<InstallResult>`.
const WM_APP_FINISHED: u32 = WM_APP;
/// Системні повідомлення діалогів про кнопку за замовчуванням.
const DM_GETDEFID: u32 = WM_USER;
const DC_HASDEFID: isize = 0x534B;

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

type InstallResult = std::result::Result<(), String>;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Ready,
    Working,
    Done,
}

thread_local! {
    static STAGE: Cell<Stage> = const { Cell::new(Stage::Ready) };
    static PALETTE: Cell<Palette> = Cell::new(Palette::apps());
}

/// Показує вікно й працює, доки його не закриють.
pub fn run() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), icon_id())?,
            lpszClassName: w!("SvitloTraySetup"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, title) = (class.lpszClassName, w!("Встановлення SvitloTray"));
        let at = CW_USEDEFAULT;
        let hwnd =
            CreateWindowExW(Default::default(), name, title, STYLE, at, at, 0, 0, None, None, Some(instance), None)?;
        create_controls(hwnd, instance)?;
        apply_title_theme(hwnd);
        center(hwnd)?;
        layout(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        focus(hwnd, ID_BUTTON);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}

/// Номер значка в ресурсах, куди його кладе `build.rs`.
fn icon_id() -> PCWSTR {
    PCWSTR(1 as _)
}

fn create_controls(hwnd: HWND, instance: HINSTANCE) -> Result<()> {
    let updating = install::is_installed();
    let label = if updating { w!("Оновити") } else { w!("Встановити") };
    let common = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    let create = |text, style: i32, id: i32| unsafe {
        let (style, menu) = (common | WINDOW_STYLE(style as u32), HMENU(id as _));
        let button = w!("BUTTON");
        CreateWindowExW(
            Default::default(),
            button,
            text,
            style,
            0,
            0,
            0,
            0,
            Some(hwnd),
            Some(menu),
            Some(instance),
            None,
        )
    };
    create(w!("Запускати разом із Windows"), BS_AUTOCHECKBOX, ID_AUTOSTART)?;
    create(label, BS_DEFPUSHBUTTON, ID_BUTTON)?;
    // Оновлення не має вмикати автозапуск, який користувач свідомо вимкнув.
    let checked = !updating || install::installed_exe().is_ok_and(|exe| autostart::is_enabled_for(&exe));
    unsafe { CheckDlgButton(hwnd, ID_AUTOSTART, if checked { BST_CHECKED } else { BST_UNCHECKED }) }
}

/// Ставить вікно потрібного розміру посередині екрана.
fn center(hwnd: HWND) -> Result<()> {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let mut frame = RECT { left: 0, top: 0, right: scale(CLIENT.cx, dpi), bottom: scale(CLIENT.cy, dpi) };
        AdjustWindowRectExForDpi(&mut frame, STYLE, false, Default::default(), dpi)?;
        let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
        let work = info.rcWork;
        let (x, y) = ((work.left + work.right - width) / 2, (work.top + work.bottom - height) / 2);
        SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE)
    }
}

/// Розставляє галочку й кнопку за поточним DPI.
fn layout(hwnd: HWND) {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let place = |id, x: i32, y: i32, width: i32, height: i32| unsafe {
        if let Ok(control) = GetDlgItem(Some(hwnd), id) {
            let s = |dip| scale(dip, dpi);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(control, None, s(x), s(y), s(width), s(height), flags);
        }
    };
    place(ID_AUTOSTART, PADDING - FOCUS, 134, 220, 26);
    let (width, height) = (116 + 2 * FOCUS, 32 + 2 * FOCUS);
    place(ID_BUTTON, CLIENT.cx - PADDING + FOCUS - width, FOOTER_Y + 12 - FOCUS, width, height);
}

/// Заголовок вікна світлий або темний разом із вмістом.
fn apply_title_theme(hwnd: HWND) {
    let dark = i32::from(PALETTE.get().is_dark());
    let size = size_of::<i32>() as u32;
    let _ = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), size) };
}

fn focus(hwnd: HWND, id: i32) {
    if let Ok(control) = unsafe { GetDlgItem(Some(hwnd), id) } {
        let _ = unsafe { SetFocus(Some(control)) };
    }
}

fn enable(hwnd: HWND, id: i32, enabled: bool) {
    if let Ok(control) = unsafe { GetDlgItem(Some(hwnd), id) } {
        let _ = unsafe { EnableWindow(control, enabled) };
    }
}

fn set_text(hwnd: HWND, id: i32, text: PCWSTR) {
    let _ = unsafe { SetDlgItemTextW(hwnd, id, text) };
}

/// Запускає встановлення у фоновому потоці, щоб вікно не зависало.
fn start(hwnd: HWND) {
    let autostart = unsafe { IsDlgButtonChecked(hwnd, ID_AUTOSTART) } == BST_CHECKED.0;
    STAGE.set(Stage::Working);
    enable(hwnd, ID_AUTOSTART, false);
    enable(hwnd, ID_BUTTON, false);
    // HWND не Send, але PostMessageW дозволено викликати з будь-якого потоку.
    let target = hwnd.0 as usize;
    thread::spawn(move || {
        let result: InstallResult = if crate::APP.is_empty() {
            Err("Цей установщик зібрано без програми. Скористайтеся tools/build-release.ps1.".into())
        } else {
            install::install(crate::APP, autostart)
        };
        let lparam = LPARAM(Box::into_raw(Box::new(result)) as isize);
        let _ = unsafe { PostMessageW(Some(HWND(target as _)), WM_APP_FINISHED, WPARAM(0), lparam) };
    });
}

/// Показує результат встановлення; після невдачі можна спробувати ще раз.
fn finish(hwnd: HWND, result: InstallResult) {
    enable(hwnd, ID_BUTTON, true);
    match result {
        Ok(()) => {
            STAGE.set(Stage::Done);
            set_text(hwnd, ID_BUTTON, w!("Закрити"));
        }
        Err(error) => {
            STAGE.set(Stage::Ready);
            enable(hwnd, ID_AUTOSTART, true);
            show_error(Some(hwnd), &error);
        }
    }
    focus(hwnd, ID_BUTTON);
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

/// Малює все, крім галочки та кнопки.
fn paint(hwnd: HWND, target: HDC) {
    let (dpi, p) = (unsafe { GetDpiForWindow(hwnd) }, PALETTE.get());
    let s = |dip| scale(dip, dpi);
    let Some(mut canvas) = Canvas::new(s(CLIENT.cx), s(CLIENT.cy)) else { return };
    canvas.pixels().fill(p.background);
    draw_icon(&canvas, s(PADDING), s(22), s(48));

    let body = Font::body(dpi);
    let text_x = s(PADDING + 48 + 16);
    canvas.text(&Font::title(dpi), p.text, text_x, s(20), "SvitloTray");
    canvas.text(&body, p.secondary, text_x, s(51), concat!("Версія ", env!("CARGO_PKG_VERSION")));
    canvas.text(&body, p.text, s(PADDING), s(88), "Графік відключень електроенергії для вашої черги");
    canvas.text(&body, p.text, s(PADDING), s(106), "просто на панелі завдань Windows.");

    let footer = RECT { left: 0, top: s(FOOTER_Y), right: canvas.width, bottom: canvas.height };
    canvas.round_rect(RECT { bottom: footer.top + s(1), ..footer }, 0, p.stroke);
    let note = match STAGE.get() {
        Stage::Ready => "Права адміністратора не потрібні",
        Stage::Working => "Встановлення…",
        Stage::Done => "Готово! Іконка вже в треї",
    };
    let y = (footer.top + footer.bottom - canvas.measure(&body, note).cy) / 2;
    canvas.text(&body, p.secondary, s(PADDING), y, note);
    let _ = unsafe { BitBlt(target, 0, 0, canvas.width, canvas.height, Some(canvas.dc), 0, 0, SRCCOPY) };
}

/// Значок програми з ресурсів цього файлу.
fn draw_icon(canvas: &Canvas, x: i32, y: i32, size: i32) {
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let Ok(icon) = LoadImageW(Some(instance.into()), icon_id(), IMAGE_ICON, size, size, LR_DEFAULTCOLOR) else {
            return;
        };
        let icon = HICON(icon.0);
        let _ = DrawIconEx(canvas.dc, x, y, icon, size, size, 0, None, DI_NORMAL);
        let _ = DestroyIcon(icon);
    }
}

/// Малює галочку або кнопку замість Windows.
fn paint_control(draw: &NMCUSTOMDRAW) {
    let hwnd = draw.hdr.hwndFrom;
    let (width, height) = (draw.rc.right - draw.rc.left, draw.rc.bottom - draw.rc.top);
    let Some(mut canvas) = Canvas::new(width, height) else { return };
    let (dpi, p) = (unsafe { GetDpiForWindow(hwnd) }, PALETTE.get());
    canvas.pixels().fill(p.background);

    let full = RECT { left: 0, top: 0, right: width, bottom: height };
    let has = |flag: NMCUSTOMDRAW_DRAW_STATE_FLAGS| draw.uItemState.0 & flag.0 != 0;
    // Рамку фокуса Windows радить показувати лише тим, хто користується клавіатурою.
    let hidden = unsafe { SendMessageW(hwnd, WM_QUERYUISTATE, None, None) }.0 as u32 & UISF_HIDEFOCUS != 0;
    if has(CDIS_FOCUS) && !hidden {
        canvas.round_rect(full, scale(6, dpi), p.text);
        canvas.round_rect(inset(full, scale(1, dpi)), scale(5, dpi), p.background);
    }

    let mut text = [0u16; 64];
    let length = unsafe { GetWindowTextW(hwnd, &mut text) } as usize;
    let text = String::from_utf16_lossy(&text[..length]);
    // Наведений елемент трохи блідіший, натиснутий ще блідіший.
    let fade = if has(CDIS_SELECTED) { 50 } else { 25 * u32::from(has(CDIS_HOT)) };
    let control = Control { rect: inset(full, scale(FOCUS, dpi)), text, fade, enabled: !has(CDIS_DISABLED), dpi };
    if draw.hdr.idFrom == ID_AUTOSTART as usize {
        let checked = unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None) }.0 == BST_CHECKED.0 as isize;
        control.draw_checkbox(&mut canvas, &p, checked);
    } else {
        control.draw_button(&mut canvas, &p);
    }
    unsafe {
        let _ = BitBlt(draw.hdc, draw.rc.left, draw.rc.top, width, height, Some(canvas.dc), 0, 0, SRCCOPY);
    }
}

/// Вигляд елемента на цю мить.
struct Control {
    rect: RECT,
    text: String,
    /// Наскільки колір змішано з тлом, 0..=255.
    fade: u32,
    enabled: bool,
    dpi: u32,
}

impl Control {
    fn draw_button(&self, canvas: &mut Canvas, p: &Palette) {
        let (fill, color) =
            if self.enabled { (mix(p.accent, p.background, self.fade), p.on_accent) } else { (p.stroke, p.no_data()) };
        canvas.round_rect(self.rect, scale(4, self.dpi), fill);
        canvas.text_centered(&Font::body(self.dpi), color, self.rect, &self.text);
    }

    fn draw_checkbox(&self, canvas: &mut Canvas, p: &Palette, checked: bool) {
        let s = |dip| scale(dip, self.dpi);
        let side = s(18);
        let (left, top) = (self.rect.left, (self.rect.top + self.rect.bottom - side) / 2);
        let square = RECT { left, top, right: left + side, bottom: top + side };
        let accent = if self.enabled { p.accent } else { p.no_data() };
        if checked {
            canvas.round_rect(square, s(4), mix(accent, p.background, self.fade));
            draw_check(canvas, square, p.on_accent);
        } else {
            canvas.round_rect(square, s(4), p.no_data());
            canvas.round_rect(inset(square, s(1)), s(3), mix(p.surface, p.text, self.fade / 2));
        }
        let font = Font::body(self.dpi);
        let y = (self.rect.top + self.rect.bottom - canvas.measure(&font, &self.text).cy) / 2;
        canvas.text(&font, if self.enabled { p.text } else { p.no_data() }, square.right + s(8), y, &self.text);
    }
}

/// Позначка ✓ усередині квадрата.
fn draw_check(canvas: &mut Canvas, square: RECT, color: u32) {
    const POINTS: [(f32, f32); 3] = [(0.26, 0.52), (0.43, 0.69), (0.75, 0.34)];
    const HALF_WIDTH: f32 = 0.05;
    let side = (square.right - square.left) as f32;
    let on_line = |x: f32, y: f32| {
        let (x, y) = ((x - square.left as f32) / side, (y - square.top as f32) / side);
        POINTS.windows(2).any(|ends| {
            let ((x1, y1), (x2, y2)) = (ends[0], ends[1]);
            let (dx, dy) = (x2 - x1, y2 - y1);
            let t = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (x - x1 - t * dx).hypot(y - y1 - t * dy) <= HALF_WIDTH
        })
    };
    let width = canvas.width;
    let pixels = canvas.pixels();
    for y in square.top..square.bottom {
        for x in square.left..square.right {
            let pixel = &mut pixels[(y * width + x) as usize];
            *pixel = mix(*pixel, color, coverage(x, y, on_line));
        }
    }
}

fn inset(rect: RECT, by: i32) -> RECT {
    RECT { left: rect.left + by, top: rect.top + by, right: rect.right - by, bottom: rect.bottom - by }
}

/// Обробник повідомлень вікна.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => unsafe {
            let mut info = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut info);
            paint(hwnd, dc);
            let _ = EndPaint(hwnd, &info);
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_NOTIFY => {
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            if header.code == NM_CUSTOMDRAW {
                let draw = unsafe { &*(lparam.0 as *const NMCUSTOMDRAW) };
                // Відмова вже на попередньому етапі, CDDS_PREERASE, скасувала б і цей.
                if draw.dwDrawStage == CDDS_PREPAINT {
                    paint_control(draw);
                    return LRESULT(CDRF_SKIPDEFAULT as isize);
                }
            }
        }
        WM_COMMAND => match (wparam.0 & 0xFFFF) as i32 {
            ID_BUTTON if STAGE.get() == Stage::Ready => start(hwnd),
            ID_BUTTON | ID_CANCEL => {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            _ => {}
        },
        WM_APP_FINISHED => {
            let result = unsafe { Box::from_raw(lparam.0 as *mut InstallResult) };
            finish(hwnd, *result);
        }
        // Посеред встановлення вікно не закривається: це лічені секунди.
        WM_CLOSE if STAGE.get() == Stage::Working => {}
        DM_GETDEFID => return LRESULT(DC_HASDEFID << 16 | ID_BUTTON as isize),
        WM_DPICHANGED => {
            let rect = unsafe { &*(lparam.0 as *const RECT) };
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(hwnd, None, rect.left, rect.top, width, height, flags) };
            layout(hwnd);
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        WM_SETTINGCHANGE => {
            PALETTE.set(Palette::apps());
            apply_title_theme(hwnd);
            let _ = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}
