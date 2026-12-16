//! Короткі анімації за кривою ease-out cubic.
//!
//! Тут лише обчислення за годинником. Кадри рахує таймер вікна, яке анімується:
//! він запускається разом із рухом і зупиняється після останнього кадру.

use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// Період таймера кадрів. Системний таймер має крок 15,6 мс: за 16 мс частина кадрів
/// чекала б двох кроків, тож беремо найменше дозволене значення і маємо рівні ~64 кадри/с.
pub const FRAME_MS: u32 = 10;

/// Значення, що плавно переходить до цілі.
pub struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Fade {
    /// Нерухоме значення.
    pub fn new(value: f32) -> Self {
        Self { from: value, to: value, start: Instant::now(), duration: Duration::ZERO }
    }

    /// Рухає значення до `to`; `full` — тривалість повного ходу від 0 до 1. Розворот
    /// посеред руху починається з поточної точки й триває пропорційно менше.
    pub fn go(&mut self, to: f32, full: Duration) {
        if self.to == to {
            return;
        }
        self.from = self.value();
        self.to = to;
        self.start = Instant::now();
        self.duration = if enabled() { full.mul_f32((to - self.from).abs()) } else { Duration::ZERO };
    }

    /// Чи триває рух.
    pub fn running(&self) -> bool {
        self.start.elapsed() < self.duration
    }

    /// Куди рухається значення (або де воно вже зупинилося).
    pub fn target(&self) -> f32 {
        self.to
    }

    /// Значення на цю мить.
    pub fn value(&self) -> f32 {
        self.at(self.start.elapsed())
    }

    fn at(&self, elapsed: Duration) -> f32 {
        if elapsed >= self.duration {
            return self.to;
        }
        let left = 1.0 - elapsed.as_secs_f32() / self.duration.as_secs_f32();
        self.from + (self.to - self.from) * (1.0 - left.powi(3))
    }
}

/// Чи ввімкнено «Ефекти анімації» у спеціальних можливостях Windows.
fn enabled() -> bool {
    let mut on = windows::core::BOOL(1);
    let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut on).cast()), flags) };
    on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases_out_and_stops_at_target() {
        let ms = Duration::from_millis;
        let fade = Fade { from: 0.0, to: 1.0, start: Instant::now(), duration: ms(100) };
        assert_eq!(fade.at(ms(0)), 0.0);
        assert!((fade.at(ms(50)) - 0.875).abs() < 1e-4);
        assert_eq!(fade.at(ms(100)), 1.0);
        assert_eq!(fade.at(ms(5000)), 1.0);
        assert!(!Fade::new(0.3).running());
    }
}
