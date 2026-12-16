//! Розбір `last-message.json` одразу в типи моделі, без проміжного дерева JSON.

use std::{collections::BTreeMap, fmt};

use chrono::NaiveDate;
use serde::{Deserialize, Deserializer, de};

use crate::model::{Day, Feed, Region, SLOTS_PER_DAY, Slot};

/// Дані у тому вигляді, в якому їх публікує джерело.
#[derive(Deserialize)]
struct RawFeed {
    date_tomorrow: NaiveDate,
    regions: Vec<RawRegion>,
}

#[derive(Deserialize)]
struct RawRegion {
    cpu: String,
    name_ua: String,
    #[serde(default)]
    emergency: bool,
    #[serde(default)]
    schedule: BTreeMap<String, BTreeMap<NaiveDate, RawDay>>,
}

/// Доба: об'єкт «час слота → код стану».
struct RawDay(Day);

impl<'de> Deserialize<'de> for RawDay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DayVisitor;

        impl<'de> de::Visitor<'de> for DayVisitor {
            type Value = RawDay;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("об'єкт виду {\"00:30\": 1}")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<RawDay, A::Error> {
                let mut day = [Slot::Unknown; SLOTS_PER_DAY];
                while let Some((time, code)) = map.next_entry::<String, i64>()? {
                    let index =
                        slot_index(&time).ok_or_else(|| de::Error::custom(format!("некоректний час слота: {time}")))?;
                    day[index] = match code {
                        1 => Slot::On,
                        2 => Slot::Off,
                        _ => Slot::Unknown,
                    };
                }
                Ok(RawDay(day))
            }
        }

        deserializer.deserialize_map(DayVisitor)
    }
}

/// "HH:00" / "HH:30" -> 0..48
fn slot_index(time: &str) -> Option<usize> {
    let (hour, minute) = time.split_once(':')?;
    let hour: usize = hour.parse().ok().filter(|h| *h < 24)?;
    match minute {
        "00" => Some(hour * 2),
        "30" => Some(hour * 2 + 1),
        _ => None,
    }
}

/// Розбирає дані джерела; порожній перелік регіонів вважає помилкою.
pub fn parse(json: &str) -> Result<Feed, String> {
    let raw: RawFeed = serde_json::from_str(json).map_err(|e| format!("некоректний JSON: {e}"))?;
    if raw.regions.is_empty() {
        return Err("у даних немає жодного регіону".into());
    }
    let regions = raw.regions.into_iter().map(|r| Region {
        id: r.cpu,
        name: r.name_ua,
        emergency: r.emergency,
        queues: r
            .schedule
            .into_iter()
            .map(|(id, days)| (id, days.into_iter().map(|(date, day)| (date, day.0)).collect()))
            .collect(),
    });
    Ok(Feed { date_tomorrow: raw.date_tomorrow, regions: regions.collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::intervals;

    /// Вигаданий зразок, який повторює формат джерела.
    #[test]
    fn parses_source_format() {
        let feed = parse(include_str!("../tests/fixtures/last-message.json")).unwrap();
        assert_eq!(feed.date_tomorrow, "2026-01-16".parse().unwrap());
        assert_eq!(feed.regions.len(), 2);

        let region = feed.region("pryklad-oblast").unwrap();
        assert_eq!(region.name, "Прикладська область");
        assert!(region.emergency);
        assert_eq!(region.queue_ids(), ["1.1", "2.1", "10.1"]);
        let day = &region.queues["1.1"][&"2026-01-15".parse().unwrap()];
        assert_eq!(intervals(day), [(0, 6, Slot::On), (6, 17, Slot::Off), (17, 48, Slot::On)]);

        // Без прапорця екстрених відключень і без графіків.
        let empty = feed.region("misto-pryklad").unwrap();
        assert!(!empty.emergency && empty.queues.is_empty());
    }

    #[test]
    fn tolerates_gaps_and_rejects_garbage() {
        let json = r#"{"date_tomorrow":"2026-12-17","regions":[
            {"cpu":"a","name_ua":"А","schedule":{"1.1":{"2026-12-16":{"00:30":2,"01:00":9}}}}]}"#;
        let feed = parse(json).unwrap();
        let day = &feed.regions[0].queues["1.1"][&"2026-12-16".parse().unwrap()];
        assert_eq!(day[..3], [Slot::Unknown, Slot::Off, Slot::Unknown]);

        assert!(parse("<html>").is_err());
        assert!(parse(r#"{"date_tomorrow":"2026-12-17","regions":[]}"#).is_err());
        assert!(parse(&json.replace("00:30", "24:15")).is_err());
    }
}
