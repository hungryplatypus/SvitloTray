//! Іконка в системному треї та її контекстне меню.

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Gdi::{CreateBitmap, DeleteObject},
    UI::{HiDpi::GetSystemMetricsForDpi, Shell::*, WindowsAndMessaging::*},
};
use windows::core::{HSTRING, PCWSTR, w};

use super::{
    WM_APP_TRAY,
    canvas::{Canvas, coverage, mix},
    theme::Palette,
};
use crate::{config::UI_SCALES, model::State};

const ICON_ID: u32 = 1;

/// Іконка в треї; зникає разом зі значенням.
pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    /// Що зараз намальовано на `icon`.
    drawn: Option<(State, Palette, i32)>,
    tip: String,
    added: bool,
}

impl Tray {
    /// Іконка з'явиться після першого [`Tray::update`].
    pub fn new(hwnd: HWND) -> Self {
        Self { hwnd, icon: HICON::default(), drawn: None, tip: String::new(), added: false }
    }

    /// Панель завдань створено заново: іконку треба зареєструвати ще раз. Windows повідомляє
    /// про це і під час зміни DPI, коли стара іконка ще існує і завадила б додати нову.
    pub fn reset(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        self.added = false;
    }

    /// Показує стан кольором іконки та підказкою `tip`; без змін не робить нічого.
    pub fn update(&mut self, state: State, palette: Palette, dpi: u32, tip: &str) {
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }.max(16);
        let wanted = Some((state, palette, size));
        if self.added && self.drawn == wanted && self.tip == tip {
            return;
        }
        let mut old = HICON::default();
        if self.drawn != wanted
            && let Some(icon) = draw_icon(size, palette.state(state), palette.on_accent)
        {
            old = std::mem::replace(&mut self.icon, icon);
            self.drawn = wanted;
        }
        self.tip = tip.into();

        let mut data = self.data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_APP_TRAY;
        data.hIcon = self.icon;
        let mut sz_tip = [0u16; 128];
        // Останній елемент лишається нульовим термінатором.
        for (to, from) in sz_tip[..127].iter_mut().zip(tip.encode_utf16()) {
            *to = from;
        }
        data.szTip = sz_tip;
        unsafe {
            if self.added {
                // Невдача означає, що іконки вже немає; її додасть наступне оновлення.
                self.added = Shell_NotifyIconW(NIM_MODIFY, &data).as_bool();
            } else if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                self.added = true;
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            if !old.is_invalid() {
                let _ = DestroyIcon(old);
            }
        }
    }

    /// Спільна частина всіх викликів `Shell_NotifyIconW`.
    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

/// Кольоровий круг із блискавкою.
fn draw_icon(size: i32, accent: u32, glyph: u32) -> Option<HICON> {
    const BOLT: [(f32, f32); 6] = [(0.58, 0.14), (0.27, 0.56), (0.47, 0.56), (0.42, 0.86), (0.73, 0.43), (0.53, 0.43)];
    let side = size as f32;
    let in_disc = |x: f32, y: f32| (x - side / 2.0).hypot(y - side / 2.0) <= side / 2.0;
    let in_bolt = |x: f32, y: f32| {
        let (x, y) = (x / side, y / side);
        let mut inside = false;
        for (i, &(x1, y1)) in BOLT.iter().enumerate() {
            let (x2, y2) = BOLT[(i + 1) % BOLT.len()];
            if (y1 > y) != (y2 > y) && x < (x2 - x1) * (y - y1) / (y2 - y1) + x1 {
                inside = !inside;
            }
        }
        inside
    };

    let mut canvas = Canvas::new(size, size)?;
    for (i, pixel) in canvas.pixels().iter_mut().enumerate() {
        let (x, y) = (i as i32 % size, i as i32 / size);
        *pixel = coverage(x, y, in_disc) << 24 | mix(accent, glyph, coverage(x, y, in_bolt));
    }
    unsafe {
        // Прозорість задає альфа-канал, тож маска порожня; її рядки вирівняні до 16 біт.
        let zeros = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
        let mask = CreateBitmap(size, size, 1, 1, Some(zeros.as_ptr().cast()));
        let info = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: canvas.bitmap, ..Default::default() };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Знімок даних для меню. Поки воно відкрите, графік може оновитися, тож меню
/// не посилається на спільний стан.
pub struct MenuModel {
    pub info: Vec<String>,
    pub fetching: bool,
    /// (ідентифікатор, назва)
    pub regions: Vec<(String, String)>,
    pub region: String,
    pub queues: Vec<String>,
    pub queue: String,
    pub widget: bool,
    pub scale: f64,
    pub autostart: bool,
}

/// Який набір пунктів показати.
#[derive(Clone, Copy, PartialEq)]
pub enum MenuKind {
    Full,
    /// Лише «Регіон» і «Черга», для кнопки на картці.
    Selection,
}

/// Вибір користувача в меню.
pub enum Action {
    Refresh,
    Region(String),
    Queue(String),
    ToggleWidget,
    Scale(f64),
    ToggleAutostart,
    Quit,
}

const ID_REFRESH: usize = 1;
const ID_WIDGET: usize = 2;
const ID_QUIT: usize = 3;
const ID_AUTOSTART: usize = 4;
const ID_SCALE: usize = 100;
const ID_REGION: usize = 1000;
const ID_QUEUE: usize = 2000;
/// У Києві 60 черг: довші за це списки діляться на вкладені групи. Стовпці (`MF_MENUBREAK`)
/// не підходять, бо з ними Windows малює меню без теми.
const QUEUES_PER_GROUP: usize = 20;

/// Показує меню і чекає на вибір. Усередині працює власний цикл повідомлень.
pub fn show_menu(hwnd: HWND, x: i32, y: i32, model: &MenuModel, kind: MenuKind) -> Option<Action> {
    let id = unsafe {
        let menu = build_menu(model, kind).ok()?;
        // Без активного вікна меню не закрилося б від клацання повз нього.
        let _ = SetForegroundWindow(hwnd);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
        let id = TrackPopupMenu(menu, flags, x, y, None, hwnd, None).0 as usize;
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu); // разом із підменю
        id
    };
    match id {
        ID_REFRESH => Some(Action::Refresh),
        ID_WIDGET => Some(Action::ToggleWidget),
        ID_QUIT => Some(Action::Quit),
        ID_AUTOSTART => Some(Action::ToggleAutostart),
        ID_QUEUE.. => model.queues.get(id - ID_QUEUE).cloned().map(Action::Queue),
        ID_REGION.. => model.regions.get(id - ID_REGION).map(|r| Action::Region(r.0.clone())),
        ID_SCALE.. => UI_SCALES.get(id - ID_SCALE).copied().map(Action::Scale),
        _ => None,
    }
}

