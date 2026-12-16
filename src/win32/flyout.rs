//! Спливаюча картка з графіком на сьогодні та завтра.
//!
//! Вікно існує лише доки картка відкрита, а растр і шрифти лише під час малювання,
//! тож закрита картка не займає ні пам'яті, ні об'єктів GDI.

use std::{cell::Cell, time};

use chrono::{Duration, NaiveDate, NaiveDateTime, Timelike};
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{TME_LEAVE, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};
use windows::core::{PCWSTR, w};

use super::{
    WM_APP_CARD_CLOSE, WM_APP_CARD_CLOSED, WM_APP_CARD_DEACTIVATED, WM_APP_CARD_REFRESH, WM_APP_CARD_SELECT,
    animation::{FRAME_MS, Fade},
    canvas::{Canvas, mix},
    theme::{Font, Palette, scale},
    track_mouse, with_card,
};
use crate::{
    model::{Day, Period, SLOT_MINUTES, SLOTS_PER_DAY, Schedule, Slot, State, period},
    text,
};

const CLASS: PCWSTR = w!("SvitloTrayCard");
/// Відступ картки від країв робочої області та панелі завдань.
const MARGIN: i32 = 12;
const PADDING: i32 = 16;
const SLOT_WIDTH: i32 = 7;
const BAR_HEIGHT: i32 = 18;
const OPEN_FADE: time::Duration = time::Duration::from_millis(170);
const BUTTON_FADE: time::Duration = time::Duration::from_millis(120);
/// Наскільки картка зсунута до панелі завдань на початку появи.
const SLIDE: i32 = 10;
const TIMER_FRAME: usize = 1;
const REFRESH: &str = "Оновити";
const SELECT: &str = "Регіон / Черга";

/// Усе, що показує картка.
#[derive(Clone, PartialEq)]
pub struct Model {
    pub title: String,
    pub state: State,
    pub status: String,
    pub detail: String,
    /// Київський час із точністю до хвилини.
    pub now: NaiveDateTime,
    pub schedule: Schedule,
    pub footer: String,
    pub fetching: bool,
    pub palette: Palette,
    pub dark: bool,
    /// DPI монітора, помножений на масштаб картки з налаштувань.
    pub dpi: u32,
}

impl Model {
    /// Дата сьогоднішньої або завтрашньої доби.
    fn date(&self, tomorrow: bool) -> NaiveDate {
        self.now.date() + Duration::days(tomorrow.into())
    }

    /// Графік доби, якщо його опубліковано.
    fn day(&self, tomorrow: bool) -> Option<&Day> {
        self.schedule.get(&self.date(tomorrow))
    }
}

/// Елемент картки під курсором.
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    /// Точка на шкалі: відстань від її початку в пікселях.
    Bar {
        tomorrow: bool,
        offset: i32,
    },
    Refresh,
    Select,
}

/// Розташування однієї доби: шкала або заглушка займає `bar`.
struct Section {
    tomorrow: bool,
    label_y: i32,
    bar: RECT,
}

/// Розміри картки та положення її елементів у пікселях.
struct Layout {
    size: SIZE,
    banner: Option<RECT>,
    sections: [Section; 2],
    divider_y: i32,
    refresh: RECT,
    select: RECT,
}

