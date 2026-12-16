//! Завантаження графіка по HTTPS із резервним локальним кешем.

use std::{fs, path::Path, time::Duration};

use chrono::{DateTime, Utc};

use crate::{config, model::Feed, parser};

const URL: &str =
    "https://raw.githubusercontent.com/chaichuk/UA-power-outages-monitor/main/artifacts/last-message.json";
const TIMEOUT: Duration = Duration::from_secs(10);

/// Розібрані дані разом із їхнім походженням.
pub struct Fetched {
    pub feed: Feed,
    /// Коли дані завантажено з мережі (час оновлення самого графіка джерело не публікує).
    pub loaded_at: DateTime<Utc>,
    pub from_cache: bool,
    /// Некритична проблема: дані взято з кешу або кеш не вдалося зберегти.
    pub warning: Option<String>,
}

/// Завантажує свіжі дані, а в разі невдачі повертає останні збережені.
pub fn fetch() -> Result<Fetched, String> {
    let cache = config::app_dir()?.join("cache.json");
    // У кеш потрапляє лише JSON, який успішно розібрано.
    let downloaded = download().and_then(|json| Ok((parser::parse(&json)?, json)));
    match downloaded {
        Ok((feed, json)) => {
            let saved = config::write_atomic(&cache, &json);
            let warning = saved.err().map(|e| format!("не вдалося зберегти кеш: {e}"));
            Ok(Fetched { feed, loaded_at: Utc::now(), from_cache: false, warning })
        }
        Err(error) => match read_cache(&cache) {
            Ok(cached) => {
                let warning = Some(format!("дані з кешу, оновити не вдалося: {error}"));
                Ok(Fetched { warning, ..cached })
            }
            Err(cache_error) => Err(format!("{error}; кеш недоступний: {cache_error}")),
        },
    }
}

/// Останні збережені дані без звернення до мережі.
pub fn cached() -> Result<Fetched, String> {
    read_cache(&config::app_dir()?.join("cache.json"))
}

/// Завантажує JSON. Запит не містить даних про вибраний регіон чи чергу.
fn download() -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).build().into();
    agent
        .get(URL)
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|e| format!("помилка завантаження: {e}"))
}

/// Читає кеш; час завантаження береться з дати зміни файлу.
fn read_cache(path: &Path) -> Result<Fetched, String> {
    let json = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let modified = fs::metadata(path).and_then(|m| m.modified()).map_err(|e| e.to_string())?;
    Ok(Fetched { feed: parser::parse(&json)?, loaded_at: modified.into(), from_cache: true, warning: None })
}
