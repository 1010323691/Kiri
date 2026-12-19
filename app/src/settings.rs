use super::*;
use anyhow::{Context, Result, ensure};
use commands::Command;
use global_hotkey::hotkey::HotKey;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
pub const APP_ID: &str = "io.github.gao1010323691.kirislint";
pub static AUTO_SAVE: AtomicBool = AtomicBool::new(true);
const NAMES: [&str; 6] = [
    "capture",
    "record",
    "ocr",
    "library",
    "recordingPauseResume",
    "recordingStop",
];
const ACTIONS: [Command; 6] = [
    Command::Capture,
    Command::Record,
    Command::Ocr,
    Command::Library,
    Command::Toggle,
    Command::Stop,
];
type Bindings = [Option<HotKey>; 6];
struct Keys {
    manager: GlobalHotKeyManager,
    bindings: Bindings,
    registered: Bindings,
    held: std::collections::HashSet<u32>,
    recording: bool,
    file: PathBuf,
    document: serde_json::Value,
}
pub static INDEX_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static INDEX: AtomicBool = AtomicBool::new(false);
/// Local translation in the recognition window. On unless turned off.
pub static TRANSLATE: AtomicBool = AtomicBool::new(true);
thread_local! {static DIR:RefCell<PathBuf>=Default::default();static KEYS:RefCell<Option<Keys>>=const{RefCell::new(None)};}
pub fn config(root: &Path) -> PathBuf {
    if kiri_core::core::library::AssetLibrary::default_root_url().as_deref() == Some(root) {
        dirs::config_dir()
            .expect("configuration directory")
            .join(APP_ID)
    } else {
        root.join(".native-config")
    }
}
fn parse(values: [String; 6]) -> Result<Bindings> {
    let mut keys = [None; 6];
    for (i, v) in values.iter().enumerate() {
        if v.trim().is_empty() {
            continue;
        }
        let key = v
            .trim()
            .parse::<HotKey>()
            .with_context(|| format!("无法识别快捷键 {}", v))?;
        ensure!(!keys.contains(&Some(key)), "快捷键重复 {}", v);
        keys[i] = Some(key);
    }
    Ok(keys)
}
fn configured(doc: &serde_json::Value, legacy: Option<&str>, dev: bool) -> Result<Bindings> {
    ensure!(
        doc["version"] == 1 && doc["bindings"].is_object(),
        "不支持的快捷键配置"
    );
    let primary = if cfg!(target_os = "macos") {
        "Super"
    } else {
        "Control"
    };
    let defaults = ["A", "R", "O", "L", "P", "S"];
    parse(std::array::from_fn(|i| {
        if let Some(value) = doc["bindings"].get(NAMES[i]) {
            return value.as_str().unwrap_or_default().to_string();
        }
        if i == 0 {
            if let Some(value) = legacy {
                return value.to_string();
            }
            if dev {
                return "Control+Alt+KeyK".into();
            }
        } else if dev {
            return String::new();
        }
        let alt = if i == 0 { "" } else { "Alt+" };
        format!("{primary}+Shift+{alt}Key{}", defaults[i])
    }))
}
impl Keys {
    fn replace(&mut self, mut next: Bindings) -> Result<()> {
        if !self.recording {
            next[4] = None;
            next[5] = None;
        }
        let mut added = vec![];
        for key in next
            .iter()
            .flatten()
            .filter(|key| !self.registered.contains(&Some(**key)))
        {
            if let Err(e) = self.manager.register(*key) {
                for k in added {
                    let _ = self.manager.unregister(k);
                }
                anyhow::bail!("快捷键 {} 注册失败，可能已被占用 · {e}", key.into_string());
            }
            added.push(*key);
        }
        let mut removed = vec![];
        for key in self
            .registered
            .iter()
            .flatten()
            .filter(|key| !next.contains(&Some(**key)))
        {
            if let Err(e) = self.manager.unregister(*key) {
                for k in added {
                    let _ = self.manager.unregister(k);
                }
                for k in removed {
                    let _ = self.manager.register(k);
                }
                return Err(e.into());
            }
            removed.push(*key);
        }
        self.registered = next;
        self.held.clear();
        Ok(())
    }
}
// Carbon delivers hotkeys even if the capture panel loses keyboard focus.
// Snapshot the ticket before queuing the event so a late Esc can't close
// the next capture. Never unregister a shortcut owned by the user's bindings.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum EscapeTarget {
    Overlay(Ticket),
    Scroll(uuid::Uuid),
}
#[cfg(target_os = "macos")]
static ESCAPE: std::sync::Mutex<Option<(EscapeTarget, bool)>> = std::sync::Mutex::new(None);