/// Відкрита картка; вікно знищується разом зі значенням.
pub struct Flyout {
    pub hwnd: HWND,
    /// Закріплена картка має фокус і закривається, коли втрачає його;
    /// незакріплена (від наведення) закривається, коли курсор відійшов.
    pub pinned: bool,
    taskbar: HWND,
    anchor_x: i32,
    model: Model,
    layout: Layout,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    tracking: bool,
    /// Скільки перевірок поспіль курсор був поза карткою.
    away: u32,
    /// 0 — сховано, 1 — повністю відкрито.
    visible: Fade,
    closing: bool,
    /// Підсвічування кнопок «Оновити» та «Регіон / Черга».
    buttons: [Fade; 2],
    /// Кінцеве положення вікна.
    origin: POINT,
    /// Напрямок до панелі завдань: 1 — вниз, -1 — вгору.
    slide: i32,
    /// З якою яскравістю кнопки намальовано востаннє.
    painted: Cell<[f32; 2]>,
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

impl Flyout {
    /// Відкриває картку біля `anchor_x` (екранна координата) над панеллю завдань.
    pub fn open(main: HWND, taskbar: HWND, anchor_x: i32, model: Model, pinned: bool) -> Option<Self> {
        let layout = Layout::new(&model)?;
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None).ok()?.into();
            let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED;
            let title = w!("SvitloTray");
            CreateWindowExW(style, CLASS, title, WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None).ok()?
        };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, main.0 as isize) };
        let mut card = Self {
            hwnd,
            pinned: false,
            taskbar,
            anchor_x,
            model,
            layout,
            hover: None,
            pressed: None,
            tracking: false,
            away: 0,
            visible: Fade::new(0.0),
            closing: false,
            buttons: [Fade::new(0.0), Fade::new(0.0)],
            origin: POINT::default(),
            slide: 1,
            painted: Cell::new([0.0; 2]),
        };
        card.apply_frame();
        card.place();
        card.apply_alpha();
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        if pinned {
            card.pin();
        }
        Some(card)
    }

    /// Закріплює картку та передає їй фокус.
    pub fn pin(&mut self) {
        self.pinned = true;
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
    }

    /// Починає згасання. Коли воно завершиться, головне вікно отримає WM_APP_CARD_CLOSED.
    pub fn close(&mut self) {
        self.closing = true;
        self.visible.go(0.0, OPEN_FADE);
        self.animate();
    }

    /// Повертає картку, яка ще не встигла згаснути.
    pub fn reopen(&mut self) {
        self.pinned = false;
        self.away = 0;
        self.closing = false;
        self.reveal();
    }

    /// Починає появу. Для нової картки це робить перше малювання: доти показувати нічого,
    /// а відлік часу вже з'їв би початок анімації.
    fn reveal(&mut self) {
        if !self.closing && self.visible.target() == 0.0 {
            self.visible.go(1.0, OPEN_FADE);
            self.animate();
        }
    }

    /// Чи триває анімація закриття.
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// Запускає таймер кадрів.
    fn animate(&self) {
        unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, FRAME_MS, None) };
    }

    /// Черговий кадр; повертає `true`, коли картка згасла. Після останнього кадру таймер
    /// зупиняється, тож відкрита нерухома картка процесор не займає.
    fn step(&mut self) -> bool {
        // Спершу перевірка, потім малювання: останній кадр завжди показує кінцевий стан.
        let moving = self.visible.running();
        let blending = self.buttons.iter().any(Fade::running);
        if !moving && !blending {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_FRAME) };
        }
        self.apply_alpha();
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = unsafe { SetWindowPos(self.hwnd, None, self.origin.x, self.current_y(), 0, 0, flags) };
        // Вміст змінюють лише кнопки; зсув і прозорість накладає DWM без перемальовування.
        if self.blended() != self.painted.get() {
            self.invalidate();
        }
        !moving && self.is_closing()
    }

    /// Поточна яскравість підсвічування кнопок.
    fn blended(&self) -> [f32; 2] {
        [self.buttons[0].value(), self.buttons[1].value()]
    }

    /// Вертикальне положення вікна на цьому кадрі.
    fn current_y(&self) -> i32 {
        let hidden = scale(SLIDE, self.model.dpi) as f32 * (1.0 - self.visible.value());
        self.origin.y + self.slide * hidden.round() as i32
    }

    /// Накладає прозорість цього кадру.
    ///
    /// Стиль WS_EX_LAYERED лишається й на відкритій картці: без нього DWM скинув би вміст
    /// вікна, і воно блимнуло б, а непрозоре багатошарове вікно нічого не коштує.
    fn apply_alpha(&self) {
        let alpha = (self.visible.value() * 255.0).round() as u8;
        let _ = unsafe { SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA) };
    }

    /// Показує нові дані; якщо нічого не змінилося, не робить нічого.
    pub fn update(&mut self, model: Model) {
        if self.model == model {
            return;
        }
        let Some(layout) = Layout::new(&model) else { return };
        let reframe = self.model.dark != model.dark;
        (self.model, self.layout) = (model, layout);
        if reframe {
            self.apply_frame();
        }
        self.place();
        self.invalidate();
    }

    /// Екранна точка, біля якої відкривається меню вибору.
    pub fn select_anchor(&self) -> POINT {
        let mut at = POINT { x: self.layout.select.left, y: self.layout.select.top };
        let _ = unsafe { ClientToScreen(self.hwnd, &mut at) };
        at
    }

    /// Чи відійшов курсор від картки та віджета (`widget`) настільки, що її час закрити.
    /// Викликається періодично; дві поспіль перевірки дають час перейти між ними.
    pub fn cursor_left(&mut self, widget: Option<RECT>) -> bool {
        let (mut at, mut card) = (POINT::default(), RECT::default());
        unsafe {
            if GetCursorPos(&mut at).is_err() || GetWindowRect(self.hwnd, &mut card).is_err() {
                return false;
            }
            // Разом із проміжком між карткою та панеллю завдань.
            let gap = scale(MARGIN, self.model.dpi);
            let _ = InflateRect(&mut card, gap, gap);
        }
        let near = contains(&card, at.x, at.y) || widget.is_some_and(|w| contains(&w, at.x, at.y));
        self.away = if near { 0 } else { self.away + 1 };
        self.away >= 2
    }

    /// Заокруглені кути й тінь Windows 11; старіші версії ці атрибути просто відхиляють.
    fn apply_frame(&self) {
        let set = |attribute, value: i32| unsafe {
            let size = size_of::<i32>() as u32;
            let _ = DwmSetWindowAttribute(self.hwnd, attribute, (&raw const value).cast(), size);
        };
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, self.model.dark.into());
    }

    /// Обчислює місце картки біля панелі завдань і ставить туди вікно.
    fn place(&mut self) {
        let SIZE { cx, cy } = self.layout.size;
        let margin = scale(MARGIN, self.model.dpi);
        let (mut work, mut bar) = (RECT::default(), RECT::default());
        unsafe {
            let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
            let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut work).cast()), flags);
            let _ = GetWindowRect(self.taskbar, &mut bar);
        }
        // Панель з автоприховуванням не зменшує робочої області, тому враховуємо і її саму.
        let horizontal = bar.right - bar.left > bar.bottom - bar.top;
        let on_top = horizontal && bar.top <= work.top;
        let y = if on_top {
            work.top.max(bar.bottom) + margin
        } else {
            let bottom = if horizontal { work.bottom.min(bar.top) } else { work.bottom };
            bottom - margin - cy
        };
        let x = (self.anchor_x - cx / 2).min(work.right - margin - cx).max(work.left + margin);
        self.origin = POINT { x, y };
        self.slide = if on_top { -1 } else { 1 };
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        let _ = unsafe { SetWindowPos(self.hwnd, None, x, self.current_y(), cx, cy, flags) };
    }

    /// Просить Windows перемалювати картку.
    fn invalidate(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    /// Що розташовано в точці (x, y) вікна.
    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        if self.is_closing() {
            return None;
        }
        if contains(&self.layout.refresh, x, y) {
            return (!self.model.fetching).then_some(Hit::Refresh);
        }
        if contains(&self.layout.select, x, y) {
            return Some(Hit::Select);
        }
        // Шкала тонка, тож курсор ловиться і трохи вище та нижче від неї.
        let reach = scale(6, self.model.dpi);
        self.layout.sections.iter().find_map(|s| {
            let area = RECT { top: s.bar.top - reach, bottom: s.bar.bottom + reach, ..s.bar };
            let inside = contains(&area, x, y) && self.model.day(s.tomorrow).is_some();
            inside.then(|| Hit::Bar { tomorrow: s.tomorrow, offset: x - s.bar.left })
        })
    }

    /// Запам'ятовує елемент під курсором і підсвічує кнопки.
    fn set_hover(&mut self, hover: Option<Hit>) {
        if self.hover != hover {
            self.hover = hover;
            for (fade, button) in self.buttons.iter_mut().zip([Hit::Refresh, Hit::Select]) {
                fade.go(if hover == Some(button) { 1.0 } else { 0.0 }, BUTTON_FADE);
            }
            if self.buttons.iter().any(Fade::running) {
                self.animate();
            }
            self.invalidate();
        }
    }

    /// Малює картку в пам'яті та копіює її у вікно за один раз, щоб вона не блимала.
    fn paint(&self, target: HDC) {
        self.painted.set(self.blended());
        let Some(mut canvas) = Canvas::new(self.layout.size.cx, self.layout.size.cy) else { return };
        self.draw(&mut canvas);
        let _ = unsafe { BitBlt(target, 0, 0, canvas.width, canvas.height, Some(canvas.dc), 0, 0, SRCCOPY) };
    }

    /// Малює картку цілком.
    fn draw(&self, canvas: &mut Canvas) {
        canvas.pixels().fill(self.model.palette.background);
        self.draw_header(canvas);
        if let Some(banner) = self.layout.banner {
            self.draw_banner(canvas, banner);
        }
        for section in &self.layout.sections {
            self.draw_section(canvas, section);
        }
        self.draw_footer(canvas);
    }

    /// Черга, поточний стан і наступна зміна.
    fn draw_header(&self, canvas: &mut Canvas) {
        let (m, p) = (&self.model, &self.model.palette);
        let s = |dip| scale(dip, m.dpi);
        let left = s(PADDING);
        let body = Font::body(m.dpi);
        canvas.text(&body, p.secondary, left, s(14), &m.title);
        let dot = RECT { left, top: s(42), right: left + s(10), bottom: s(52) };
        canvas.round_rect(dot, s(5), p.state(m.state));
        canvas.text(&Font::title(m.dpi), p.text, left + s(18), s(33), &m.status);
        canvas.text(&body, p.text, left, s(64), &m.detail);
    }

    /// Застереження під час екстрених відключень.
    fn draw_banner(&self, canvas: &mut Canvas, banner: RECT) {
        let (m, p) = (&self.model, &self.model.palette);
        let s = |dip| scale(dip, m.dpi);
        let accent = p.state(State::Emergency);
        canvas.round_rect(banner, s(6), mix(p.background, accent, 56));
        let stripe = RECT { right: banner.left + s(4), ..banner };
        canvas.round_rect(stripe, s(2), accent);
        let note = "Графік може не діяти, його наведено довідково";
        canvas.text_centered(&Font::strong(m.dpi), p.text, banner, note);
    }

    /// Одна доба: заголовок і шкала, а якщо графіка немає, заглушка.
    fn draw_section(&self, canvas: &mut Canvas, section: &Section) {
        let (m, p) = (&self.model, &self.model.palette);
        let name = if section.tomorrow { "Завтра" } else { "Сьогодні" };
        let label = format!("{name}, {}", text::date(m.date(section.tomorrow)));
        canvas.text(&Font::strong(m.dpi), p.text, section.bar.left, section.label_y, &label);
        if let Some(day) = m.day(section.tomorrow) {
            self.draw_day(canvas, section, day);
            return;
        }
        let note = if section.tomorrow {
            "Графік на завтра ще не опубліковано"
        } else {
            "Немає графіка на сьогодні"
        };
        canvas.round_rect(section.bar, scale(6, m.dpi), p.surface);
        canvas.text_centered(&Font::body(m.dpi), p.secondary, section.bar, note);
    }

    /// Час завантаження та кнопки.
    fn draw_footer(&self, canvas: &mut Canvas) {
        let (m, l) = (&self.model, &self.layout);
        let p = &m.palette;
        let s = |dip| scale(dip, m.dpi);
        let body = Font::body(m.dpi);
        let divider = RECT { left: 0, top: l.divider_y, right: canvas.width, bottom: l.divider_y + s(1) };
        canvas.round_rect(divider, 0, p.stroke);
        let text_y = (l.refresh.top + l.refresh.bottom - canvas.measure(&body, &m.footer).cy) / 2;
        canvas.text(&body, p.secondary, s(PADDING), text_y, &m.footer);

        let [refresh_light, select_light] = self.painted.get();
        self.draw_button(canvas, l.refresh, REFRESH, !m.fetching, refresh_light);
        self.draw_button(canvas, l.select, SELECT, true, select_light);
    }

    /// Кнопка; `light` — яскравість підсвічування від 0 до 1.
    fn draw_button(&self, canvas: &mut Canvas, rect: RECT, label: &str, enabled: bool, light: f32) {
        let (m, p) = (&self.model, &self.model.palette);
        let s = |dip| scale(dip, m.dpi);
        canvas.round_rect(rect, s(4), p.stroke);
        let inner =
            RECT { left: rect.left + s(1), top: rect.top + s(1), right: rect.right - s(1), bottom: rect.bottom - s(1) };
        canvas.round_rect(inner, s(3), mix(p.surface, p.text, (24.0 * light).round() as u32));
        let color = if enabled { p.text } else { p.no_data() };
        canvas.text_centered(&Font::body(m.dpi), color, rect, label);
    }

    /// Шкала доби з годинами, рискою поточного часу та рядком під нею.
    fn draw_day(&self, canvas: &mut Canvas, section: &Section, day: &Day) {
        let (m, bar) = (&self.model, section.bar);
        let p = &m.palette;
        let s = |dip| scale(dip, m.dpi);
        let hovered = self.hovered_period(section);

        self.draw_bar(canvas, section, day, hovered.as_ref().map(|(_, period)| period));
        self.draw_hours(canvas, bar);
        if !section.tomorrow {
            self.draw_now(canvas, bar);
        }

        let (info, color) = match hovered {
            Some((offset, found)) => {
                let x = bar.left + offset;
                let line = RECT { left: x, top: bar.top - s(4), right: x + s(1), bottom: bar.bottom + s(4) };
                canvas.round_rect(line, 0, p.text);
                let minute = offset * 24 * 60 / (bar.right - bar.left);
                let about = text::period(&found, m.date(section.tomorrow));
                (format!("{:02}:{:02} • {about}", minute / 60, minute % 60), p.text)
            }
            None => (text::outage_total(day), p.secondary),
        };
        canvas.text(&Font::body(m.dpi), color, bar.left, bar.bottom + s(21), &info);
    }

    /// Відступ курсора від початку шкали та період під ним.
    fn hovered_period(&self, section: &Section) -> Option<(i32, Period)> {
        let m = &self.model;
        match self.hover {
            Some(Hit::Bar { tomorrow, offset }) if tomorrow == section.tomorrow => {
                let slot = offset / scale(SLOT_WIDTH, m.dpi);
                Some((offset, period(&m.schedule, m.date(tomorrow), slot as usize)))
            }
            _ => None,
        }
    }

    /// Суцільна капсула: колір змінюється лише на межах періодів. Період `lit` підсвічено.
    fn draw_bar(&self, canvas: &mut Canvas, section: &Section, day: &Day, lit: Option<&Period>) {
        let (m, bar) = (&self.model, section.bar);
        let p = &m.palette;
        let midnight = m.date(section.tomorrow).and_time(Default::default());
        let slot_color = |(i, slot): (usize, &Slot)| {
            let base = match slot {
                Slot::On => p.state(State::On),
                Slot::Off => p.state(State::Off),
                Slot::Unknown => p.stroke,
            };
            let at = midnight + Duration::minutes(i as i64 * SLOT_MINUTES);
            let is_lit = lit.is_some_and(|period| (period.start..period.end).contains(&at));
            if is_lit { mix(base, p.text, 50) } else { base }
        };
        let colors: Vec<u32> = day.iter().enumerate().map(slot_color).collect();
        let slot_width = scale(SLOT_WIDTH, m.dpi);
        let radius = scale(BAR_HEIGHT, m.dpi) / 2;
        canvas.round_rect_with(bar, radius, |x| colors[((x - bar.left) / slot_width) as usize]);
    }

    /// Підписи годин під шкалою, кожні три години.
    fn draw_hours(&self, canvas: &mut Canvas, bar: RECT) {
        let m = &self.model;
        let font = Font::small(m.dpi);
        for hour in (0..=24).step_by(3) {
            let label = format!("{hour:02}");
            let width = canvas.measure(&font, &label).cx;
            let center = bar.left + hour * 2 * scale(SLOT_WIDTH, m.dpi);
            let x = (center - width / 2).clamp(bar.left, bar.right - width);
            canvas.text(&font, m.palette.secondary, x, bar.bottom + scale(5, m.dpi), &label);
        }
    }

    /// Риска поточного часу.
    fn draw_now(&self, canvas: &mut Canvas, bar: RECT) {
        let (m, p) = (&self.model, &self.model.palette);
        let s = |dip| scale(dip, m.dpi);
        let minutes = (m.now.hour() * 60 + m.now.minute()) as i32;
        let x = bar.left + minutes * (bar.right - bar.left) / (24 * 60);
        let marker = RECT { left: x - s(1), top: bar.top - s(5), right: x + s(1), bottom: bar.bottom + s(5) };
        // Облямівка кольору тла відділяє риску від шкали.
        let outline = RECT { left: marker.left - s(1), right: marker.right + s(1), ..marker };
        canvas.round_rect(outline, 0, p.background);
        canvas.round_rect(marker, s(1), p.text);
    }
}

