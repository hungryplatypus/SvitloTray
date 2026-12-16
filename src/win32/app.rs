//! Стан програми та реакція на події: завантаження даних, вибір у меню, картка.
//!
//! Стан доступний лише з головного потоку. Його позичають тільки обробники повідомлень із черги
//! (`PostMessageW`, таймери); системні повідомлення, які Windows надсилає напряму, можуть прийти
//! посеред іншого виклику API, тому вони лише ставлять у чергу власне повідомлення.

use std::{
    cell::RefCell,
    path::PathBuf,
    time::{Duration, Instant},
};

use chrono::{NaiveDateTime, Timelike, Utc};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{KillTimer, PostMessageW, SetTimer},
};

use super::{
    WM_APP_FETCHED, autostart, find_taskbar,
    flyout::{self, Flyout},
    taskbar_widget::{Look, Widget},
    theme::Palette,
    tray::{Action, MenuModel, Tray},
    trim_memory,
};
use crate::{
    config::Config,
    fetcher::{self, Fetched},
    model::{State, Status, kyiv_time},
    text,
};

pub const TIMER_TICK: usize = 1;
pub const TIMER_FETCH: usize = 2;
/// Працює, лише доки відкрито незакріплену картку.
pub const TIMER_CARD: usize = 3;

const MINUTE_MS: u32 = 60_000;
/// Віджет має встигати за зміною ширини трею; без нього досить оновлювати відлік часу.
const TICK_WIDGET_MS: u32 = 2_000;
const TICK_ICON_MS: u32 = 20_000;
const CARD_POLL_MS: u32 = 150;
/// Натискання на іконку спершу забирає фокус і закриває картку, а вже потім надходить як клік.
/// Такий клік не має відкрити її знову.
const CLICK_GUARD: Duration = Duration::from_millis(500);

/// Результат завантаження, який фоновий потік передає головному вікну.
pub type FetchResult = Result<Fetched, String>;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Стан програми: налаштування, дані та видимі елементи.
pub struct App {
    hwnd: HWND,
    config: Config,
    config_path: PathBuf,
    data: Option<Fetched>,
    fetching: bool,
    last_fetch_failed: bool,
    /// Вікно, для якого зараз відкрито меню.
    menu_owner: Option<HWND>,
    palette: Palette,
    card_palette: Palette,
    tray: Tray,
    widget: Option<Widget>,
    card: Option<Flyout>,
    /// Коли картку востаннє відкрив клік або закрила втрата фокуса.
    card_toggled: Option<Instant>,
}

impl App {
    /// Показує іконку та віджет за даними з кешу і починає завантажувати свіжі.
    pub fn start(hwnd: HWND, config: Config, config_path: PathBuf) -> Self {
        let mut app = Self {
            hwnd,
            widget: config.taskbar_widget.then(Widget::default),
            config,
            config_path,
            data: fetcher::cached().ok(),
            fetching: false,
            last_fetch_failed: false,
            menu_owner: None,
            palette: Palette::taskbar(),
            card_palette: Palette::apps(),
            tray: Tray::new(hwnd),
            card: None,
            card_toggled: None,
        };
        app.start_fetch();
        app.refresh();
        app.restart_tick();
        app
    }

    /// Завантажує дані негайно: на прохання користувача або після сну.
    pub fn fetch_now(&mut self) {
        self.start_fetch();
        self.refresh();
    }

    /// Змінилася тема Windows або параметри екрана.
    pub fn on_settings_changed(&mut self) {
        self.palette = Palette::taskbar();
        self.card_palette = Palette::apps();
        self.refresh();
    }

    /// Провідник перезапустився: іконку та віджет треба створити заново.
    pub fn on_taskbar_created(&mut self) {
        self.tray.reset();
        self.refresh();
    }

    /// Готує дані для меню вікна `owner`; `None`, якщо інше меню вже відкрито.
    pub fn begin_menu(&mut self, owner: HWND) -> Option<MenuModel> {
        if self.menu_owner.is_some() {
            return None;
        }
        self.menu_owner = Some(owner);
        Some(self.menu_model())
    }

    /// Меню закрито.
    pub fn end_menu(&mut self) {
        self.menu_owner = None;
    }