#[cfg(target_os = "macos")]
fn escape_key() -> HotKey {
    HotKey::new(None, global_hotkey::hotkey::Code::Escape)
}

#[cfg(target_os = "macos")]
pub fn bind_escape(id: Ticket) {
    bind_target(EscapeTarget::Overlay(id));
}
#[cfg(target_os = "macos")]
pub fn bind_scroll_escape() {
    bind_target(EscapeTarget::Scroll(uuid::Uuid::new_v4()));
}
#[cfg(target_os = "macos")]
fn bind_target(id: EscapeTarget) {
    KEYS.with_borrow(|slot| {
        let Some(keys) = slot else { return };
        let key = escape_key();
        let owned = !keys.registered.contains(&Some(key));
        if owned && keys.manager.register(key).is_err() {
            // Another app may own Escape. Window-local interception still works.
            return;
        }
        *ESCAPE.lock().unwrap() = Some((id, owned));
    });
}

#[cfg(target_os = "macos")]
pub fn unbind_escape() {
    let binding = ESCAPE.lock().unwrap().take();
    if let Some((_, true)) = binding {
        KEYS.with_borrow(|slot| {
            if let Some(keys) = slot {
                let _ = keys.manager.unregister(escape_key());
            }
        });
    }
}

#[cfg(target_os = "macos")]
pub fn dispatch_escape(weak: &slint::Weak<Overlay>) -> bool {
    let binding = *ESCAPE.lock().unwrap();
    if let Some((id, _)) = binding {
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if *ESCAPE.lock().unwrap() != binding {
                return;
            }
            match id {
                EscapeTarget::Overlay(ticket) if desktop(|d| d.sessions.accepts(ticket)) => {
                    close(&ui)
                }
                EscapeTarget::Scroll(_) => session::control("cancel"),
                _ => {}
            }
        });
        return true;
    }
    false
}
pub fn install(root: &Path, ui: &Overlay) -> Result<()> {
    let dir = config(root);
    DIR.replace(dir.clone());
    let file = dir.join("shortcuts.json");
    let doc = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({"version":1,"bindings":{}})
        }
        Err(e) => return Err(e.into()),
    };
    locale::load(ui, doc["nativeLanguage"].as_str().unwrap_or("zh-Hans"));
    INDEX.store(
        doc["nativeIndex"].as_bool().unwrap_or(false),
        Ordering::Release,
    );
    TRANSLATE.store(
        doc["nativeTranslate"].as_bool().unwrap_or(true),
        Ordering::Release,
    );
    #[cfg(target_os = "macos")]
    if doc["nativeDock"] == true {
        library::mac::dock(true);
    }
    let legacy = fs::read_to_string(dir.join("capture-shortcut.txt")).ok();
    let bindings = configured(
        &doc,
        legacy.as_deref(),
        std::env::var_os("KIRI_DEV_LIBRARY").is_some(),
    )?;
    let weak = ui.as_weak();
    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        #[cfg(target_os = "macos")]
        if ev.id() == escape_key().id() && ev.state() == HotKeyState::Pressed {
            if dispatch_escape(&weak) {
                return;
            }
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let cmd = KEYS.with_borrow_mut(|slot| {
                let keys = slot.as_mut()?;
                if ev.state() != HotKeyState::Pressed {
                    keys.held.remove(&ev.id());
                    return None;
                }
                if library::current().is_some_and(|u| {
                    u.get_settings() && u.get_recording_key() >= 0 && u.window().is_visible()
                }) {
                    return None;
                }
                let idx = keys
                    .registered
                    .iter()
                    .position(|h| h.is_some_and(|h| h.id() == ev.id()))?;
                if !keys.held.insert(ev.id()) {
                    return None;
                }
                Some(ACTIONS[idx])
            });
            if let Some(cmd) = cmd {
                commands::run(&ui, cmd);
            }
        });
    }));
    AUTO_SAVE.store(
        doc["nativeAutoSave"].as_bool().unwrap_or(true),
        Ordering::Release,
    );
    let mut keys = Keys {
        manager: GlobalHotKeyManager::new()?,
        bindings,
        registered: [None; 6],
        held: Default::default(),
        recording: false,
        file,
        document: doc,
    };
    let mut errors = vec![];
    for i in 0..4 {
        let mut next = keys.registered;
        next[i] = keys.bindings[i];
        if let Err(e) = keys.replace(next) {
            errors.push(e.to_string());
        }
    }
    KEYS.replace(Some(keys));
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}
pub fn recording(enabled: bool) {
    let result = KEYS.with_borrow_mut(|s| {
        let Some(keys) = s else {
            return Ok(());
        };
        keys.recording = enabled;
        keys.replace(keys.bindings)
    });
    if let Err(e) = result {
        library::error(e.to_string());
    }
}
pub fn populate(ui: &Library) {
    ui.set_index_ocr(INDEX.load(Ordering::Acquire));
    ui.set_translate_ocr(TRANSLATE.load(Ordering::Acquire));
    ui.set_dock(KEYS.with_borrow(|v| v.as_ref().is_some_and(|k| k.document["nativeDock"] == true)));
    ui.set_language_choice(locale::current());
    let [a, b, c, d, e, f] = KEYS
        .with_borrow(|s| s.as_ref().map(|k| k.bindings).unwrap_or_default())
        .map(|h| slint::SharedString::from(h.map(HotKey::into_string).unwrap_or_default()));
    if ui.get_settings() {
        KEYS.with_borrow(|s| {
            if let Some(keys) = s {
                let missing = NAMES
                    .iter()
                    .enumerate()
                    .take(if keys.recording { 6 } else { 4 })
                    .filter_map(|(i, n)| (keys.bindings[i] != keys.registered[i]).then_some(*n))
                    .collect::<Vec<_>>();
                ui.set_info(if missing.is_empty() {
                    "".into()
                } else {
                    format!("快捷键未注册，请重试 {}", missing.join("、")).into()
                });
            }
        });
    }
    let labels = [&a, &b, &c, &d, &e, &f].map(|key| {
        if key.is_empty() {
            return slint::SharedString::from("未设置");
        }
        // Windows and Linux fonts have no ⌘/⇧ glyphs; spell the keys there.
        let mac = cfg!(target_os = "macos");
        key.split('+')
            .map(|part| match (part.to_ascii_lowercase().as_str(), mac) {
                ("super" | "meta" | "command", true) => "⌘",
                ("super" | "meta" | "command", false) => "Win",
                ("shift", true) => "⇧",
                ("shift", false) => "Shift",
                ("control" | "ctrl", true) => "⌃",
                ("control" | "ctrl", false) => "Ctrl",
                ("alt", true) => "⌥",
                ("alt", false) => "Alt",
                _ => part
                    .strip_prefix("Key")
                    .or_else(|| part.strip_prefix("Digit"))
                    .unwrap_or(part),
            })
            .collect::<Vec<_>>()
            .join(if mac { " " } else { "+" })
            .into()
    });
    ui.set_pretty_keys(slint::ModelRc::new(slint::VecModel::from(labels.to_vec())));
    ui.set_shortcut(a);
    ui.set_record_key(b);
    ui.set_ocr_key(c);
    ui.set_library_key(d);
    ui.set_pause_key(e);
    ui.set_stop_key(f);
    ui.set_auto_save(AUTO_SAVE.load(Ordering::Acquire));
}
pub fn apply(ui: &Library) -> Result<()> {
    let save = ui.get_auto_save();
    let new = parse(
        [
            ui.get_shortcut(),
            ui.get_record_key(),
            ui.get_ocr_key(),
            ui.get_library_key(),
            ui.get_pause_key(),
            ui.get_stop_key(),
        ]
        .map(|s| s.to_string()),
    )?;
    KEYS.with_borrow_mut(|s| {
        let k = s.as_mut().context("快捷键服务不可用，原配置已保留")?;
        let mut doc = k.document.clone();
        for (i, key) in new.iter().enumerate() {
            doc["bindings"][NAMES[i]] = serde_json::json!(key.map(HotKey::into_string));
        }
        doc["nativeIndex"] = ui.get_index_ocr().into();
        doc["nativeTranslate"] = ui.get_translate_ocr().into();
        doc["nativeDock"] = ui.get_dock().into();
        doc["nativeAutoSave"] = save.into();
        doc["nativeLanguage"] = locale::code(ui.get_language_choice()).into();
        let mut temp = tempfile::NamedTempFile::new_in(k.file.parent().unwrap())?;
        temp.write_all(&serde_json::to_vec_pretty(&doc)?)?;
        temp.as_file().sync_all()?;
        let previous = k.registered;
        k.replace(new)?;
        if let Err(e) = temp.persist(&k.file) {
            k.replace(previous)?;
            return Err(e.into());
        }
        k.bindings = new;
        k.document = doc;
        AUTO_SAVE.store(save, Ordering::Release);
        TRANSLATE.store(ui.get_translate_ocr(), Ordering::Release);
        if INDEX.swap(ui.get_index_ocr(), Ordering::AcqRel) != ui.get_index_ocr() {
            INDEX_EPOCH.fetch_add(1, Ordering::AcqRel);
        }
        #[cfg(target_os = "macos")]
        library::mac::dock(ui.get_dock());
        locale::set(ui.get_language_choice());
        Ok(())
    })
}
#[test]
fn preserves_unbound_shortcuts_and_rejects_conflicts() {
    let mut doc = serde_json::json!({"version":1,"bindings":{"capture":null,"library":"Alt+KeyL"}});
    let keys = configured(&doc, Some("Ctrl+KeyK"), false).unwrap();
    assert_eq!(keys[0], None);
    assert!(keys[1..].iter().all(Option::is_some));
    doc["bindings"]["ocr"] = "Alt+KeyL".into();
    assert!(configured(&doc, None, false).is_err());
}

