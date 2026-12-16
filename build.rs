//! Вбудовує в `.exe` маніфест і значок засобами лінкера MSVC, без додаткових крейтів.

use std::{env, fs, path::PathBuf};

const ICON: &str = "res/icon.ico";
const MANIFEST: &str = "res/app.manifest";

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=build.rs");

    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", root.join(MANIFEST).display());

    println!("cargo:rerun-if-changed={ICON}");
    let resources = out.join("icon.res");
    fs::write(&resources, icon_resources(&fs::read(root.join(ICON)).unwrap())).unwrap();
    println!("cargo:rustc-link-arg-bins={}", resources.display());

    if env::var_os("CARGO_FEATURE_INSTALLER").is_some() {
        configure_installer(&out);
    }
}

/// Готує вбудовування програми в установщик: шлях до неї задає `SVITLO_TRAY_EXE`.
fn configure_installer(out: &std::path::Path) {
    println!("cargo:rerun-if-env-changed=SVITLO_TRAY_EXE");
    let payload = out.join("payload.bin");
    match env::var_os("SVITLO_TRAY_EXE").map(PathBuf::from) {
        Some(exe) => {
            println!("cargo:rerun-if-changed={}", exe.display());
            fs::copy(&exe, &payload).expect("не вдалося прочитати файл із SVITLO_TRAY_EXE");
        }
        // Досить для cargo check і clippy; запущений установщик пояснить, чого бракує.
        None => fs::write(&payload, []).unwrap(),
    }
    println!("cargo:rustc-env=SVITLO_TRAY_PAYLOAD={}", payload.display());
    // Шоста версія стандартних елементів потрібна, щоб малювати їх у власному стилі.
    println!(
        "cargo:rustc-link-arg-bin=SvitloTray-Setup=/MANIFESTDEPENDENCY:type='win32' \
         name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' \
         publicKeyToken='6595b64144ccf1df' language='*'"
    );
}

/// Перетворює `.ico` на скомпільовані ресурси (`.res`), які розуміє лінкер: кожне зображення
/// стає окремим ресурсом `RT_ICON`, а їхній перелік — групою `RT_GROUP_ICON` з номером 1.
fn icon_resources(ico: &[u8]) -> Vec<u8> {
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut res = resource(0, 0, &[]); // обов'язковий порожній запис на початку файлу
    let mut group = ico[..6].to_vec();
    for id in 1..=count {
        let entry = &ico[6 + 16 * (usize::from(id) - 1)..][..16];
        let field = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
        let (size, offset) = (field(8), field(12));
        res.extend(resource(RT_ICON, id, &ico[offset..offset + size]));
        // У групі замість зміщення у файлі стоїть номер ресурсу.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    res.extend(resource(RT_GROUP_ICON, 1, &group));
    res
}

/// Один запис `.res`: заголовок на 32 байти та дані, вирівняні до чотирьох.
fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    const MOVEABLE_PURE: u16 = 0x30;
    let flags = if kind == 0 { 0 } else { MOVEABLE_PURE };
    let mut out = Vec::new();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for number in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(number.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes()); // версія даних
    out.extend(flags.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // мова: нейтральна
    out.extend([0; 8]); // версія та характеристики
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}