    /// Курсор затримався на віджеті: показує незакріплену картку.
    pub fn on_widget_hover(&mut self, cursor_x: i32) {
        if self.menu_owner.is_none() {
            self.open_card(self.widget_center(cursor_x), false);
        }
    }

    /// Чи існує вікно картки (зокрема, чи ще триває її закриття).
    pub fn has_card(&self) -> bool {
        self.card.is_some()
    }

    /// Запускає завантаження у фоновому потоці та планує наступне.
    pub fn start_fetch(&mut self) {
        self.schedule_fetch(self.config.update_interval_min);
        if self.fetching {
            return;
        }
        // HWND не Send, але PostMessageW дозволено викликати з будь-якого потоку.
        let target = self.hwnd.0 as usize;
        let worker = std::thread::Builder::new().spawn(move || {
            let result: *mut FetchResult = Box::into_raw(Box::new(fetcher::fetch()));
            let lparam = LPARAM(result as isize);
            unsafe {
                if PostMessageW(Some(HWND(target as _)), WM_APP_FETCHED, WPARAM(0), lparam).is_err() {
                    drop(Box::from_raw(result)); // вікно вже закрито
                }
            }
        });
        self.fetching = worker.is_ok();
    }

    /// Планує наступне завантаження.
    fn schedule_fetch(&self, minutes: u32) {
        let period = minutes.clamp(1, 24 * 60) * MINUTE_MS;
        unsafe { SetTimer(Some(self.hwnd), TIMER_FETCH, period, None) };
    }

    /// Планує періодичне оновлення відліку часу та положення віджета.
    fn restart_tick(&self) {
        let period = if self.widget.is_some() { TICK_WIDGET_MS } else { TICK_ICON_MS };
        unsafe { SetTimer(Some(self.hwnd), TIMER_TICK, period, None) };
    }

    /// Приймає результат фонового завантаження.
    pub fn on_fetched(&mut self, result: FetchResult) {
        self.fetching = false;
        self.last_fetch_failed = !matches!(&result, Ok(f) if !f.from_cache);
        if let Ok(fetched) = result {
            self.data = Some(fetched);
        }
        if self.last_fetch_failed {
            // Наприклад, мережа ще не піднялася після сну: не чекаємо повного інтервалу.
            self.schedule_fetch(1);
        }
        self.refresh();
    }

    /// Назва черги та її статус; `None`, якщо даних немає або такої черги в них не існує.
    fn status(&self) -> Option<(String, Status)> {
        let feed = &self.data.as_ref()?.feed;
        let region = feed.region(&self.config.region)?;
        let schedule = region.queues.get(&self.config.queue)?;
        let title = format!("{}, черга {}", region.name, self.config.queue);
        Some((title, feed.status(region, schedule, kyiv_time(Utc::now()))))
    }

    /// Стан, рядки для підказки й меню (черга, статус, наступна зміна) та текст віджета.
    fn summary(&self) -> (State, Vec<String>, String) {
        let now = kyiv_time(Utc::now());
        if let Some((title, status)) = self.status() {
            let mut lines = vec![title, text::state(status.state).to_string()];
            lines.extend(status.change.map(|c| text::change(c, now)));
            return (status.state, lines, text::widget(&status, now));
        }
        let (line, short) = match (&self.data, self.fetching) {
            (Some(_), _) => ("Обраної черги немає в даних", "Немає даних"),
            (None, true) => ("Завантаження…", "Завантаження…"),
            (None, false) => ("Не вдалося завантажити дані", "Немає даних"),
        };
        (State::NoData, vec!["SvitloTray".into(), line.into()], short.into())
    }

    /// Перераховує статус і оновлює іконку та віджет, якщо щось змінилося.
    pub fn refresh(&mut self) {
        let (state, lines, text) = self.summary();
        let (taskbar, dpi) = find_taskbar();
        let palette = self.palette;
        self.tray.update(state, palette, dpi, &lines.join("\n"));
        if let Some(widget) = &mut self.widget {
            widget.sync(self.hwnd, taskbar, Look { state, text, palette, dpi });
        }
        if self.card.is_some() {
            let model = self.card_model(self.card_dpi(dpi));
            if let Some(card) = &mut self.card {
                card.update(model);
            }
        }
    }