pub fn directory() -> PathBuf {
    DIR.with_borrow(Clone::clone)
}
pub fn retry(ui: &Library, reset: bool) -> Result<()> {
    if reset {
        let pick = ui.get_key_target();
        let defaults = configured(
            &serde_json::json!({"version":1,"bindings":{}}),
            None,
            std::env::var_os("KIRI_DEV_LIBRARY").is_some(),
        )?;
        let [a, b, c, d, e, f] = defaults
            .map(|v| slint::SharedString::from(v.map(HotKey::into_string).unwrap_or_default()));
        if pick == 0 || pick == 1 {
            ui.set_shortcut(a);
        }
        if pick == 0 || pick == 2 {
            ui.set_record_key(b);
        }
        if pick == 0 || pick == 3 {
            ui.set_ocr_key(c);
        }
        if pick == 0 || pick == 4 {
            ui.set_library_key(d);
        }
        if pick == 0 || pick == 5 {
            ui.set_pause_key(e);
        }
        if pick == 0 || pick == 6 {
            ui.set_stop_key(f);
        }
        ui.set_info("默认快捷键已填入，保存设置后生效".into());
        return Ok(());
    }
    KEYS.with_borrow_mut(|slot| {
        let keys = slot.as_mut().context("快捷键服务不可用")?;
        let target = ui.get_key_target();
        if (1..=6).contains(&target) {
            let i = (target - 1) as usize;
            ensure!(i < 4 || keys.recording, "暂停和停止键仅在录制期间注册");
            let mut next = keys.registered;
            next[i] = keys.bindings[i];
            keys.replace(next)
        } else {
            keys.replace(keys.bindings)
        }
    })?;
    ui.set_info("快捷键注册成功".into());
    Ok(())
}

