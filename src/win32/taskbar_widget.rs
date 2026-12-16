//! Компактний статус на панелі завдань, ліворуч від системного трею.
//!
//! Віджет є дочірнім вікном самої панелі, тому переміщується і ховається разом із нею:
//! повноекранна гра чи відео перекриває панель, а отже, і віджет.

use std::{cell::Cell, time::Duration};

use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE},
        Input::KeyboardAndMouse::{TME_CANCEL, TME_HOVER, TME_LEAVE},
        WindowsAndMessaging::*,
    },
};
use windows::core::{PCWSTR, w};

use super::{
    WM_APP_WIDGET_CLICK, WM_APP_WIDGET_HOVER, WM_APP_WIDGET_MENU,
    animation::{FRAME_MS, Fade},
    canvas::{Canvas, coverage, mix, round_rect_coverage},
    theme::{Font, Palette, is_small_taskbar, scale},
    track_mouse, with_widget,
};
use crate::model::State;

const CLASS: PCWSTR = w!("SvitloTrayWidget");
const HOVER_FADE: Duration = Duration::from_millis(120);
const TIMER_FRAME: usize = 1;

thread_local! {
    /// Чи вже замовлено WM_MOUSEHOVER і WM_MOUSELEAVE для поточного наведення.
    static TRACKING: Cell<bool> = const { Cell::new(false) };
}

/// Усе, від чого залежить зображення віджета.
#[derive(Clone, PartialEq)]
pub struct Look {
    pub state: State,
    pub text: String,
    pub palette: Palette,
    pub dpi: u32,
}

/// Вікно віджета; знищується разом зі значенням.
pub struct Widget {
    hwnd: HWND,
    /// Намальоване зараз: вигляд, висота панелі та отримана ширина.
    drawn: Option<(Look, i32, i32)>,
    /// Ліва межа в координатах панелі; `None`, поки віджет приховано.
    left: Option<i32>,
    /// Видимість підкладки під курсором, 0..1.
    hover: Fade,
}

impl Default for Widget {
    fn default() -> Self {
        Self { hwnd: HWND::default(), drawn: None, left: None, hover: Fade::new(0.0) }
    }
}

/// Реєструє клас вікна; викликається один раз під час запуску.
pub fn register_class() {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
    }
}

impl Widget {
    /// Приводить віджет у відповідність до стану та положення панелі. Якщо нічого
    /// не змінилося, лише читає координати двох вікон.
    pub fn sync(&mut self, main: HWND, taskbar: HWND, look: Look) {
        let Some((bar, tray_left)) = locate(taskbar) else {
            self.hide();
            return;
        };
        // Після перезапуску Explorer вікно знищується разом зі старою панеллю.
        if !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            *self = Self::default();
            let Some(hwnd) = create(main, taskbar) else { return };
            self.hwnd = hwnd;
        }

        let height = bar.bottom - bar.top;
        let width = match &self.drawn {
            Some((drawn, h, width)) if *drawn == look && *h == height => *width,
            _ => {
                let Some(width) = draw(self.hwnd, &look, height, self.hover.value()) else { return };
                self.drawn = Some((look, height, width));
                width
            }
        };
        let left = tray_left - bar.left - width;
        if self.left != Some(left) {
            let flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW;
            if unsafe { SetWindowPos(self.hwnd, Some(HWND_TOP), left, 0, 0, 0, flags) }.is_ok() {
                self.left = Some(left);
            }
        }
    }

    /// Плавно показує або прибирає підкладку.
    fn set_hovered(&mut self, hovered: bool) {
        let target = if hovered { 1.0 } else { 0.0 };
        if self.hover.target() != target {
            self.hover.go(target, HOVER_FADE);
            unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, FRAME_MS, None) };
        }
    }

    /// Черговий кадр підкладки; після останнього таймер зупиняється.
    fn step(&mut self) {
        if !self.hover.running() {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_FRAME) };
        }
        if let Some((look, height, _)) = &self.drawn {
            draw(self.hwnd, look, *height, self.hover.value());
        }
    }

    /// Екранні координати видимого віджета.
    pub fn rect(&self) -> Option<RECT> {
        let mut rect = RECT::default();
        self.left?;
        unsafe { GetWindowRect(self.hwnd, &mut rect) }.ok()?;
        Some(rect)
    }

    /// Ховає віджет, поки для нього немає місця.
    fn hide(&mut self) {
        if self.left.take().is_some() {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

impl Drop for Widget {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

/// Прямокутник панелі та ліва межа трею. `None`, якщо панелі немає або вона вертикальна
/// (Windows 10) і завузька для тексту.
fn locate(taskbar: HWND) -> Option<(RECT, i32)> {
    let (mut bar, mut tray) = (RECT::default(), RECT::default());
    unsafe {
        GetWindowRect(taskbar, &mut bar).ok()?;
        let notify = FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), None).ok()?;
        GetWindowRect(notify, &mut tray).ok()?;
    }
    let (width, height) = (bar.right - bar.left, bar.bottom - bar.top);
    (height > 0 && width > height).then_some((bar, tray.left))
}

/// Створює вікно віджета всередині панелі завдань.
fn create(main: HWND, taskbar: HWND) -> Option<HWND> {
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("SvitloTray"),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(taskbar),
            None,
            Some(GetModuleHandleW(None).ok()?.into()),
            None,
        )
        .ok()?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, main.0 as isize);
        Some(hwnd)
    }
}