    /// DPI картки: DPI панелі завдань, помножений на вибраний масштаб.
    fn card_dpi(&self, dpi: u32) -> u32 {
        (f64::from(dpi) * self.config.card_scale()).round() as u32
    }

    /// Знімок стану для картки.
    fn card_model(&self, dpi: u32) -> flyout::Model {
        let now = kyiv_time(Utc::now());
        let region = self.data.as_ref().and_then(|d| d.feed.region(&self.config.region));
        let schedule = region.and_then(|r| r.queues.get(&self.config.queue)).cloned().unwrap_or_default();
        let (title, state, status, detail) = match self.status() {
            Some((title, status)) => {
                let detail = status.change.map(|c| text::card_change(c, now)).unwrap_or_default();
                (title, status.state, text::state(status.state).to_string(), detail)
            }
            None => {
                let (state, mut lines, _) = self.summary();
                (lines.remove(0), state, "Немає даних".into(), lines.remove(0))
            }
        };
        flyout::Model {
            title,
            state,
            status,
            detail,
            now: now.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(now),
            schedule,
            footer: self.card_footer(now),
            fetching: self.fetching,
            palette: self.card_palette,
            dark: self.card_palette.is_dark(),
            dpi,
        }
    }

    /// Рядок унизу картки: коли завантажено дані.
    fn card_footer(&self, now: NaiveDateTime) -> String {
        match &self.data {
            _ if self.fetching => "Оновлення…".into(),
            None => "Дані не завантажено".into(),
            Some(data) => {
                let at = kyiv_time(data.loaded_at);
                let format = if at.date() == now.date() { "%H:%M" } else { "%H:%M, %d.%m" };
                let prefix =
                    if self.last_fetch_failed { "Не оновлено з" } else { "Завантажено о" };
                format!("{prefix} {}", at.format(format))
            }
        }
    }

    /// Відкриває картку біля `anchor_x`; уже відкриту за потреби закріплює.
    pub fn open_card(&mut self, anchor_x: i32, pinned: bool) {
        match &mut self.card {
            Some(card) => {
                if card.is_closing() {
                    card.reopen();
                }
                if pinned {
                    card.pin();
                }
            }
            None => {
                let (taskbar, dpi) = find_taskbar();
                let model = self.card_model(self.card_dpi(dpi));
                self.card = Flyout::open(self.hwnd, taskbar, anchor_x, model, pinned);
            }
        }
        if self.card.as_ref().is_some_and(|card| !card.pinned) {
            unsafe { SetTimer(Some(self.hwnd), TIMER_CARD, CARD_POLL_MS, None) };
        }
    }

    /// Клік по іконці чи віджету: відкриває або закріплює картку, а закріплену закриває.
    pub fn toggle_card(&mut self, anchor_x: i32) {
        if self.card_toggled.is_some_and(|at| at.elapsed() < CLICK_GUARD) {
            return;
        }
        if self.card.as_ref().is_some_and(|card| card.pinned && !card.is_closing()) {
            self.close_card();
        } else {
            self.open_card(anchor_x, true);
            self.card_toggled = Some(Instant::now());
        }
    }

