use super::*;
use anyhow::{Context, Result, ensure};
use global_hotkey::hotkey::HotKey;
use std::str::FromStr;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const APP_ID: &str = "io.github.gao1010323691.kirislint";
pub static AUTO_SAVE: AtomicBool = AtomicBool::new(true);
struct Keys {
    manager: GlobalHotKeyManager,
    hotkey: Option<HotKey>,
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
pub fn install(root: &Path, ui: &Overlay) -> Result<()> {
    let dir = config(root);
    let file = dir.join("shortcuts.json");
    let doc: serde_json::Value = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            serde_json::json!({"version":1,"bindings":{}})
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(
        doc["version"] == 1 && doc["bindings"].is_object(),
        "Unsupported shortcut settings"
    );
    let legacy = fs::read_to_string(dir.join("capture-shortcut.txt")).ok();
    let default = if std::env::var_os("KIRI_DEV_LIBRARY").is_some() {
        "Control+Alt+KeyK"
    } else if cfg!(target_os = "macos") {
        "Super+Shift+KeyA"
    } else {
        "Control+Shift+KeyA"
    };
    let binding = match doc["bindings"].get("capture") {
        Some(v) => v.as_str(),
        None => Some(legacy.as_deref().unwrap_or(default)),
    };
    let manager = GlobalHotKeyManager::new()?;
    let weak = ui.as_weak();
    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        if ev.state() == HotKeyState::Pressed {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if KEYS.with_borrow(|s| {
                    s.as_ref()
                        .and_then(|k| k.hotkey)
                        .is_some_and(|h| h.id() == ev.id())
                }) {
                    ui.invoke_start();
                }
            });
        }
    }));
    let hotkey = binding.map(|s| HotKey::from_str(s.trim())).transpose()?;
    if let Some(key) = hotkey {
        manager.register(key)?;
    }
    AUTO_SAVE.store(
        doc["nativeAutoSave"].as_bool().unwrap_or(true),
        Ordering::Release,
    );
    KEYS.with_borrow_mut(|s| {
        *s = Some(Keys {
            manager,
            hotkey,
            file,
            document: doc,
        })
    });
    Ok(())
}
pub fn current() -> String {
    KEYS.with_borrow(|s| {
        s.as_ref()
            .and_then(|k| k.hotkey)
            .map(|k| k.into_string())
            .unwrap_or_default()
    })
}
pub fn apply(value: &str, save: bool) -> Result<()> {
    let new = if value.trim().is_empty() {
        None
    } else {
        Some(value.trim().parse::<HotKey>()?)
    };
    KEYS.with_borrow_mut(|s| {
        let k = s.as_mut().context("快捷键未初始化")?;
        let mut doc = k.document.clone();
        if let Some(key) = new {
            for (action, binding) in doc["bindings"].as_object().unwrap() {
                ensure!(
                    action == "capture"
                        || binding.as_str().and_then(|v| v.parse::<HotKey>().ok()) != Some(key),
                    "快捷键与 {action} 冲突"
                );
            }
        }
        let changed = new != k.hotkey;
        if changed && let Some(key) = new {
            k.manager.register(key)?;
        }
        doc["bindings"]["capture"] = serde_json::json!(new.map(|h| h.into_string()));
        doc["nativeAutoSave"] = save.into();
        let result = (|| -> Result<()> {
            let mut temp = tempfile::NamedTempFile::new_in(k.file.parent().unwrap())?;
            temp.write_all(&serde_json::to_vec_pretty(&doc)?)?;
            temp.as_file().sync_all()?;
            temp.persist(&k.file)?;
            Ok(())
        })();
        if result.is_err() {
            if changed && let Some(key) = new {
                let _ = k.manager.unregister(key);
            }
            return result;
        }
        if changed && let Some(old) = k.hotkey {
            let _ = k.manager.unregister(old);
        }
        k.hotkey = new;
        k.document = doc;
        AUTO_SAVE.store(save, Ordering::Release);
        Ok(())
    })
}
