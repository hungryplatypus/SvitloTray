//! Встановлення програми для поточного користувача та її видалення, без прав адміністратора.

use std::{
    env, fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use windows::Win32::{
    Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0, WPARAM},
    System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
            IPersistFile,
        },
        Threading::{
            CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
            WaitForSingleObject,
        },
    },
    UI::{
        Shell::{IShellLinkW, ShellLink},
        WindowsAndMessaging::{
            FindWindowW, GetWindowThreadProcessId, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO,
            MessageBoxW, PostMessageW, WM_CLOSE,
        },
    },
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use super::{MAIN_CLASS, autostart, registry};

const EXE: &str = "svitlo-tray.exe";
/// Запис у «Параметри → Програми → Інстальовані програми».
const UNINSTALL: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SvitloTray");
/// Скільки чекати, поки запущена програма закриється сама.
const STOP_TIMEOUT_MS: u32 = 3_000;

/// Куди встановлюється програма: `%LOCALAPPDATA%\Programs\SvitloTray\svitlo-tray.exe`.
pub fn installed_exe() -> Result<PathBuf, String> {
    Ok(env_dir("LOCALAPPDATA")?.join("Programs\\SvitloTray").join(EXE))
}

/// Чи є вже встановлена копія.
pub fn is_installed() -> bool {
    installed_exe().is_ok_and(|exe| exe.exists())
}

/// Встановлює або оновлює програму з вмістом `app` і одразу запускає її.
pub fn install(app: &[u8], autostart: bool) -> Result<(), String> {
    let exe = installed_exe()?;
    let dir = exe.parent().ok_or("некоректний шлях встановлення")?;

    stop_running()?;
    write_exe(&exe, app).map_err(|e| format!("Не вдалося записати {}: {e}", exe.display()))?;
    create_shortcut(&exe).map_err(|e| format!("Не вдалося створити ярлик: {}", e.message()))?;
    register(&exe, app.len())?;
    if autostart {
        autostart::enable(&exe)?;
    } else {
        autostart::disable()?;
    }
    Command::new(&exe).current_dir(dir).spawn().map_err(|e| format!("Не вдалося запустити програму: {e}"))?;
    Ok(())
}

/// Видаляє програму. Налаштування в `%APPDATA%\SvitloTray` лишаються.
pub fn uninstall(quiet: bool) -> Result<(), String> {
    let question = w!("Видалити SvitloTray з цього комп'ютера?");
    if !quiet && unsafe { MessageBoxW(None, question, w!("SvitloTray"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
        return Ok(());
    }

    stop_running()?;
    autostart::disable()?;
    ignore_missing(fs::remove_file(shortcut_path()?)).map_err(|e| format!("Не вдалося видалити ярлик: {e}"))?;
    let leftover = remove_exe(&installed_exe()?).map_err(|e| format!("Не вдалося видалити файли: {e}"))?;
    // Запис зникає останнім: якщо щось не вдалося, видалення можна повторити з «Параметрів».
    registry::delete_key(UNINSTALL)?;

    if !quiet {
        let done = w!("SvitloTray видалено.");
        unsafe { MessageBoxW(None, done, w!("SvitloTray"), MB_OK | MB_ICONINFORMATION) };
    }
    if let Some(file) = leftover {
        delete_after_exit(&file);
    }
    Ok(())
}

/// Закриває запущену програму, звідки б її не було запущено.
fn stop_running() -> Result<(), String> {
    while let Ok(hwnd) = unsafe { FindWindowW(MAIN_CLASS, None) } {
        let mut id = 0;
        let stopped = unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut id));
            let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, id) else {
                // Або вже завершилася, або працює з вищими правами.
                if FindWindowW(MAIN_CLASS, None).is_err() {
                    break;
                }
                return Err("Не вдалося зупинити SvitloTray. Закрийте програму й спробуйте ще раз.".into());
            };
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            let mut stopped = WaitForSingleObject(process, STOP_TIMEOUT_MS) == WAIT_OBJECT_0;
            if !stopped {
                let _ = TerminateProcess(process, 1);
                stopped = WaitForSingleObject(process, STOP_TIMEOUT_MS) == WAIT_OBJECT_0;
            }
            let _ = CloseHandle(process);
            stopped
        };
        if !stopped {
            return Err("SvitloTray не відповідає. Закрийте програму й спробуйте ще раз.".into());
        }
    }
    Ok(())
}

