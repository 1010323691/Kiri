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
thread_local! {static KEYS:RefCell<Option<Keys>>=const{RefCell::new(None)};}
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
pub fn install(root: &Path, ui: &Overlay) -> Result<()> {
    let dir = config(root);
    let file = dir.join("shortcuts.json");
    let doc = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({"version":1,"bindings":{}})
        }
        Err(e) => return Err(e.into()),
    };
    locale::load(ui, doc["nativeLanguage"].as_str().unwrap_or("zh-Hans"));
    let legacy = fs::read_to_string(dir.join("capture-shortcut.txt")).ok();
    let bindings = configured(
        &doc,
        legacy.as_deref(),
        std::env::var_os("KIRI_DEV_LIBRARY").is_some(),
    )?;
    let weak = ui.as_weak();
    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let cmd = KEYS.with_borrow_mut(|slot| {
                let keys = slot.as_mut()?;
                if ev.state() != HotKeyState::Pressed {
                    keys.held.remove(&ev.id());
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
    ui.set_language_choice(locale::current());
    let [a, b, c, d, e, f] = KEYS
        .with_borrow(|s| s.as_ref().map(|k| k.bindings).unwrap_or_default())
        .map(|h| slint::SharedString::from(h.map(HotKey::into_string).unwrap_or_default()));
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
