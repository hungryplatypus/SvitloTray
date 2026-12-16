//! Тема Windows: кольори, шрифт та темний режим меню.

use std::sync::OnceLock;

use windows::Win32::{
    Foundation::ERROR_SUCCESS,
    Graphics::Gdi::*,
    System::{
        LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    },
};
use windows::core::{PCSTR, PCWSTR, w};

use crate::model::State;

/// Кольори у форматі 0xRRGGBB.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub text: u32,
    /// Головна кнопка та ввімкнена галочка.
    pub accent: u32,
    /// Символ або текст поверх кольорового елемента.
    pub on_accent: u32,
    pub secondary: u32,
    pub background: u32,
    /// Кнопки та заглушки.
    pub surface: u32,
    /// Розділювачі, рамки та слоти без даних.
    pub stroke: u32,
    /// Підкладка віджета під курсором: колір та альфа, як у кнопок панелі завдань.
    pub plate: u32,
    pub plate_alpha: u32,
    on: u32,
    off: u32,
    emergency: u32,
    no_data: u32,
}

const DARK: Palette = Palette {
    text: 0xFFFFFF,
    accent: 0x60CDFF,
    on_accent: 0x1B1B1B,
    secondary: 0xC5C5C5,
    background: 0x2B2B2B,
    surface: 0x373737,
    stroke: 0x484848,
    plate: 0xFFFFFF,
    plate_alpha: 22,
    on: 0x6CCB5F,
    off: 0xFF6B6B,
    emergency: 0xFFA726,
    no_data: 0x9E9E9E,
};

const LIGHT: Palette = Palette {
    text: 0x1B1B1B,
    accent: 0x005FB8,
    on_accent: 0xFFFFFF,
    secondary: 0x5D5D5D,
    background: 0xF9F9F9,
    surface: 0xFFFFFF,
    stroke: 0xDCDCDC,
    plate: 0x000000,
    plate_alpha: 16,
    on: 0x0F7B0F,
    off: 0xC42B1C,
    emergency: 0xC75B00,
    no_data: 0x6E6E6E,
};

impl Palette {
    /// Палітра для панелі завдань. Її колір задає `SystemUsesLightTheme`, який у режимі
    /// «Власний» може відрізнятися від теми програм.
    pub fn taskbar() -> Self {
        let light = read_flag(w!("SystemUsesLightTheme")).unwrap_or_else(apps_use_light_theme);
        if light { LIGHT } else { DARK }
    }

    /// Палітра картки: вона належить програмі, тож слухається `AppsUseLightTheme`.
    pub fn apps() -> Self {
        if apps_use_light_theme() { LIGHT } else { DARK }
    }

    /// Чи це темна палітра.
    pub fn is_dark(&self) -> bool {
        *self == DARK
    }

    /// Приглушений колір: немає даних або кнопка недоступна.
    pub fn no_data(&self) -> u32 {
        self.no_data
    }

    /// Колір стану.
    pub fn state(&self, state: State) -> u32 {
        match state {
            State::On => self.on,
            State::Off => self.off,
            State::Emergency => self.emergency,
            State::NoData => self.no_data,
        }
    }
}

fn apps_use_light_theme() -> bool {
    read_flag(w!("AppsUseLightTheme")).unwrap_or(true)
}

fn read_flag(name: PCWSTR) -> Option<bool> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    read_dword(key, name).map(|value| value != 0)
}

fn read_dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let data = Some((&raw mut value).cast());
    let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, data, Some(&mut size)) };
    (result == ERROR_SUCCESS).then_some(value)
}

/// Чи маленька панель завдань (~32 px проти стандартних ~48 px за масштабу 100%).
///
/// Вирішує справжня висота: `TaskbarSi` є не в кожній збірці Windows 11, тож він
/// потрібен лише для нетипових проміжних висот.
pub fn is_small_taskbar(height: i32, dpi: u32) -> bool {
    match height * 96 / dpi as i32 {
        ..=36 => true,
        44.. => false,
        _ => {
            let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
            read_dword(key, w!("TaskbarSi")) == Some(0)
        }
    }
}

