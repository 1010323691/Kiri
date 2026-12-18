//! Single private child. Keep the frozen frame visible until the editor has painted.
use crate::capture::CapturedDisplay;
use std::sync::atomic::{AtomicU8, Ordering};

use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{mpsc, Mutex},
    time::Duration,
};
// The helper can abandon a handoff even while the host is creating the
// WebView. Keep aborts out of the request/response stream.
static ABORT: std::sync::LazyLock<tokio::sync::watch::Sender<Option<uuid::Uuid>>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(None).0);
pub fn aborts() -> tokio::sync::watch::Receiver<Option<uuid::Uuid>> {
    ABORT.subscribe()
}

static FAILURES: AtomicU8 = AtomicU8::new(0);

pub enum Intent {
    Cancel,
    Edit(Option<[u32; 4]>),
    Done([u32; 4]),
}
struct Engine {
    mapping: Option<kiri_frame::Mapping>,
    holding: Option<(uuid::Uuid, std::time::Instant)>,
    child: Child,
    lines: mpsc::Receiver<String>,
}
impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
fn path() -> Option<std::path::PathBuf> {
    let name = format!("kiri-slint-capture{}", std::env::consts::EXE_SUFFIX);
    let sibling = std::env::current_exe().ok()?.with_file_name(&name);
    if sibling.is_file() {
        return Some(sibling);
    }
    #[cfg(debug_assertions)]
    {
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../native-capture/target/debug")
            .join(name);
        if dev.is_file() {
            return Some(dev);
        }
    }
    None
}
pub fn enabled() -> bool {
    FAILURES.load(Ordering::Relaxed) < 2
        && std::env::var("KIRI_CAPTURE_ENGINE").as_deref() != Ok("webview")
        && path().is_some()
}
pub fn warm() {
    if enabled() {
        std::thread::spawn(|| {
            let mut worker = ENGINE.lock().unwrap();
            if worker.is_none() {
                *worker = start().ok()
            }
        });
    }
}
fn start() -> Result<Engine> {
    let cpu = FAILURES.load(Ordering::Relaxed) > 0
        || std::env::var("KIRI_CAPTURE_ENGINE").as_deref() == Ok("software");
    Engine::new(cpu).or_else(|e| if cpu { Err(e) } else { Engine::new(true) })
}
impl Engine {
    fn new(cpu: bool) -> Result<Self> {
        let mut command = Command::new(path().context("missing Slint helper")?);
        // AppKit can composite the previous Metal drawable before the next
        // present. Retire the surface on hide, keeping the helper process warm.
        #[cfg(target_os = "macos")]
        command.env("SLINT_DESTROY_WINDOW_ON_HIDE", "1");
        if cpu {
            command.arg("--cpu");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(id) = line.strip_suffix(" abort").and_then(|s| s.parse().ok()) {
                    ABORT.send_replace(Some(id));
                    continue;
                }
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut engine = Self {
            child,
            lines,
            mapping: None,
            holding: None,
        };
        ensure!(
            engine.lines.recv_timeout(Duration::from_secs(4))? == "ready",
            "helper did not start"
        );
        let key = uuid::Uuid::new_v4().simple().to_string();
        let key = &key[..24];
        if let Ok(mut mapping) = kiri_frame::Mapping::open(key, true) {
            writeln!(
                engine.child.stdin.as_mut().unwrap(),
                "{}",
                serde_json::json!({"map":key})
            )?;
            let ack = engine.lines.recv_timeout(Duration::from_secs(2))?;
            mapping.seal();
            if ack == "mapped" {
                engine.mapping = Some(mapping);
            } else {
                ensure!(ack == "pipe");
            }
        }
        Ok(engine)
    }
    fn capture(
        &mut self,
        id: uuid::Uuid,
        d: &CapturedDisplay,
        on_shown: impl FnOnce(),
    ) -> Result<Intent> {
        let frame = d.rgba.as_ref().context("missing frame")?;
        let (w, h) = frame.dimensions();
        ensure!(u64::from(w) * u64::from(h) <= 67108864);
        let sx = w as f64 / d.screen_frame.width;
        let sy = h as f64 / d.screen_frame.height;
        let (x, y) = d
            .display_identity
            .as_ref()
            .map(|v| (v.physical_x, v.physical_y))
            .unwrap_or((d.screen_frame.x as i32, d.screen_frame.y as i32));
        let windows: Vec<_> = d
            .window_rects
            .iter()
            .map(|r| {
                [
                    (r.x * sx).round() as i32,
                    (r.y * sy).round() as i32,
                    (r.width * sx).round() as i32,
                    (r.height * sy).round() as i32,
                ]
            })
            .collect();
        let id = id.to_string();
        let input = self.child.stdin.as_mut().unwrap();
        let start = std::time::Instant::now();
        let shared = self.mapping.is_some() && frame.as_raw().len() <= kiri_frame::CAPACITY;
        if shared {
            self.mapping.as_mut().unwrap().write(frame.as_raw());
        }
        writeln!(
            input,
            "{}",
            serde_json::json!({"shared":shared,"id":id,"w":w,"h":h,"x":x,"y":y,"windows":windows})
        )?;
        if !shared {
            input.write_all(frame.as_raw())?;
        }
        input.flush()?;
        let shown = self.lines.recv_timeout(Duration::from_secs(4))?;
        if shared {
            self.mapping.as_mut().unwrap().clear(frame.as_raw().len());
        }
        ensure!(shown == format!("{id} shown"));
        log::info!("native capture window requested in {:?}", start.elapsed());
        on_shown();
        loop {
            let line = self.lines.recv()?;
            let mut fields = line.split_whitespace();
            ensure!(fields.next() == Some(id.as_str()));
            let action = fields.next().context("missing action")?;
            if action == "cancel" {
                return Ok(Intent::Cancel);
            }
            if action == "color" {
                let color = fields.next().context("missing color")?;
                ensure!(
                    color.len() == 7
                        && color.starts_with('#')
                        && color[1..].bytes().all(|c| c.is_ascii_hexdigit())
                );
                let _ = crate::platform::write_text_to_clipboard(color);
                continue;
            }
            let rect: [u32; 4] = fields
                .map(str::parse)
                .collect::<Result<Vec<_>, _>>()?
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid rectangle"))?;
            let [a, b, c, e] = rect;
            ensure!(a <= w && b <= h && c <= w - a && e <= h - b);
            let valid = c >= 3 && e >= 3;
            return match action {
                "edit" => Ok(Intent::Edit(valid.then_some(rect))),
                "done" if valid => Ok(Intent::Done(rect)),
                _ => anyhow::bail!("invalid action"),
            };
        }
    }
}
pub fn select(id: uuid::Uuid, d: &CapturedDisplay, on_shown: impl FnOnce()) -> Result<Intent> {
    let mut worker = ENGINE.lock().unwrap();
    if worker.is_none() {
        *worker = Some(start().inspect_err(|_| {
            FAILURES.fetch_add(1, Ordering::Relaxed);
        })?);
    }
    let engine = worker.as_mut().unwrap();
    let result = engine.capture(id, d, on_shown);
    if matches!(result, Ok(Intent::Edit(_))) {
        engine.holding = Some((id, std::time::Instant::now()));
    }
    if result.is_err() {
        worker.take();
        FAILURES.fetch_add(1, Ordering::Relaxed);
    } else {
        FAILURES.store(0, Ordering::Relaxed);
    }
    result
}

// Never wait for a different in-flight selection on the UI thread.
pub fn dismiss(id: uuid::Uuid) -> Option<String> {
    let mut worker = ENGINE.try_lock().ok()?;
    let engine = worker.as_mut()?;
    let (active, released) = engine.holding?;
    if active != id {
        return None;
    }
    engine.holding = None;
    let reply = (|| -> Result<String> {
        writeln!(
            engine.child.stdin.as_mut().unwrap(),
            "{}",
            serde_json::json!({"dismiss":id})
        )?;
        let line = engine.lines.recv_timeout(Duration::from_millis(350))?;
        let action = line
            .strip_prefix(&format!("{id} hidden "))
            .context("unexpected dismissal")?;
        ensure!(matches!(action, "none" | "cancel" | "done"));
        Ok(action.to_owned())
    })();
    match reply {
        Ok(action) => {
            log::info!("native overlay handed off in {:?}", released.elapsed());
            Some(action)
        }
        Err(error) => {
            log::warn!("discarding unresponsive native overlay: {error}");
            worker.take();
            Some("cancel".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_mapping_is_exclusive_and_cleared_after_ack() {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let key = &id[..24];
        let mut parent = kiri_frame::Mapping::open(key, true).unwrap();
        assert!(kiri_frame::Mapping::open(key, true).is_err());
        let mut child = kiri_frame::Mapping::open(key, false).unwrap();
        parent.seal();
        #[cfg(unix)]
        assert!(kiri_frame::Mapping::open(key, false).is_err());
        let mut output = [0; 4];
        parent.write(&[18, 42, 249, 255]);
        child.read(&mut output);
        assert_eq!(output, [18, 42, 249, 255]);
        parent.clear(4);
        child.read(&mut output);
        assert_eq!(output, [0; 4]);
    }
}
