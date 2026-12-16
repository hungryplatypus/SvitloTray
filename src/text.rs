//! Спільні тексти статусу для консолі, підказки, меню та віджета.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};

use crate::model::{Change, Day, Period, SLOT_MINUTES, Slot, State, Status};

/// Назва стану.
pub fn state(state: State) -> &'static str {
    match state {
        State::On => "Світло є",
        State::Off => "Світла немає",
        State::Emergency => "Екстрені відключення",
        State::NoData => "Немає даних на поточний час",
    }
}

/// Наступна зміна з датою, для підказки, меню та консолі.
pub fn change(change: Change, now: NaiveDateTime) -> String {
    let left = time_left(change, now);
    let at = change.at.format("%H:%M (%d.%m)");
    match change.to {
        Slot::On => format!("Увімкнення за графіком: о {at}, через {left}"),
        Slot::Off => format!("Вимкнення за графіком: о {at}, через {left}"),
        Slot::Unknown => format!("Графік відомий до {at}, змін до того немає"),
    }
}

/// Наступна подія для картки, де поруч уже є дата й графік.
pub fn card_change(change: Change, now: NaiveDateTime) -> String {
    let left = time_left(change, now);
    let day = if change.at.date() == now.date() { "" } else { "завтра " };
    let at = change.at.format("%H:%M");
    match change.to {
        Slot::On => format!("Увімкнення {day}о {at} · через {left}"),
        Slot::Off => format!("Вимкнення {day}о {at} · через {left}"),
        Slot::Unknown => "До кінця відомого графіка змін немає".into(),
    }
}

/// «19:00 – 22:30 • Світла немає (3 год 30 хв)»; `date` — доба, на шкалі якої показано період.
pub fn period(period: &Period, date: NaiveDate) -> String {
    let next_midnight = (date + Duration::days(1)).and_time(Default::default());
    let time = |at: NaiveDateTime| match at {
        _ if at == next_midnight => "24:00".to_string(),
        _ if at.date() == date => at.format("%H:%M").to_string(),
        _ => at.format("%H:%M (%d.%m)").to_string(),
    };
    let name = match period.slot {
        Slot::On => state(State::On),
        Slot::Off => state(State::Off),
        Slot::Unknown => "Немає даних",
    };
    let length = duration((period.end - period.start).num_minutes());
    format!("{} – {} • {name} ({length})", time(period.start), time(period.end))
}

/// Сумарна тривалість відключень за добу.
pub fn outage_total(day: &Day) -> String {
    match day.iter().filter(|s| **s == Slot::Off).count() as i64 {
        0 => "Відключень за графіком немає".into(),
        slots => format!("Усього без світла: {}", duration(slots * SLOT_MINUTES)),
    }
}

/// «16 грудня»
pub fn date(date: NaiveDate) -> String {
    const MONTHS: [&str; 12] = [
        "січня",
        "лютого",
        "березня",
        "квітня",
        "травня",
        "червня",
        "липня",
        "серпня",
        "вересня",
        "жовтня",
        "листопада",
        "грудня",
    ];
    format!("{} {}", date.day(), MONTHS[date.month0() as usize])
}

/// Найкоротший варіант для панелі завдань; стан передає ще й колір індикатора.
pub fn widget(status: &Status, now: NaiveDateTime) -> String {
    match (status.state, status.change) {
        (State::NoData, _) => "Немає даних".into(),
        (State::On | State::Off, Some(c)) if c.to != Slot::Unknown => {
            format!("до {} · {}", c.at.format("%H:%M"), time_left(c, now))
        }
        (s, _) => state(s).into(),
    }
}

/// Скільки лишилося до зміни.
fn time_left(change: Change, now: NaiveDateTime) -> String {
    // Округлення вгору: за 20 секунд до зміни має бути «1 хв», а не «0 хв».
    duration(((change.at - now).num_seconds() + 59) / 60)
}

/// «3 год 30 хв»
fn duration(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} хв"),
        (h, 0) => format!("{h} год"),
        (h, m) => format!("{h} год {m} хв"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_texts() {
        let date: NaiveDate = "2026-12-16".parse().unwrap();
        let text = |start: &str, end: &str| {
            let (start, end) = (start.parse().unwrap(), end.parse().unwrap());
            period(&Period { start, end, slot: Slot::Off }, date)
        };
        assert_eq!(text("2026-12-16T19:00:00", "2026-12-16T22:30:00"), "19:00 – 22:30 • Світла немає (3 год 30 хв)");
        assert_eq!(text("2026-12-16T19:00:00", "2026-12-17T00:00:00"), "19:00 – 24:00 • Світла немає (5 год)");
        assert_eq!(text("2026-12-16T19:00:00", "2026-12-17T02:00:00"), "19:00 – 02:00 (17.12) • Світла немає (7 год)");
    }

    #[test]
    fn widget_texts() {
        let now: NaiveDateTime = "2026-12-16T17:01:20".parse().unwrap();
        let text =
            |state, at: &str, to| widget(&Status { state, change: Some(Change { at: at.parse().unwrap(), to }) }, now);
        assert_eq!(text(State::On, "2026-12-16T19:00:00", Slot::Off), "до 19:00 · 1 год 59 хв");
        assert_eq!(text(State::Off, "2026-12-16T17:02:00", Slot::On), "до 17:02 · 1 хв");
        assert_eq!(text(State::Off, "2026-12-17T00:00:00", Slot::Unknown), "Світла немає");
        assert_eq!(text(State::Emergency, "2026-12-16T19:00:00", Slot::Off), "Екстрені відключення");
    }
}