pub fn commit(ui: &Library) -> Result<()> {
    let result = apply(ui);
    populate(ui);
    result?;
    ui.set_info("".into());
    Ok(())
}
pub fn set_binding(ui: &Library, index: i32, value: slint::SharedString) {
    match index {
        0 => ui.set_shortcut(value),
        1 => ui.set_record_key(value),
        2 => ui.set_ocr_key(value),
        3 => ui.set_library_key(value),
        4 => ui.set_pause_key(value),
        5 => ui.set_stop_key(value),
        _ => (),
    }
}
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
pub fn listen(ui: &Library, key: PhysicalKey, mods: ModifiersState) -> Result<()> {
    let PhysicalKey::Code(code) = key else {
        return Ok(());
    };
    match code {
        KeyCode::ShiftLeft
        | KeyCode::ShiftRight
        | KeyCode::SuperLeft
        | KeyCode::SuperRight
        | KeyCode::AltLeft
        | KeyCode::AltRight
        | KeyCode::ControlLeft
        | KeyCode::ControlRight => return Ok(()),
        KeyCode::Escape => {
            ui.set_recording_key(-1);
            return Ok(());
        }
        _ => (),
    }
    let mut value = String::new();
    if mods.control_key() {
        value.push_str("Ctrl+");
    }
    if mods.alt_key() {
        value.push_str("Alt+");
    }
    if mods.shift_key() {
        value.push_str("Shift+");
    }
    if mods.super_key() {
        value.push_str("Super+");
    }
    let index = ui.get_recording_key();
    ui.set_recording_key(-1);
    if !(mods.is_empty() && matches!(code, KeyCode::Backspace | KeyCode::Delete)) {
        value.push_str(&format!("{code:?}"));
        if mods.is_empty()
            && !crate::feedback::dialog()
                .set_title("使用单键快捷键？")
                .set_description("在其他应用中输入这个键也会触发 Kiri。")
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                .eq(&rfd::MessageDialogResult::Yes)
        {
            return Ok(());
        }
    }
    set_binding(ui, index, value.into());
    commit(ui)
}
