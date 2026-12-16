//! SvitloTray: графік відключень електроенергії в системному треї Windows.
//!
//! Без аргументів працює у фоні; `--list` та `--inspect` пишуть у консоль.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use chrono::{Duration, Utc};

use svitlo_tray::{
    config::Config,
    fetcher::{self, Fetched},
    model::{Day, Slot, State, intervals, kyiv_time},
    text, win32,
};

const USAGE: &str = "Використання: svitlo-tray [прапорець]
  (без прапорця)  іконка в треї та віджет на панелі завдань
  --list          усі доступні регіони та черги
  --inspect       поточний статус і графік для черги з конфігу
  --uninstall     видалити встановлену програму (--quiet: без запитань)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        // Про помилку вже повідомило вікно.
        return if win32::run().is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if args[0] == "--uninstall" {
        return win32::uninstall(args.get(1).is_some_and(|arg| arg == "--quiet"));
    }
    win32::attach_parent_console();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--list"] => list(),
        ["--inspect"] => inspect(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Помилка: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Завантажує дані, попереджаючи, якщо вони з кешу.
fn load() -> Result<Fetched, String> {
    let fetched = fetcher::fetch()?;
    if let Some(warning) = &fetched.warning {
        eprintln!("Увага: {warning}");
    }
    Ok(fetched)
}

/// `--list`: регіони та їхні черги.
fn list() -> Result<(), String> {
    let feed = load()?.feed;
    println!("Доступні регіони: {}", feed.regions.len());
    for region in &feed.regions {
        let emergency = if region.emergency { "  [екстрені відключення]" } else { "" };
        println!("\n{} ({}){emergency}", region.name, region.id);
        println!("  Черги: {}", region.queue_ids().join(", "));
    }
    Ok(())
}

/// `--inspect`: статус і графік черги з налаштувань.
fn inspect() -> Result<(), String> {
    let config_path = Config::path()?;
    let config = Config::load_or_create(&config_path)?;
    let Fetched { feed, loaded_at, .. } = load()?;
    let region = feed
        .region(&config.region)
        .ok_or_else(|| format!("регіону «{}» немає в даних; перелік: --list", config.region))?;
    let schedule = region.queues.get(&config.queue).ok_or_else(|| {
        format!("черги «{}» немає в регіоні {}; доступні: {}", config.queue, region.name, region.queue_ids().join(", "))
    })?;

    let now = kyiv_time(Utc::now());
    let status = feed.status(region, schedule, now);

    println!("{}, черга {}", region.name, config.queue);
    println!("Зараз:       {} (Київ)", now.format("%d.%m.%Y %H:%M"));
    println!("Завантажено: {}", kyiv_time(loaded_at).format("%d.%m.%Y %H:%M"));
    println!("Конфіг:      {}", config_path.display());
    println!("\nСтатус: {}", text::state(status.state));
    if status.state == State::Emergency {
        println!("Графік наведено довідково: під час екстрених відключень він може не діяти.");
    }
    if let Some(change) = status.change {
        println!("{}", text::change(change, now));
    }

    for (title, date) in [("Сьогодні", now.date()), ("Завтра", now.date() + Duration::days(1))] {
        println!("\n{title}, {}", date.format("%d.%m.%Y"));
        match schedule.get(&date) {
            Some(day) => print_day(day),
            None => println!("  Графік ще не опубліковано"),
        }
    }
    Ok(())
}

/// Друкує добу рядком символів та переліком періодів.
fn print_day(day: &Day) {
    let hours: Vec<String> = (0..24).map(|h| format!("{h:02}")).collect();
    let cells: Vec<String> = day.chunks(2).map(|hour| hour.iter().map(|s| slot_mark(*s)).collect()).collect();
    println!("  {}", hours.join(" "));
    println!("  {}   █ є  ░ немає  ? невідомо", cells.join(" "));
    for (start, end, slot) in intervals(day) {
        println!("  {}–{}  {}", slot_time(start), slot_time(end), slot_text(slot));
    }
}

fn slot_time(index: usize) -> String {
    format!("{:02}:{:02}", index / 2, index % 2 * 30)
}

fn slot_mark(slot: Slot) -> char {
    match slot {
        Slot::On => '█',
        Slot::Off => '░',
        Slot::Unknown => '?',
    }
}

fn slot_text(slot: Slot) -> &'static str {
    match slot {
        Slot::On => "світло є",
        Slot::Off => "світла немає",
        Slot::Unknown => "немає даних",
    }
}
