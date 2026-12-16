//! Типи графіка відключень та розрахунок поточного статусу.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Utc, Weekday};

/// Кількість слотів у добі.
pub const SLOTS_PER_DAY: usize = 48;
/// Тривалість слота у хвилинах.
pub const SLOT_MINUTES: i64 = 30;

/// Стан півгодинного слота.
///
/// Агрегатор публікує лише коди 1 та 2: «можливі» відключення він зводить до них
/// ще до публікації (ДТЕК та обленерго -> 1, YASNO -> 2), тож відрізнити їх тут неможливо.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    On,
    Off,
    /// Слот відсутній у графіку або має невідомий код.
    Unknown,
}

/// Доба, поділена на півгодинні слоти, починаючи з 00:00.
pub type Day = [Slot; SLOTS_PER_DAY];
/// Графік однієї черги за датами (час київський).
pub type Schedule = BTreeMap<NaiveDate, Day>;

/// Графіки всіх регіонів.
#[derive(Debug)]
pub struct Feed {
    /// Остання дата, якої стосуються дані.
    pub date_tomorrow: NaiveDate,
    pub regions: Vec<Region>,
}

/// Регіон або окремий оператор мережі з графіками своїх черг.
#[derive(Debug)]
pub struct Region {
    pub id: String,
    pub name: String,
    /// Екстрені відключення: діють на весь регіон, графіки не гарантовані.
    pub emergency: bool,
    pub queues: BTreeMap<String, Schedule>,
}

/// Стан черги, який бачить користувач.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    On,
    Off,
    Emergency,
    NoData,
}

/// Найближча зміна за графіком. `to == Slot::Unknown` означає, що відомий графік закінчився.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub at: NaiveDateTime,
    pub to: Slot,
}

/// Поточний стан черги та його найближча зміна, якщо вона відома.
#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub change: Option<Change>,
}

impl Feed {
    /// Шукає регіон за ідентифікатором.
    pub fn region(&self, id: &str) -> Option<&Region> {
        self.regions.iter().find(|r| r.id == id)
    }

    /// Статус черги на момент `now` (київський час).
    pub fn status(&self, region: &Region, schedule: &Schedule, now: NaiveDateTime) -> Status {
        let current = slot_at(schedule, now);
        // Прапорець із давно застарілого кешу вже нічого не означає.
        let emergency = region.emergency && self.date_tomorrow >= now.date();
        let state = match current {
            _ if emergency => State::Emergency,
            Slot::On => State::On,
            Slot::Off => State::Off,
            Slot::Unknown => State::NoData,
        };
        Status { state, change: next_change(schedule, now, current) }
    }
}

impl Region {
    /// Ідентифікатори черг у числовому порядку (2.1 перед 10.1).
    pub fn queue_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.queues.keys().map(String::as_str).collect();
        ids.sort_by_key(|id| id.split('.').map(|p| p.parse().unwrap_or(u32::MAX)).collect::<Vec<_>>());
        ids
    }
}

/// Слот, на який припадає момент `at`.
fn slot_at(schedule: &Schedule, at: NaiveDateTime) -> Slot {
    let index = (i64::from(at.num_seconds_from_midnight()) / (SLOT_MINUTES * 60)) as usize;
    schedule.get(&at.date()).map_or(Slot::Unknown, |day| day[index])
}

/// Перший слот після `now`, стан якого відрізняється від `current`.
fn next_change(schedule: &Schedule, now: NaiveDateTime, current: Slot) -> Option<Change> {
    if current == Slot::Unknown {
        return None;
    }
    let into_slot = i64::from(now.num_seconds_from_midnight()) % (SLOT_MINUTES * 60);
    let mut at = now.with_nanosecond(0)? - Duration::seconds(into_slot);
    // Графік скінченний, тож цикл завершиться щонайпізніше на першому слоті без даних.
    loop {
        at += Duration::minutes(SLOT_MINUTES);
        let to = slot_at(schedule, at);
        if to != current {
            return Some(Change { at, to });
        }
    }
}

/// Суцільний проміжок з однаковим станом.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Period {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
    pub slot: Slot,
}

/// Період, до якого належить слот; може починатися чи закінчуватися в сусідню добу.
/// Період без даних обмежено самою добою.
pub fn period(schedule: &Schedule, date: NaiveDate, index: usize) -> Period {
    let step = Duration::minutes(SLOT_MINUTES);
    let midnight = date.and_time(Default::default());
    let mut start = midnight + step * index as i32;
    let mut end = start + step;
    let slot = slot_at(schedule, start);
    let same = |at: NaiveDateTime| slot_at(schedule, at) == slot && (slot != Slot::Unknown || at.date() == date);
    while same(start - step) {
        start -= step;
    }
    while same(end) {
        end += step;
    }
    Period { start, end, slot }
}

/// Об'єднує однакові сусідні слоти в інтервали `[початок, кінець)` в індексах слотів.
pub fn intervals(day: &Day) -> Vec<(usize, usize, Slot)> {
    let mut out: Vec<(usize, usize, Slot)> = Vec::new();
    for (i, &slot) in day.iter().enumerate() {
        match out.last_mut() {
            Some(last) if last.2 == slot => last.1 = i + 1,
            _ => out.push((i, i + 1, slot)),
        }
    }
    out
}

