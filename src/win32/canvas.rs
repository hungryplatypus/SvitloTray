//! 32-бітний растр у пам'яті, на якому малюються іконка, віджет і картка.

use windows::Win32::{
    Foundation::{COLORREF, RECT, SIZE},
    Graphics::Gdi::*,
};

use super::theme::Font;

/// Растр разом із контекстом GDI, у якому його вибрано.
pub struct Canvas {
    pub dc: HDC,
    pub bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub width: i32,
    pub height: i32,
}

impl Canvas {
    /// Чорний прозорий растр; `None`, якщо Windows не має ресурсів.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // рядки згори вниз
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let old = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            Some(Self { dc, bitmap, old, bits: bits.cast(), width, height })
        }
    }

    /// Пікселі 0xAARRGGBB, рядок за рядком.
    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }

    /// Згладжений прямокутник із заокругленими кутами поверх уже намальованого.
    pub fn round_rect(&mut self, rect: RECT, radius: i32, color: u32) {
        self.round_rect_with(rect, radius, |_| color);
    }

    /// Те саме, але колір кожного стовпця пікселів задає `color` за його координатою x.
    pub fn round_rect_with(&mut self, rect: RECT, radius: i32, color: impl Fn(i32) -> u32) {
        let width = self.width;
        let (left, right) = (rect.left.max(0), rect.right.min(width));
        let (top, bottom) = (rect.top.max(0), rect.bottom.min(self.height));
        let pixels = self.pixels();
        for x in left..right {
            let color = color(x);
            for y in top..bottom {
                let pixel = &mut pixels[(y * width + x) as usize];
                *pixel = mix(*pixel, color, round_rect_coverage(&rect, radius, x, y));
            }
        }
    }

    /// Розмір рядка в пікселях.
    pub fn measure(&self, font: &Font, text: &str) -> SIZE {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, font.handle().into());
            let _ = GetTextExtentPoint32W(self.dc, &text, &mut size);
            SelectObject(self.dc, old);
        }
        size
    }

    /// Метрики шрифту: висота, базова лінія тощо.
    pub fn metrics(&self, font: &Font) -> TEXTMETRICW {
        let mut metrics = TEXTMETRICW::default();
        unsafe {
            let old = SelectObject(self.dc, font.handle().into());
            let _ = GetTextMetricsW(self.dc, &mut metrics);
            SelectObject(self.dc, old);
        }
        metrics
    }

    /// Пише рядок, лівий верхній кут якого в (x, y).
    pub fn text(&self, font: &Font, color: u32, x: i32, y: i32, text: &str) {
        let text: Vec<u16> = text.encode_utf16().collect();
        // COLORREF має порядок 0xBBGGRR.
        let bgr = (color & 0xFF) << 16 | color & 0xFF00 | color >> 16 & 0xFF;
        unsafe {
            let old = SelectObject(self.dc, font.handle().into());
            SetTextColor(self.dc, COLORREF(bgr));
            let _ = TextOutW(self.dc, x, y, &text);
            SelectObject(self.dc, old);
        }
    }

    /// Пише рядок по центру прямокутника.
    pub fn text_centered(&self, font: &Font, color: u32, rect: RECT, text: &str) {
        let size = self.measure(font, text);
        let x = (rect.left + rect.right - size.cx) / 2;
        let y = (rect.top + rect.bottom - size.cy) / 2;
        self.text(font, color, x, y, text);
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Частка пікселя (0..=255), яку покриває прямокутник із заокругленими кутами.
pub fn round_rect_coverage(rect: &RECT, radius: i32, x: i32, y: i32) -> u32 {
    let (half_w, half_h) = ((rect.right - rect.left) as f32 / 2.0, (rect.bottom - rect.top) as f32 / 2.0);
    let radius = (radius as f32).min(half_w).min(half_h);
    // Відстань від центра пікселя до межі фігури, від'ємна всередині.
    let dx = (x as f32 + 0.5 - rect.left as f32 - half_w).abs() - (half_w - radius);
    let dy = (y as f32 + 0.5 - rect.top as f32 - half_h).abs() - (half_h - radius);
    let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
    ((0.5 - distance).clamp(0.0, 1.0) * 255.0) as u32
}

/// Частка пікселя (0..=255), яку покриває фігура; 4x4 проби на піксель.
pub fn coverage(x: i32, y: i32, inside: impl Fn(f32, f32) -> bool) -> u32 {
    let hits = (0..16)
        .filter(|i| {
            let (dx, dy) = ((i % 4) as f32 / 4.0 + 0.125, (i / 4) as f32 / 4.0 + 0.125);
            inside(x as f32 + dx, y as f32 + dy)
        })
        .count() as u32;
    hits * 255 / 16
}

/// Змішує два кольори 0xRRGGBB: `t` = 0 дає `from`, 255 дає `to`.
pub fn mix(from: u32, to: u32, t: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let (a, b) = (from >> shift & 0xFF, to >> shift & 0xFF);
        out | ((a * (255 - t) + b * t) / 255) << shift
    })
}