/// Малює кольорову крапку з текстом і підкладку видимістю `hover`; повертає ширину віджета.
fn draw(hwnd: HWND, look: &Look, height: i32, hover: f32) -> Option<i32> {
    let s = |dip| scale(dip, look.dpi);
    let dot = if is_small_taskbar(height, look.dpi) { s(6) } else { s(8) };
    let pad = s(8);
    let text_x = pad + dot + s(6);

    let font = Font::widget(look.dpi);
    let probe = Canvas::new(1, 1)?;
    let metrics = probe.metrics(&font);
    // Правий відступ відділяє текст від стрілки прихованих іконок.
    let width = text_x + probe.measure(&font, &look.text).cx + s(10);

    // Windows центрує в панелі великі літери й цифри годинника, а не весь рядок із виносними
    // елементами. У Segoe UI висота великих літер 0,7 кегля, малих 0,5.
    let em = metrics.tmHeight - metrics.tmInternalLeading;
    let cap_height = (em * 7 + 5) / 10;
    let baseline = (height + cap_height) / 2;
    let x_height = (em + 1) / 2;

    let mut canvas = Canvas::new(width, height)?;
    // GDI не пише альфа-канал, тож білий текст на чорному тлі слугує маскою покриття.
    canvas.text(&font, 0xFFFFFF, text_x, baseline - metrics.tmAscent, &look.text);

    let radius = dot as f32 / 2.0;
    let (cx, cy) = (pad as f32 + radius, baseline as f32 - x_height as f32 / 2.0);
    let accent = look.palette.state(look.state);
    let inset = if is_small_taskbar(height, look.dpi) { s(2) } else { s(4) };
    let plate = RECT { left: 0, top: inset, right: width - s(2), bottom: height - inset };
    let plate_alpha = (look.palette.plate_alpha as f32 * hover).round() as u32;
    for (i, pixel) in canvas.pixels().iter_mut().enumerate() {
        let (x, y) = (i as i32 % width, i as i32 / width);
        let (color, alpha) = if x < text_x {
            (accent, coverage(x, y, |px, py| (px - cx).hypot(py - cy) <= radius))
        } else {
            (look.palette.text, *pixel & 0xFF)
        };
        // Підкладка лишається видимою там, де її не закриває вміст. UpdateLayeredWindow очікує
        // кольори, уже помножені на альфу, тож шари просто додаються.
        let under = match plate_alpha {
            0 => 0,
            a => a * round_rect_coverage(&plate, s(4), x, y) / 255 * (255 - alpha) / 255,
        };
        // Альфа 1 непомітна, але не дає клацанням проходити крізь прозорі ділянки.
        let total = (alpha + under).max(1);
        *pixel = total << 24 | (mix(0, color, alpha) + mix(0, look.palette.plate, under));
    }

    present(hwnd, &canvas).ok()?;
    Some(width)
}

/// Передає растр вікну разом із прозорістю кожного пікселя.
fn present(hwnd: HWND, canvas: &Canvas) -> windows::core::Result<()> {
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let size = SIZE { cx: canvas.width, cy: canvas.height };
    let origin = POINT::default();
    let (dc, key) = (Some(canvas.dc), COLORREF(0));
    unsafe { UpdateLayeredWindow(hwnd, None, None, Some(&size), dc, Some(&origin), key, Some(&blend), ULW_ALPHA) }
}

/// Обробник повідомлень вікна віджета.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let post = |msg| unsafe {
        let main = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as _);
        let _ = PostMessageW(Some(main), msg, WPARAM(0), LPARAM(0));
    };
    match msg {
        WM_MOUSEMOVE => {
            if !TRACKING.get() {
                TRACKING.set(track_mouse(hwnd, TME_HOVER | TME_LEAVE));
                with_widget(|widget| widget.set_hovered(true));
            }
        }
        WM_TIMER if wparam.0 == TIMER_FRAME => {
            with_widget(Widget::step);
        }
        // Одне наведення відкриває картку один раз: відстеження поновиться, коли курсор вийде.
        WM_MOUSEHOVER => post(WM_APP_WIDGET_HOVER),
        WM_MOUSELEAVE => {
            TRACKING.set(false);
            with_widget(|widget| widget.set_hovered(false));
        }
        // Надсилається напряму під час знищення, коли стан може бути позичено.
        WM_DESTROY => TRACKING.set(false),
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            track_mouse(hwnd, TME_CANCEL | TME_HOVER);
        }
        WM_LBUTTONUP => post(WM_APP_WIDGET_CLICK),
        WM_RBUTTONUP => post(WM_APP_WIDGET_MENU),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}