fn checked(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_CHECKED } else { MF_UNCHECKED }
}

fn enabled(on: bool) -> MENU_ITEM_FLAGS {
    if on { MF_ENABLED } else { MF_GRAYED }
}

fn build_menu(model: &MenuModel, kind: MenuKind) -> windows::core::Result<HMENU> {
    let full = kind == MenuKind::Full;
    unsafe {
        let menu = CreatePopupMenu()?;
        if full {
            for line in &model.info {
                AppendMenuW(menu, MF_GRAYED, 0, &HSTRING::from(line))?;
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu, enabled(!model.fetching), ID_REFRESH, w!("Оновити зараз"))?;
        }
        let regions = MF_POPUP | enabled(!model.regions.is_empty());
        AppendMenuW(menu, regions, region_menu(model)?.0 as usize, w!("Регіон"))?;
        let queues = MF_POPUP | enabled(!model.queues.is_empty());
        AppendMenuW(menu, queues, queue_menu(model)?.0 as usize, w!("Черга"))?;
        if full {
            AppendMenuW(menu, checked(model.widget), ID_WIDGET, w!("Віджет на панелі завдань"))?;
            AppendMenuW(menu, MF_POPUP, scale_menu(model)?.0 as usize, w!("Масштаб картки"))?;
            AppendMenuW(menu, checked(model.autostart), ID_AUTOSTART, w!("Запускати разом із Windows"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?;
            AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Вихід"))?;
        }
        Ok(menu)
    }
}

/// Підменю «Регіон».
fn region_menu(model: &MenuModel) -> windows::core::Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        for (i, (id, name)) in model.regions.iter().enumerate() {
            AppendMenuW(menu, checked(*id == model.region), ID_REGION + i, &HSTRING::from(name))?;
        }
        Ok(menu)
    }
}

/// Підменю «Черга»; довгий перелік ділиться на групи.
fn queue_menu(model: &MenuModel) -> windows::core::Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        let grouped = model.queues.len() > QUEUES_PER_GROUP;
        for (g, group) in model.queues.chunks(QUEUES_PER_GROUP).enumerate() {
            let target = if grouped { CreatePopupMenu()? } else { menu };
            for (i, id) in group.iter().enumerate() {
                let command = ID_QUEUE + g * QUEUES_PER_GROUP + i;
                AppendMenuW(target, checked(*id == model.queue), command, &HSTRING::from(id))?;
            }
            if grouped {
                let title = HSTRING::from(format!("{} – {}", group[0], group[group.len() - 1]));
                let flags = MF_POPUP | checked(group.contains(&model.queue));
                AppendMenuW(menu, flags, target.0 as usize, &title)?;
            }
        }
        Ok(menu)
    }
}

/// Підменю «Масштаб картки».
fn scale_menu(model: &MenuModel) -> windows::core::Result<HMENU> {
    unsafe {
        let menu = CreatePopupMenu()?;
        for (i, scale) in UI_SCALES.into_iter().enumerate() {
            let label = HSTRING::from(format!("{:.0}%", scale * 100.0));
            AppendMenuW(menu, checked(scale == model.scale), ID_SCALE + i, &label)?;
        }
        Ok(menu)
    }
}