/// Пише через тимчасовий файл, щоб збій не залишив пошкодженої програми.
fn write_exe(exe: &Path, app: &[u8]) -> io::Result<()> {
    if let Some(dir) = exe.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = exe.with_extension("new");
    fs::write(&new, app)?;
    retry(|| fs::rename(&new, exe))
}

/// Видаляє програму та її папку. Windows не дає видалити файл, з якого працює поточний процес,
/// зате дозволяє перемістити: тоді повертає його нове розташування.
fn remove_exe(exe: &Path) -> io::Result<Option<PathBuf>> {
    let temp = env::temp_dir();
    // Поточна папка процесу теж не видаляється.
    let _ = env::set_current_dir(&temp);

    let same = |path: PathBuf| fs::canonicalize(path).ok() == fs::canonicalize(exe).ok();
    let leftover = if exe.exists() && env::current_exe().is_ok_and(same) {
        let moved = temp.join(format!("svitlo-tray-{}.exe", std::process::id()));
        fs::rename(exe, &moved)?;
        Some(moved)
    } else {
        retry(|| ignore_missing(fs::remove_file(exe)))?;
        None
    };
    ignore_missing(fs::remove_file(exe.with_extension("new")))?;
    if let Some(dir) = exe.parent() {
        // Лише порожню: чужі файли, якщо вони там є, не чіпаємо.
        let _ = retry(|| ignore_missing(fs::remove_dir(dir)));
    }
    Ok(leftover)
}

/// Доручає командному рядку видалити файл, щойно завершиться поточний процес.
fn delete_after_exit(file: &Path) {
    let Ok(system) = env_dir("SystemRoot").map(|root| root.join("System32")) else { return };
    let file = file.display();
    let script = format!(
        "/d /c for /l %i in (1,1,30) do @if exist \"{file}\" (del /f /q \"{file}\" & ping -n 2 127.0.0.1 >nul)"
    );
    // Якщо не вийде, у тимчасовій папці просто лишиться один файл.
    let _ = Command::new(system.join("cmd.exe"))
        .raw_arg(script)
        .current_dir(system)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
}

/// Додає програму до переліку встановлених.
fn register(exe: &Path, size: usize) -> Result<(), String> {
    let path = exe.display();
    let dir = exe.parent().unwrap_or(exe).display();
    let strings = [
        (w!("DisplayName"), "SvitloTray".to_string()),
        (w!("DisplayVersion"), env!("CARGO_PKG_VERSION").to_string()),
        (w!("Publisher"), "hungryplatypus".to_string()),
        (w!("DisplayIcon"), path.to_string()),
        (w!("InstallLocation"), dir.to_string()),
        (w!("URLInfoAbout"), env!("CARGO_PKG_REPOSITORY").to_string()),
        (w!("UninstallString"), format!("\"{path}\" --uninstall")),
        (w!("QuietUninstallString"), format!("\"{path}\" --uninstall --quiet")),
    ];
    for (name, value) in strings {
        registry::set_string(UNINSTALL, name, &value)?;
    }
    for (name, value) in [(w!("EstimatedSize"), size as u32 / 1024), (w!("NoModify"), 1), (w!("NoRepair"), 1)] {
        registry::set_dword(UNINSTALL, name, value)?;
    }
    Ok(())
}

/// Ярлик у меню «Пуск».
fn shortcut_path() -> Result<PathBuf, String> {
    Ok(env_dir("APPDATA")?.join("Microsoft\\Windows\\Start Menu\\Programs\\SvitloTray.lnk"))
}

fn create_shortcut(exe: &Path) -> windows::core::Result<()> {
    let invalid = |e: String| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e);
    let path = shortcut_path().map_err(invalid)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // Об'єкти COM мають зникнути раніше, ніж CoUninitialize.
        let result = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe))?;
            link.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(exe)))?;
            link.SetDescription(w!("Графік відключень електроенергії"))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(path.as_path()), true)
        })();
        CoUninitialize();
        result
    }
}

fn env_dir(name: &str) -> Result<PathBuf, String> {
    env::var_os(name).map(PathBuf::from).ok_or_else(|| format!("Не задано змінну середовища {name}"))
}

/// Відсутність файлу під час видалення не є помилкою.
fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Повторює дію до двох секунд: щойно закритий файл ще може тримати антивірус.
fn retry(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..10 {
        if action().is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    action()
}
