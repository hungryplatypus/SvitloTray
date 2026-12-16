//! Налаштування користувача та робота з папкою `%APPDATA%\SvitloTray`.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Допустимі масштаби картки.
pub const UI_SCALES: [f64; 4] = [0.85, 1.0, 1.15, 1.25];

/// Вміст `config.json`. Адреси тут немає: лише ідентифікатори регіону та черги.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)] // відсутні поля беруться за замовчуванням, а невідомі (зі старих версій) ігноруються
pub struct Config {
    /// Ідентифікатор регіону в даних джерела, наприклад `kyiv`.
    pub region: String,
    /// Номер черги, наприклад `1.1`.
    pub queue: String,
    /// Як часто завантажувати графік, у хвилинах.
    pub update_interval_min: u32,
    /// Чи показувати віджет на панелі завдань.
    pub taskbar_widget: bool,
    /// Читати через [`Config::card_scale`]: у файлі може бути будь-яке число.
    pub ui_scale: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            region: "kyiv".into(),
            queue: "1.1".into(),
            update_interval_min: 10,
            taskbar_widget: true,
            ui_scale: 1.0,
        }
    }
}

impl Config {
    /// Розташування `config.json`.
    pub fn path() -> Result<PathBuf, String> {
        Ok(app_dir()?.join("config.json"))
    }

    /// Читає конфіг; якщо файлу ще немає, створює його зі значеннями за замовчуванням.
    /// Пошкоджений файл не перезаписується, щоб не втратити налаштування.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        let describe = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        match fs::read_to_string(path) {
            // Блокнот та PowerShell можуть додати BOM, якого serde_json не приймає.
            Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| describe(&e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let config = Self::default();
                config.save(path).map_err(|e| describe(&e))?;
                Ok(config)
            }
            Err(e) => Err(describe(&e)),
        }
    }

    /// Найближчий допустимий масштаб картки.
    pub fn card_scale(&self) -> f64 {
        let distance = |scale: &f64| (scale - self.ui_scale).abs();
        UI_SCALES.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(1.0)
    }

    /// Зберігає налаштування у файл.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_atomic(path, &serde_json::to_string_pretty(self)?)
    }
}

/// Папка з налаштуваннями та кешем.
pub fn app_dir() -> Result<PathBuf, String> {
    env::var_os("APPDATA")
        .map(|dir| PathBuf::from(dir).join("SvitloTray"))
        .ok_or_else(|| "не задано змінну середовища APPDATA".into())
}

/// Пише через тимчасовий файл, щоб збій посеред запису не зіпсував попередню версію.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_config_of_older_versions() {
        let old = r#"{"region":"poltavska-oblast","queue":"6.1","update_interval_min":5,"notify_before_min":15}"#;
        let config: Config = serde_json::from_str(old).unwrap();
        let expected = Config {
            region: "poltavska-oblast".into(),
            queue: "6.1".into(),
            update_interval_min: 5,
            ..Config::default()
        };
        assert_eq!(config, expected);
    }

    #[test]
    fn card_scale_snaps_to_allowed() {
        let scale = |ui_scale| Config { ui_scale, ..Config::default() }.card_scale();
        assert_eq!([0.85, 1.0, 1.15, 1.25].map(scale), UI_SCALES);
        assert_eq!([-3.0, 1.06, 1.1, 40.0].map(scale), [0.85, 1.0, 1.15, 1.25]);
    }

    #[test]
    fn creates_defaults_then_reads_back() {
        let dir = env::temp_dir().join(format!("svitlo-tray-test-{}", std::process::id()));
        let path = dir.join("config.json");

        assert_eq!(Config::load_or_create(&path).unwrap(), Config::default());
        assert!(path.exists());

        fs::write(&path, "\u{feff}{\"region\":\"lvivska-oblast\"}").unwrap();
        let config = Config::load_or_create(&path).unwrap();
        assert_eq!((config.region.as_str(), config.queue.as_str()), ("lvivska-oblast", "1.1"));

        fs::write(&path, "{oops").unwrap();
        assert!(Config::load_or_create(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{oops");

        fs::remove_dir_all(dir).unwrap();
    }
}