/// Київський час незалежно від часового поясу Windows (літній час за правилами ЄС).
pub fn kyiv_time(utc: DateTime<Utc>) -> NaiveDateTime {
    let utc = utc.naive_utc();
    let switch = |month| {
        let last = NaiveDate::from_ymd_opt(utc.year(), month, 31).expect("31 день у місяці");
        let sunday = last.week(Weekday::Sun).first_day();
        sunday.and_hms_opt(1, 0, 0).expect("коректний час")
    };
    let summer = (switch(3)..switch(10)).contains(&utc);
    utc + Duration::hours(if summer { 3 } else { 2 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        s.parse().unwrap()
    }

    fn feed(emergency: bool, days: &[(&str, Day)]) -> Feed {
        let schedule = days.iter().map(|(d, day)| (d.parse().unwrap(), *day)).collect();
        Feed {
            date_tomorrow: "2026-12-17".parse().unwrap(),
            regions: vec![Region {
                id: "r".into(),
                name: "Р".into(),
                emergency,
                queues: BTreeMap::from([("1.1".into(), schedule)]),
            }],
        }
    }

    fn status(feed: &Feed, now: &str) -> Status {
        let region = &feed.regions[0];
        feed.status(region, &region.queues["1.1"], dt(now))
    }

    #[test]
    fn change_inside_day_and_on_boundary() {
        let mut day = [Slot::On; SLOTS_PER_DAY];
        day[20..24].fill(Slot::Off); // 10:00–12:00
        let f = feed(false, &[("2026-12-16", day)]);
        let to_off = Change { at: dt("2026-12-16T10:00:00"), to: Slot::Off };
        assert_eq!(status(&f, "2026-12-16T09:59:59"), Status { state: State::On, change: Some(to_off) });
        let to_on = Change { at: dt("2026-12-16T12:00:00"), to: Slot::On };
        assert_eq!(status(&f, "2026-12-16T10:00:00"), Status { state: State::Off, change: Some(to_on) });
    }

    #[test]
    fn change_crosses_midnight() {
        let mut tomorrow = [Slot::Off; SLOTS_PER_DAY];
        tomorrow[3..].fill(Slot::On);
        let f = feed(false, &[("2026-12-16", [Slot::Off; SLOTS_PER_DAY]), ("2026-12-17", tomorrow)]);
        let change = Change { at: dt("2026-12-17T01:30:00"), to: Slot::On };
        assert_eq!(status(&f, "2026-12-16T23:10:00").change, Some(change));
    }

    #[test]
    fn schedule_end_and_missing_day() {
        let f = feed(false, &[("2026-12-16", [Slot::On; SLOTS_PER_DAY])]);
        let end = Change { at: dt("2026-12-17T00:00:00"), to: Slot::Unknown };
        assert_eq!(status(&f, "2026-12-16T15:00:00").change, Some(end));
        assert_eq!(status(&f, "2026-12-17T00:00:00"), Status { state: State::NoData, change: None });
    }

    #[test]
    fn emergency_overrides_until_stale() {
        let f = feed(true, &[("2026-12-16", [Slot::On; SLOTS_PER_DAY])]);
        assert_eq!(status(&f, "2026-12-16T15:00:00").state, State::Emergency);
        assert_eq!(status(&f, "2026-12-17T15:00:00").state, State::Emergency);
        assert_eq!(status(&f, "2026-12-18T15:00:00").state, State::NoData);
    }

    #[test]
    fn period_spans_midnight_but_unknown_does_not() {
        let (today, tomorrow) = ("2026-12-16".parse().unwrap(), "2026-12-17".parse().unwrap());
        let mut first = [Slot::On; SLOTS_PER_DAY];
        first[38..].fill(Slot::Off); // з 19:00
        let mut second = [Slot::On; SLOTS_PER_DAY];
        second[..4].fill(Slot::Off); // до 02:00
        second[40..].fill(Slot::Unknown);
        let schedule = Schedule::from([(today, first), (tomorrow, second)]);

        let outage = Period { start: dt("2026-12-16T19:00:00"), end: dt("2026-12-17T02:00:00"), slot: Slot::Off };
        assert_eq!(period(&schedule, today, 40), outage);
        assert_eq!(period(&schedule, tomorrow, 0), outage);
        let unknown = period(&schedule, tomorrow, 47);
        assert_eq!((unknown.start, unknown.end), (dt("2026-12-17T20:00:00"), dt("2026-12-18T00:00:00")));
    }

    #[test]
    fn kyiv_dst_switches() {
        let k = |s: &str| kyiv_time(s.parse().unwrap());
        assert_eq!(k("2026-03-29T00:59:59Z"), dt("2026-03-29T02:59:59"));
        assert_eq!(k("2026-03-29T01:00:00Z"), dt("2026-03-29T04:00:00"));
        assert_eq!(k("2026-10-25T00:59:59Z"), dt("2026-10-25T03:59:59"));
        assert_eq!(k("2026-10-25T01:00:00Z"), dt("2026-10-25T03:00:00"));
    }
}
