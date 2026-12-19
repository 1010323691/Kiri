// A single per-user inbox. No listening network socket, images or arguments.
// Rotate the destination each launch, so a stale stop cannot hit a new session.
use super::*;
use anyhow::{Context, Result, ensure};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Library,
    Capture,
    Record,
    Ocr,
    Qr,
    Toggle,
    Stop,
    FinishScroll,
    CancelScroll,
    Quit,
}
use Command::*;
const FLAGS: [(&str, Command); 8] = [
    ("--library", Library),
    ("--capture", Capture),
    ("--record", Record),
    ("--ocr", Ocr),
    ("--toggle-recording-pause", Toggle),
    ("--stop-recording", Stop),
    ("--finish-scroll-capture", FinishScroll),
    ("--cancel-scroll-capture", CancelScroll),
];
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Command>> {
    let mut command = None;
    for arg in args {
        if arg == "--autostart" || arg.starts_with("-psn_") {
            continue;
        }
        let (_, c) = FLAGS
            .iter()
            .find(|(flag, _)| *flag == arg)
            .context("Unknown Kiri command")?;
        ensure!(command.replace(*c).is_none(), "Specify only one command");
    }
    Ok(command)
}
thread_local! {static NEXT:std::cell::Cell<Option<Command>>=const{std::cell::Cell::new(None)};}
pub fn clear() {
    NEXT.set(None);
}
pub fn mode() -> i32 {
    match NEXT.get() {
        Some(Record) => 1,
        Some(Ocr) => 2,
        _ => 0,
    }
}
pub fn choose(mode: i32) {
    NEXT.set(Some(match mode {
        1 => Record,
        2 => Ocr,
        _ => Capture,
    }));
}
pub fn selected(ui: &Overlay) {
    match NEXT.take() {
        Some(Record) => ui.invoke_action("record".into()),
        Some(Qr) => ui.invoke_action("qr".into()),
        Some(Ocr) => ui.invoke_action("ocr".into()),
        _ => {}
    }
}
pub fn run(ui: &Overlay, cmd: Command) {
    match cmd {
        Library => library::open(ui),
        Capture | Record | Ocr | Qr => {
            if session::active() || desktop(|d| d.loading || d.active.is_some()) {
                return;
            }
            NEXT.set(Some(cmd));
            ui.invoke_start();
        }
        Toggle => session::control("toggle-record"),
        Stop => session::control("stop-record"),
        FinishScroll => session::control("finish-scroll"),
        CancelScroll => session::control("cancel"),
        Quit => {
            if session::active() {
                library::error("请先结束录屏或长图会话".into());
            } else if library::exporting() {
                library::error("导出中，请先取消或等待完成".into());
            } else if photo::can_leave() && movie::can_leave() {
                let _ = slint::quit_event_loop();
            }
        }
    }
}
pub fn tray(ui: &Overlay, index: usize) {
    if matches!(index, 2 | 3 | 8) {
        session::control(if index == 3 { "finish" } else { "pause" });
        return;
    }
    if let Some(&cmd) = [
        Library,
        Capture,
        Toggle,
        Stop,
        CancelScroll,
        Quit,
        Record,
        Ocr,
    ]
    .get(index)
    {
        run(ui, cmd);
    }
}
#[cfg(not(target_os = "macos"))]
pub const MENU: [(&str, usize); 8] = [
    ("打开素材库", 0),
    ("截图", 1),
    ("录屏", 6),
    ("文字识别", 7),
    ("暂停 / 继续", 2),
    ("结束并保存", 3),
    ("取消长图", 4),
    ("退出 Kiri Slint", 5),
];

pub struct Owner {
    _lock: fs::File,
    _watch: RecommendedWatcher,
    inbox: PathBuf,
    endpoint: PathBuf,
}
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.endpoint);
        let _ = fs::remove_dir(&self.inbox);
    }
}
fn deliver(root: &Path, cmd: Command) -> Result<()> {
    let index = FLAGS
        .iter()
        .position(|(_, v)| *v == cmd)
        .context("Invalid command")?;
    for _ in 0..50 {
        if let Ok(text) = fs::read_to_string(root.join("native.endpoint"))
            && let Ok(id) = Uuid::parse_str(&text)
            && let Ok(mut file) = fs::File::create_new(
                root.join(id.to_string())
                    .join(format!("{index}-{}", Uuid::new_v4())),
            )
        {
            use std::io::Write;
            file.flush()?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    anyhow::bail!("Kiri Slint is running but not accepting commands")
}
fn drain(dir: &Path) -> Vec<Command> {
    let Ok(entries) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut files = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let (idx, id) = name.split_once('-')?;
            Uuid::parse_str(id).ok()?;
            let (_, command) = *FLAGS.get(idx.parse::<usize>().ok()?)?;
            let time = entry.metadata().ok()?.created().ok();
            Some((time, path, command))
        })
        .collect::<Vec<_>>();
    files.sort_by_key(|e| e.0);
    files
        .into_iter()
        .filter_map(|(_, p, c)| fs::remove_file(p).is_ok().then_some(c))
        .collect()
}
pub fn claim(
    dir: &Path,
    cmd: Option<Command>,
) -> Result<Option<(Owner, std::sync::mpsc::Receiver<Command>)>> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("native.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            if let Some(c) = cmd {
                deliver(dir, c)?;
            }
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    }
    let id = Uuid::new_v4().to_string();
    let inbox = dir.join(&id);
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let mut builder = builder;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&inbox)?;
    let endpoint = dir.join("native.endpoint");
    let source = inbox.clone();
    let (send, rx) = std::sync::mpsc::channel();
    let mut watch = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok() {
            for command in drain(&source) {
                let _ = send.send(command);
            }
        }
    })?;
    watch.watch(&inbox, RecursiveMode::NonRecursive)?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    fs::write(tmp.path(), id)?;
    tmp.persist(&endpoint)?;
    Ok(Some((
        Owner {
            _lock: lock,
            _watch: watch,
            inbox,
            endpoint,
        },
        rx,
    )))
}
#[test]
fn single_instance_forwards_only_explicit_actions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(parse(["--record".to_owned(), "--ocr".to_owned()]).is_err());
    assert!(parse(["malformed--capture".to_owned()]).is_err());
    let (owner, rx) = claim(dir.path(), None)?.unwrap();
    for (flag, cmd) in FLAGS {
        let parsed = parse([flag.to_owned()])?;
        assert!(claim(dir.path(), parsed)?.is_none());
        assert_eq!(rx.recv_timeout(Duration::from_secs(3))?, cmd);
    }
    let stale = owner.inbox.clone();
    drop(owner);
    let (_current, rx) = claim(dir.path(), None)?.unwrap();
    fs::create_dir_all(&stale)?;
    fs::write(stale.join(format!("5-{}", Uuid::new_v4())), [])?;
    assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
    Ok(())
}