    /// Починає закривати картку.
    pub fn close_card(&mut self) {
        if let Some(card) = &mut self.card {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_CARD) };
            card.close();
        }
    }

    /// Анімація закриття завершилася: знищує вікно картки.
    pub fn on_card_closed(&mut self, hwnd: HWND) {
        // Поки повідомлення йшло, картку могли знову відкрити.
        if self.card.as_ref().is_some_and(|card| card.hwnd == hwnd && card.is_closing()) {
            self.card = None;
            trim_memory();
        }
    }

    /// Картка втратила фокус.
    pub fn on_card_deactivated(&mut self, hwnd: HWND) {
        // Поки відкрито меню самої картки, вона лишається; після меню фокус перевіряється окремо.
        let open = |card: &Flyout| card.hwnd == hwnd && card.pinned && !card.is_closing();
        if self.menu_owner != Some(hwnd) && self.card.as_ref().is_some_and(open) {
            self.close_card();
            self.card_toggled = Some(Instant::now());
        }
    }

    /// Перевірка незакріпленої картки за таймером.
    pub fn poll_card(&mut self) {
        let widget = self.widget.as_ref().and_then(Widget::rect);
        match &mut self.card {
            Some(card) if !card.pinned && !card.is_closing() => {
                if card.cursor_left(widget) {
                    self.close_card();
                }
            }
            _ => {
                let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_CARD) };
            }
        }
    }

    /// Середина віджета, а якщо його немає, запасна координата.
    pub fn widget_center(&self, fallback: i32) -> i32 {
        self.widget.as_ref().and_then(Widget::rect).map_or(fallback, |r| (r.left + r.right) / 2)
    }

    /// Знімок стану для контекстного меню.
    fn menu_model(&self) -> MenuModel {
        let (_, mut info, _) = self.summary();
        if let Some(data) = &self.data {
            let note = match (self.fetching, self.last_fetch_failed) {
                (true, _) => " (оновлюється…)",
                (_, true) => " (оновити не вдалося)",
                _ => "",
            };
            info.push(format!("Завантажено: {}{note}", kyiv_time(data.loaded_at).format("%d.%m.%Y %H:%M")));
        }
        let feed = self.data.as_ref().map(|d| &d.feed);
        let queues = feed.and_then(|f| f.region(&self.config.region)).map(|r| r.queue_ids());
        MenuModel {
            info,
            fetching: self.fetching,
            regions: feed
                .map(|f| f.regions.iter().map(|r| (r.id.clone(), r.name.clone())).collect())
                .unwrap_or_default(),
            region: self.config.region.clone(),
            queues: queues.unwrap_or_default().into_iter().map(String::from).collect(),
            queue: self.config.queue.clone(),
            widget: self.widget.is_some(),
            scale: self.config.card_scale(),
            autostart: autostart::is_enabled(),
        }
    }

    /// Вибирає регіон і, якщо треба, чергу в ньому.
    fn set_region(&mut self, id: String) {
        let region = self.data.as_ref().and_then(|d| d.feed.region(&id));
        // У різних регіонах черги різні: якщо поточної там немає, беремо першу.
        if let Some(region) = region
            && !region.queues.contains_key(&self.config.queue)
            && let Some(first) = region.queue_ids().first()
        {
            self.config.queue = first.to_string();
        }
        self.config.region = id;
    }

    /// Виконує вибір у меню (крім виходу) і зберігає налаштування.
    pub fn apply(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Region(id) => self.set_region(id),
            Action::Queue(id) => self.config.queue = id,
            Action::ToggleWidget => {
                self.config.taskbar_widget = !self.config.taskbar_widget;
                self.widget = self.config.taskbar_widget.then(Widget::default);
                self.restart_tick();
            }
            Action::Scale(scale) => self.config.ui_scale = scale,
            Action::Refresh => {
                self.start_fetch();
                return Ok(());
            }
            // Стан зберігає сам реєстр, тож у конфігу його немає.
            Action::ToggleAutostart => return autostart::set_enabled(!autostart::is_enabled()),
            Action::Quit => return Ok(()),
        }
        self.refresh();
        self.config
            .save(&self.config_path)
            .map_err(|e| format!("Не вдалося зберегти {}: {e}", self.config_path.display()))
    }
}

/// Виконує дію зі станом програми; `None`, якщо його вже знищено.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with_borrow_mut(|app| app.as_mut().map(f))
}

/// Для обробників вікна картки; те саме правило: лише повідомлення з черги.
pub fn with_card<R>(f: impl FnOnce(&mut Flyout) -> R) -> Option<R> {
    with_app(|app| app.card.as_mut().map(f)).flatten()
}

/// Те саме для вікна віджета.
pub fn with_widget<R>(f: impl FnOnce(&mut Widget) -> R) -> Option<R> {
    with_app(|app| app.widget.as_mut().map(f)).flatten()
}

/// Зберігає стан, після чого він доступний через [`with_app`].
pub fn install(app: App) {
    APP.set(Some(app));
}

/// Знищує стан, а з ним іконку, віджет і картку.
pub fn uninstall() {
    drop(APP.take());
}