impl Drop for Flyout {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

impl Layout {
    /// Розкладає елементи згори вниз; ширину кнопок визначає текст.
    fn new(model: &Model) -> Option<Self> {
        let s = |dip| scale(dip, model.dpi);
        let left = s(PADDING);
        let right = left + s(SLOT_WIDTH) * SLOTS_PER_DAY as i32;
        let mut y = s(90);

        let banner = (model.state == State::Emergency).then(|| {
            let rect = RECT { left, top: y, right, bottom: y + s(32) };
            y += s(42);
            rect
        });
        let sections = [false, true].map(|tomorrow| {
            let label_y = y;
            let top = y + s(24);
            // Під шкалою ще години та рядок із періодом, під заглушкою нічого.
            let (height, below) = if model.day(tomorrow).is_some() { (BAR_HEIGHT, 46) } else { (34, 14) };
            y = top + s(height) + s(below);
            Section { tomorrow, label_y, bar: RECT { left, top, right, bottom: top + s(height) } }
        });

        let divider_y = y;
        let (top, bottom) = (y + s(11), y + s(39));
        let canvas = Canvas::new(1, 1)?;
        let font = Font::body(model.dpi);
        let button = |right: i32, label| {
            let width = canvas.measure(&font, label).cx + s(20);
            RECT { left: right - width, top, right, bottom }
        };
        let select = button(right, SELECT);
        let refresh = button(select.left - s(6), REFRESH);
        let size = SIZE { cx: right + left, cy: bottom + s(10) };
        Some(Self { size, banner, sections, divider_y, refresh, select })
    }
}

fn contains(rect: &RECT, x: i32, y: i32) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

/// Обробник повідомлень вікна картки.
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let post = |msg| unsafe {
        let main = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as _);
        let _ = PostMessageW(Some(main), msg, WPARAM(hwnd.0 as usize), LPARAM(0));
    };
    let (x, y) = (i32::from(lparam.0 as i16), i32::from((lparam.0 >> 16) as i16));
    match msg {
        WM_PAINT => unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            with_card(|card| {
                card.paint(dc);
                card.reveal();
            });
            let _ = EndPaint(hwnd, &paint);
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER if wparam.0 == TIMER_FRAME => {
            if with_card(Flyout::step) == Some(true) {
                post(WM_APP_CARD_CLOSED);
            }
        }
        WM_MOUSEMOVE => {
            with_card(|card| {
                if !card.tracking {
                    card.tracking = track_mouse(hwnd, TME_LEAVE);
                }
                card.set_hover(card.hit(x, y));
            });
        }
        WM_MOUSELEAVE => {
            with_card(|card| {
                card.tracking = false;
                card.set_hover(None);
            });
        }
        WM_LBUTTONDOWN => {
            with_card(|card| {
                card.pinned |= !card.is_closing();
                card.pressed = card.hit(x, y);
            });
        }
        WM_LBUTTONUP => {
            let clicked = with_card(|card| card.pressed.take().filter(|p| card.hit(x, y) == Some(*p)));
            match clicked.flatten() {
                Some(Hit::Refresh) => post(WM_APP_CARD_REFRESH),
                Some(Hit::Select) => post(WM_APP_CARD_SELECT),
                _ => {}
            }
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => post(WM_APP_CARD_CLOSE),
        // Надсилається напряму, можливо посеред роботи зі станом, тому лише ставимо в чергу.
        WM_ACTIVATE if wparam.0 as u32 & 0xFFFF == WA_INACTIVE => post(WM_APP_CARD_DEACTIVATED),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}