/// Фарбує контекстні меню за `AppsUseLightTheme`.
///
/// Документованого API для темних меню немає; ці експорти uxtheme доступні лише за номером
/// (Windows 10 1903+). Якщо їх немає, меню просто лишається світлим.
pub fn apply_menu_theme() {
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let export = |ordinal: usize| GetProcAddress(uxtheme, PCSTR(ordinal as *const u8));
        if let (Some(set_mode), Some(flush)) = (export(135), export(136)) {
            let set_mode: SetPreferredAppMode = std::mem::transmute(set_mode);
            let flush: FlushMenuThemes = std::mem::transmute(flush);
            set_mode(if apps_use_light_theme() { FORCE_LIGHT } else { FORCE_DARK });
            flush();
        }
    }
}

/// Переводить незалежні від DPI одиниці (1/96 дюйма) у пікселі.
pub fn scale(dip: i32, dpi: u32) -> i32 {
    (dip * dpi as i32 + 48) / 96
}

/// Шрифт Segoe UI Variable, а у Windows 10, де його немає, звичайний Segoe UI.
///
/// Для GDI кожне накреслення є окремою родиною з назвою до 31 символу; якщо просити
/// напівжирний через саму лише вагу, GDI підставляє інший шрифт.
pub struct Font(HFONT);

const TEXT: PCWSTR = w!("Segoe UI Variable Text");

impl Font {
    /// Текст віджета. Годинник та індикатор розкладки мають 12 px і на великій, і на маленькій
    /// панелі, тож кегль від її розміру не залежить. Згладжування у відтінках сірого,
    /// бо ClearType не поєднується з прозорістю.
    pub fn widget(dpi: u32) -> Self {
        Self::new(TEXT, 12, FW_NORMAL, ANTIALIASED_QUALITY, dpi)
    }

    /// Підписи годин на шкалі.
    pub fn small(dpi: u32) -> Self {
        Self::new(w!("Segoe UI Variable Small"), 10, FW_NORMAL, CLEARTYPE_QUALITY, dpi)
    }

    /// Основний текст картки.
    pub fn body(dpi: u32) -> Self {
        Self::new(TEXT, 12, FW_NORMAL, CLEARTYPE_QUALITY, dpi)
    }

    /// Заголовки діб і застереження.
    pub fn strong(dpi: u32) -> Self {
        Self::new(w!("Segoe UI Variable Text Semibold"), 12, FW_SEMIBOLD, CLEARTYPE_QUALITY, dpi)
    }

    /// Поточний стан угорі картки.
    pub fn title(dpi: u32) -> Self {
        Self::new(w!("Segoe UI Variable Display Semib"), 20, FW_SEMIBOLD, CLEARTYPE_QUALITY, dpi)
    }

    /// Дескриптор для викликів GDI.
    pub fn handle(&self) -> HFONT {
        self.0
    }

    fn new(variable: PCWSTR, size: i32, weight: FONT_WEIGHT, quality: FONT_QUALITY, dpi: u32) -> Self {
        static HAS_VARIABLE: OnceLock<bool> = OnceLock::new();
        let available = *HAS_VARIABLE.get_or_init(|| is_installed(TEXT));
        let face = if available { variable } else { w!("Segoe UI") };
        Self(create_font(face, -scale(size, dpi), weight, quality))
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

fn create_font(face: PCWSTR, height: i32, weight: FONT_WEIGHT, quality: FONT_QUALITY) -> HFONT {
    let (charset, out, clip) = (DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS);
    unsafe { CreateFontW(height, 0, 0, 0, weight.0 as i32, 0, 0, 0, charset, out, clip, quality, 0, face) }
}

/// GDI мовчки підміняє відсутній шрифт, тож перевіряємо, який саме вибрано.
fn is_installed(face: PCWSTR) -> bool {
    let font = Font(create_font(face, -12, FW_NORMAL, DEFAULT_QUALITY));
    let mut actual = [0u16; 32];
    unsafe {
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, font.0.into());
        GetTextFaceW(dc, Some(&mut actual));
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        actual.starts_with(face.as_wide())
    }
}
