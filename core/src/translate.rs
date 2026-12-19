//! Local English/Japanese → Simplified Chinese translation.
//!
//! The models run in `kiri-translate`, a separate process started for one
//! request and gone when it answers. This module turns OCR text into that
//! request (merged lines, protected spans), runs the process and rebuilds
//! the text from its answer. It never loads a model.

use anyhow::{Context, Result, anyhow, bail, ensure};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    En,
    Ja,
}
impl Source {
    pub fn code(self) -> &'static str {
        match self {
            Source::En => "en",
            Source::Ja => "ja",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detected {
    Source(Source),
    /// Mostly Han characters without kana: already Chinese.
    Chinese,
    /// No letters to translate.
    Nothing,
}

fn kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9d}')
        && !matches!(c, '\u{30fb}' | '\u{30fc}')
}
fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}
/// Han characters and the CJK punctuation that sits beside them.
fn cjk(c: char) -> bool {
    han(c) || kana(c) || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff60}' | '“' | '”' | '‘' | '’')
}
fn wide(c: char) -> bool {
    cjk(c) || matches!(c, '\u{30fb}' | '\u{30fc}' | '\u{ac00}'..='\u{d7af}')
}

pub fn detect(text: &str) -> Detected {
    let (mut latin, mut hans, mut kanas) = (0usize, 0usize, 0usize);
    for c in text.chars() {
        if c.is_ascii_alphabetic() || matches!(c, '\u{c0}'..='\u{24f}') {
            latin += 1;
        } else if kana(c) {
            kanas += 1;
        } else if han(c) {
            hans += 1;
        }
    }
    let letters = latin + hans + kanas;
    if letters == 0 {
        Detected::Nothing
    } else if kanas >= 2 && kanas * 20 >= hans + kanas {
        Detected::Source(Source::Ja)
    } else if latin * 10 >= letters * 6 {
        Detected::Source(Source::En)
    } else if hans + kanas > 0 {
        Detected::Chinese
    } else {
        Detected::Source(Source::En)
    }
}

/// A list marker kept outside the text sent to the model.
fn marker(line: &str) -> usize {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let mut chars = t.char_indices();
    match chars.next() {
        Some((_, '•' | '・' | '·' | '◦' | '▪' | '‣' | '-' | '*' | '–' | '—')) => {
            match chars.next() {
                Some((i, c @ (' ' | '\u{3000}'))) => lead + i + c.len_utf8(),
                Some((i, _)) if !t.starts_with(['-', '*']) => lead + i,
                _ => 0,
            }
        }
        Some((_, c)) if c.is_ascii_digit() || c.is_ascii_alphabetic() => {
            let digits = t.bytes().take_while(u8::is_ascii_digit).count();
            let n = if digits > 0 { digits } else { 1 };
            if digits == 0 && !t.as_bytes().get(1).is_some_and(|b| *b == b')') {
                return 0;
            }
            match t[n..].chars().next() {
                Some(d @ ('.' | ')' | '、' | '．')) => {
                    let after = n + d.len_utf8();
                    let rest = &t[after..];
                    let space = rest.len() - rest.trim_start().len();
                    // "a)" needs a space after it; "1.5" is a number.
                    if space == 0 && (digits == 0 || rest.starts_with(|c: char| c.is_ascii_digit())) {
                        0
                    } else {
                        lead + after + space
                    }
                }
                _ => 0,
            }
        }
        Some((_, '(' | '（')) => {
            let close = t.find([')', '）']).filter(|&i| i <= 4);
            match close {
                Some(i) if t[t.chars().next().unwrap().len_utf8()..i].chars().all(|c| c.is_ascii_alphanumeric()) => {
                    let after = i + t[i..].chars().next().unwrap().len_utf8();
                    let rest = &t[after..];
                    lead + after + (rest.len() - rest.trim_start().len())
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

fn width(s: &str) -> usize {
    s.chars().map(|c| if wide(c) { 2 } else { 1 }).sum()
}

fn ends_sentence(line: &str) -> bool {
    line.trim_end_matches(['"', '\'', ')', '”', '’', '」', '』', '）'])
        .ends_with(['.', '!', '?', ':', ';', '。', '！', '？', '：', '；'])
}

/// One paragraph: an optional list marker plus the text to translate.
#[derive(Debug, PartialEq, Eq)]
struct Paragraph {
    marker: String,
    text: String,
}

/// OCR splits text at visual line ends. Rejoin lines that wrap inside a
/// sentence; keep short lines (menus, labels, list items) apart.
fn paragraphs(text: &str, source: Source) -> Vec<Option<Paragraph>> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let longest = lines.iter().map(|l| width(l.trim())).max().unwrap_or(0);
    let mut out: Vec<Option<Paragraph>> = Vec::new();
    let mut previous: Option<&str> = None;
    for line in lines {
        let body = line.trim();
        if body.is_empty() {
            if !matches!(out.last(), Some(None) | None) {
                out.push(None);
            }
            previous = None;
            continue;
        }
        let cut = marker(line);
        let joins = cut == 0
            && previous.is_some_and(|prev| {
                let prev = prev.trim();
                !ends_sentence(prev)
                    // A wrapped line nearly fills the block; menus stay apart.
                    && ((width(prev) >= 25 && width(prev) * 10 >= longest * 7)
                        || (source == Source::En
                            && (prev.ends_with([',', '-'])
                                || body.starts_with(|c: char| c.is_lowercase()))))
            });
        if let (true, Some(Some(p))) = (joins, out.last_mut()) {
            let hyphen = source == Source::En
                && p.text.ends_with('-')
                && !p.text.ends_with("--")
                && body.starts_with(|c: char| c.is_lowercase());
            if hyphen {
                p.text.pop();
            } else if source == Source::En
                || !(p.text.ends_with(wide) && body.starts_with(wide))
            {
                p.text.push(' ');
            }
            p.text.push_str(body);
        } else {
            let start = line.len() - line.trim_start().len();
            let cut = cut.max(start);
            out.push(Some(Paragraph {
                marker: line[start..cut].trim_end().to_owned(),
                text: line[cut..].trim().to_owned(),
            }));
        }
        previous = Some(line);
    }
    while matches!(out.last(), Some(None)) {
        out.pop();
    }
    out
}

/// Names that are keys wherever a key is expected.
const KEYS: &[&str] = &[
    "enter", "esc", "escape", "tab", "spacebar", "backspace", "shift", "ctrl", "alt", "cmd",
    "pageup", "pagedown", "capslock",
];
/// Key names that are also everyday words: protected only before "key",
/// inside a combo or in Japanese text.
const WORD_KEYS: &[&str] = &[
    "return", "space", "delete", "del", "control", "option", "opt", "command", "win", "fn",
    "home", "end", "insert", "ins", "up", "down", "left", "right",
];
const PRESS: &[&str] = &[
    "press", "presses", "pressed", "pressing", "hit", "hits", "tap", "taps", "hold", "holding",
    "release", "or", "and", "then", "/", "+", "down",
];

fn modifier_symbol(c: char) -> bool {
    matches!(c, '⌘' | '⌥' | '⇧' | '⌃' | '⏎' | '↩' | '⌫' | '⌦' | '⎋' | '⇥')
}
fn function_key(word: &str) -> bool {
    let b = word.as_bytes();
    matches!(b.first(), Some(b'F' | b'f'))
        && (2..=3).contains(&b.len())
        && b[1..].iter().all(u8::is_ascii_digit)
        && word[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
}
fn strong_key(word: &str) -> bool {
    KEYS.contains(&word.to_ascii_lowercase().as_str()) || function_key(word)
}
fn key_name(word: &str) -> bool {
    strong_key(word) || WORD_KEYS.contains(&word.to_ascii_lowercase().as_str())
}
fn combo(word: &str) -> bool {
    if word.chars().next().is_some_and(modifier_symbol) {
        return true;
    }
    let parts: Vec<&str> = word.split(['+', '＋']).collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && (key_name(p) || (p.chars().count() == 1 && p.chars().all(|c| c.is_ascii_graphic())))
        })
        && parts[..parts.len() - 1].iter().all(|p| key_name(p))
}
fn url(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    (w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www."))
        && word.len() > 7
}
fn email(word: &str) -> bool {
    word.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty()
            && host.contains('.')
            && !host.starts_with('.')
            && !host.ends_with('.')
            && word.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-@".contains(c))
    })
}
fn path(word: &str) -> bool {
    word.len() > 2
        && (word.starts_with("~/")
            || word.starts_with("./")
            || (word.starts_with('/') && word[1..].contains('/'))
            || (word.as_bytes().get(1) == Some(&b':') && word.as_bytes().get(2) == Some(&b'\\'))
            || word.starts_with("\\\\"))
}

fn next_is_key(rest: &str) -> bool {
    let word: String = rest.trim_start().chars().take_while(char::is_ascii_alphabetic).collect();
    matches!(word.to_ascii_lowercase().as_str(), "key" | "keys")
}

/// Text with the spans the model must not touch replaced by `⟦n⟧`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Protected {
    text: String,
    slots: Vec<String>,
}

fn protect(text: &str, source: Source) -> Protected {
    let mut out = Protected::default();
    let mut pressed = false; // the last word was "press", "or" after a key, …
    let mut sentence = false; // this sentence already named a key
    let mut rest = text;
    while !rest.is_empty() {
        // A chunk is a run of non-space characters outside CJK text.
        let start = rest.find(|c: char| !c.is_whitespace() && !cjk(c)).unwrap_or(rest.len());
        let gap = &rest[..start];
        if gap.chars().any(|c| matches!(c, '。' | '！' | '？')) {
            (pressed, sentence) = (false, false);
        }
        out.text.push_str(gap);
        rest = &rest[start..];
        let end = rest.find(|c: char| c.is_whitespace() || cjk(c)).unwrap_or(rest.len());
        let chunk = &rest[..end];
        rest = &rest[end..];
        let lead = chunk.len() - chunk.trim_start_matches(['(', '"', '\'', '[', '<', '“', '‘']).len();
        let core = chunk[lead..].trim_end_matches([')', '"', '\'', ']', '>', ',', ';', '!', '?', '.', ':', '”', '’']);
        let tail = &chunk[lead + core.len()..];
        let lower = core.to_ascii_lowercase();
        let protect = !core.is_empty()
            && (url(core)
                || email(core)
                || path(core)
                || combo(core)
                || core.chars().all(modifier_symbol)
                || function_key(core)
                || (key_name(core)
                    && (source == Source::Ja
                        || (strong_key(core) && (pressed || sentence))
                        || next_is_key(rest)
                        || core.chars().all(|c| c.is_ascii_uppercase()) && core.len() > 2)));
        out.text.push_str(&chunk[..lead]);
        if protect {
            out.slots.push(core.to_owned());
            out.text.push_str(&format!("⟦{}⟧", out.slots.len()));
            (pressed, sentence) = (true, true);
        } else {
            out.text.push_str(core);
            pressed = PRESS.contains(&lower.as_str())
                && (pressed || !matches!(lower.as_str(), "or" | "and" | "then" | "/" | "+" | "down"));
        }
        out.text.push_str(tail);
        if tail.ends_with(['.', '!', '?']) {
            (pressed, sentence) = (false, false);
        }
    }
    out
}

/// Put the protected spans back. A placeholder the model dropped is lost;
/// one it repeated is restored each time.
fn restore(text: &str, slots: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('⟦') {
        out.push_str(&rest[..i]);
        let after = &rest[i + '⟦'.len_utf8()..];
        let close = after.find('⟧');
        let slot = close
            .and_then(|j| after[..j].trim().parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| slots.get(n));
        match (slot, close) {
            (Some(s), Some(j)) => {
                out.push_str(s);
                rest = &after[j + '⟧'.len_utf8()..];
            }
            _ => {
                out.push('⟦');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Chinese uses full-width punctuation. Change half-width marks that touch
/// Chinese text; leave those between Latin words, numbers and placeholders.
fn punctuate(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut wide_parens = vec![false; chars.len()];
    let mut open = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '(' => open.push(i),
            ')' => {
                if let Some(o) = open.pop()
                    && chars[o + 1..i].iter().any(|&c| han(c))
                {
                    wide_parens[o] = true;
                    wide_parens[i] = true;
                }
            }
            _ => {}
        }
    }
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let before = out.last().is_some_and(|&p| han(p) || matches!(p, '”' | '’' | '）' | '」'))
            || chars.get(i + 1).is_some_and(|&n| han(n));
        let full = match c {
            ',' => Some('，'),
            ':' => Some('：'),
            ';' => Some('；'),
            '?' => Some('？'),
            '!' => Some('！'),
            _ => None,
        };
        if let (Some(f), true) = (full, before) {
            out.push(f);
            i += 1;
            while chars.get(i) == Some(&' ') {
                i += 1;
            }
            continue;
        }
        if wide_parens[i] {
            out.push(if c == '(' { '（' } else { '）' });
            if c == '(' {
                while out.len() >= 2 && out[out.len() - 2] == ' ' {
                    out.remove(out.len() - 2);
                }
            }
            i += 1;
            if c == ')' {
                while chars.get(i) == Some(&' ') {
                    i += 1;
                }
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out.into_iter().collect()
}

/// A prepared translation: the lines for `kiri-translate` and how to
/// rebuild the text from its answer.
#[derive(Debug)]
pub struct Request {
    pub source: Source,
    layout: Vec<Option<(String, Protected)>>,
}

/// Longest text accepted in one request, in characters.
pub const MAX_CHARS: usize = 20_000;

impl Request {
    pub fn new(text: &str, source: Source) -> Result<Self> {
        ensure!(text.chars().count() <= MAX_CHARS, "文本过长，请分段翻译");
        let layout: Vec<_> = paragraphs(text, source)
            .into_iter()
            .map(|p| p.map(|p| (p.marker, protect(&p.text, source))))
            .collect();
        ensure!(layout.iter().any(Option::is_some), "没有可翻译的文字");
        Ok(Self { source, layout })
    }
    /// stdin for `kiri-translate`: one escaped paragraph per line.
    pub fn input(&self) -> String {
        let mut out = String::new();
        for (_, p) in self.layout.iter().flatten() {
            for c in p.text.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => {}
                    c => out.push(c),
                }
            }
            out.push('\n');
        }
        out
    }
    /// Rebuild the translated text from `kiri-translate`'s stdout.
    pub fn finish(&self, output: &str) -> Result<String> {
        let lines: Vec<String> = output.lines().map(unescape).collect();
        let expected = self.layout.iter().flatten().count();
        ensure!(lines.len() == expected, "翻译结果不完整");
        let mut answers = lines.into_iter();
        let mut out = Vec::with_capacity(self.layout.len());
        for item in &self.layout {
            out.push(match item {
                None => String::new(),
                Some((marker, p)) => {
                    let text = restore(&punctuate(answers.next().unwrap().trim()), &p.slots);
                    if marker.is_empty() {
                        text
                    } else {
                        format!("{marker} {text}")
                    }
                }
            });
        }
        Ok(out.join("\n"))
    }
}

fn unescape(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            },
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// Where the engine and models are installed beside the running app.
pub struct Engine {
    pub executable: std::path::PathBuf,
    pub models: std::path::PathBuf,
}
impl Engine {
    pub fn beside(exe: &Path) -> Self {
        let name = if cfg!(windows) { "kiri-translate.exe" } else { "kiri-translate" };
        #[cfg(target_os = "macos")]
        let models = exe
            .parent()
            .and_then(Path::parent)
            .map(|c| c.join("Resources/models/translate"))
            .unwrap_or_default();
        #[cfg(not(target_os = "macos"))]
        let models = exe.with_file_name("models").join("translate");
        Self {
            executable: exe.with_file_name(name),
            models,
        }
    }
    pub fn available(&self) -> bool {
        self.executable.is_file() && self.models.join("en-zh/model.bin").is_file()
    }
}

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;

/// Translate `text` in one `kiri-translate` process. `cancel` ends the
/// process at once; the process never outlives this call.
pub fn translate(engine: &Engine, request: &Request, cancel: &AtomicBool) -> Result<String> {
    ensure!(engine.executable.is_file(), "本地翻译组件不可用");
    let mut command = Command::new(&engine.executable);
    command
        .arg(&engine.models)
        .arg(request.source.code())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW.0);
    }
    ensure!(!cancel.load(Ordering::Acquire), "已取消");
    let mut child = command.spawn().context("无法启动本地翻译")?;
    #[cfg(windows)]
    let _job = job::contain(&child);
    let mut stdin = child.stdin.take().unwrap();
    let input = request.input();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(MAX_OUTPUT + 1).read_to_end(&mut bytes).map(|_| bytes)
    });
    let stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(4096).read_to_end(&mut bytes);
        bytes
    });
    let start = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("已取消");
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("本地翻译超时");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let _ = writer.join();
    let bytes = reader.join().map_err(|_| anyhow!("读取翻译结果失败"))??;
    let message = String::from_utf8_lossy(&errors.join().unwrap_or_default())
        .lines()
        .next()
        .unwrap_or("")
        .to_owned();
    if !status.success() {
        log::warn!("kiri-translate failed: {status} {message}");
        bail!(if message.contains("model file") {
            "翻译模型不可用"
        } else {
            "本地翻译失败"
        });
    }
    ensure!(bytes.len() as u64 <= MAX_OUTPUT, "翻译结果过长");
    request.finish(&String::from_utf8(bytes).context("翻译结果不是 UTF-8")?)
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    /// Ends the engine with Kiri: when the last handle to the job closes,
    /// including when Kiri itself is killed, Windows ends the child.
    pub struct Job(HANDLE);
    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    pub fn contain(child: &std::process::Child) -> Option<Job> {
        unsafe {
            let job = Job(CreateJobObjectW(None, None).ok()?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
            .ok()?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str, source: Source) -> Vec<String> {
        paragraphs(text, source)
            .into_iter()
            .map(|p| p.map_or_else(String::new, |p| format!("{}|{}", p.marker, p.text)))
            .collect()
    }

    #[test]
    fn detects_languages() {
        assert_eq!(detect("Press Enter to continue."), Detected::Source(Source::En));
        assert_eq!(detect("保存するには Enter キーを押してください。"), Detected::Source(Source::Ja));
        assert_eq!(detect("本日の会議は午後三時から行います。"), Detected::Source(Source::Ja));
        assert_eq!(detect("在本机识别，无需联网。"), Detected::Chinese);
        assert_eq!(detect("点击 Save 按钮保存文件"), Detected::Chinese);
        assert_eq!(detect("12:30 — 2026"), Detected::Nothing);
        assert_eq!(detect("東京都"), Detected::Chinese);
    }

    #[test]
    fn rejoins_wrapped_lines_and_keeps_short_ones() {
        let wrapped = "Screen Recording is off. Enable Kiri in System\nSettings, then quit and reopen it once to apply\nthe change.\n\nOpen\nSave\nClose";
        assert_eq!(
            texts(wrapped, Source::En),
            [
                "|Screen Recording is off. Enable Kiri in System Settings, then quit and reopen it once to apply the change.",
                "",
                "|Open",
                "|Save",
                "|Close"
            ]
        );
        assert_eq!(texts("Open\nSave\nClose", Source::En), ["|Open", "|Save", "|Close"]);
        assert_eq!(
            texts("The selection is copied to the clip-\nboard when you press Enter.", Source::En),
            ["|The selection is copied to the clipboard when you press Enter."]
        );
        assert_eq!(
            texts("画面収録がオフになっています。システム設定で\nKiriを有効にしてください。", Source::Ja),
            ["|画面収録がオフになっています。システム設定で Kiriを有効にしてください。"]
        );
        assert_eq!(
            texts("本日の会議は午後三時から第二会\n議室で行います。", Source::Ja),
            ["|本日の会議は午後三時から第二会議室で行います。"]
        );
    }

    #[test]
    fn keeps_list_markers_outside_the_text() {
        assert_eq!(
            texts("• Copy the text\n• Paste it\n1. First step\n2) Second\n(a) Third\n1.5 GB free", Source::En),
            ["•|Copy the text", "•|Paste it", "1.|First step", "2)|Second", "(a)|Third", "|1.5 GB free"]
        );
        assert_eq!(texts("・保存する\n・閉じる", Source::Ja), ["・|保存する", "・|閉じる"]);
        assert_eq!(texts("・\u{3000}保存する\n•\u{3000}Open", Source::Ja), ["・|保存する", "•|Open"]);
        assert_eq!(texts("-v show the version", Source::En), ["|-v show the version"]);
        assert_eq!(texts("1、保存する\n２．閉じる\n１．開く", Source::Ja), ["1、|保存する", "|２．閉じる", "|１．開く"]);
    }

    #[test]
    fn protects_keys_links_and_paths() {
        let p = protect(
            "Press Enter or Esc, then visit https://example.com/a?b=1. Mail kiri@example.org or open ~/Library/Kiri.",
            Source::En,
        );
        assert_eq!(p.text, "Press ⟦1⟧ or ⟦2⟧, then visit ⟦3⟧. Mail ⟦4⟧ or open ⟦5⟧.");
        assert_eq!(p.slots, ["Enter", "Esc", "https://example.com/a?b=1", "kiri@example.org", "~/Library/Kiri"]);
        let p = protect("Enter your name, then press Ctrl+S or ⌘S. Use the Tab key.", Source::En);
        assert_eq!(p.text, "Enter your name, then press ⟦1⟧ or ⟦2⟧. Use the ⟦3⟧ key.");
        let p = protect("保存するには Enterキーを、取り消すには(Esc)を押します。", Source::Ja);
        assert_eq!(p.text, "保存するには ⟦1⟧キーを、取り消すには(⟦2⟧)を押します。");
        let p = protect("Press Tab to move to the end, or press the Home key. Hold down Shift.", Source::En);
        assert_eq!(p.text, "Press ⟦1⟧ to move to the end, or press the ⟦2⟧ key. Hold down ⟦3⟧.");
        let p = protect("Version 1.7.1 adds 3 files (F12).", Source::En);
        assert_eq!(p.text, "Version 1.7.1 adds 3 files (⟦1⟧).");
    }

    /// No mix of markers, spaces and wide characters may panic.
    #[test]
    fn odd_lines_never_panic() {
        let parts = ["・", "•", "-", "*", "1", "１", "(", "（", "a", ")", "）", "、", "．", ".", " ", "\u{3000}", "保", "Ｅ", "\n", "⟦", "⟧"];
        for a in parts {
            for b in parts {
                for c in parts {
                    let line = format!("{a}{b}{c}保存 Enter");
                    for source in [Source::En, Source::Ja] {
                        if let Ok(r) = Request::new(&line, source) {
                            let _ = r.finish(&r.input());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn restores_placeholders() {
        let slots = ["Enter".to_owned(), "https://a.b/c".to_owned()];
        assert_eq!(restore("按 ⟦1⟧ 并访问⟦2⟧。⟦1⟧", &slots), "按 Enter 并访问https://a.b/c。Enter");
        assert_eq!(restore("缺少⟦3⟧和⟦x", &slots), "缺少⟦3⟧和⟦x");
    }

    #[test]
    fn uses_full_width_marks_beside_chinese() {
        assert_eq!(punctuate("按Enter键继续,或Esc取消。"), "按Enter键继续，或Esc取消。");
        assert_eq!(punctuate("请访问 ⟦1⟧, 并打开 ⟦2⟧,获取1.7.1版本: 好吗?"), "请访问 ⟦1⟧, 并打开 ⟦2⟧，获取1.7.1版本：好吗？");
        assert_eq!(punctuate("保存 (自动) 和 (S) 与 12:30, a,b"), "保存（自动）和 (S) 与 12:30, a,b");
    }

    #[test]
    fn request_round_trip() -> Result<()> {
        let r = Request::new("• Press Enter to save,\nor Esc to cancel.\n\nOpen\\file", Source::En)?;
        assert_eq!(r.input(), "Press ⟦1⟧ to save, or ⟦2⟧ to cancel.\nOpen\\\\file\n");
        assert_eq!(
            r.finish("按 ⟦1⟧ 保存,或按 ⟦2⟧ 取消。\n打开\\\\文件\\n二\n")?,
            "• 按 Enter 保存，或按 Esc 取消。\n\n打开\\文件\n二"
        );
        assert!(r.finish("只有一行\n").is_err());
        assert!(Request::new(" \n\n", Source::En).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn engine_process_is_cancelled_and_reaped() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("kiri-translate");
        std::fs::write(&exe, "#!/bin/sh\n[ \"$2\" = en ] || exit 3\nwhile read l; do echo \"译$l\"; done\n")?;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
        let engine = Engine { executable: exe.clone(), models: dir.path().into() };
        let r = Request::new("Hello\n\nWorld", Source::En)?;
        assert_eq!(translate(&engine, &r, &AtomicBool::new(false))?, "译Hello\n\n译World");
        let ja = Request::new("こんにちは", Source::Ja)?;
        assert!(translate(&engine, &ja, &AtomicBool::new(false)).is_err());
        std::fs::write(&exe, "#!/bin/sh\nexec sleep 30\n")?;
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Release);
        });
        let start = Instant::now();
        assert!(translate(&engine, &r, &cancel).is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    /// KIRI_TEST_TRANSLATE=ENGINE:MODELS runs the real engine.
    #[test]
    fn real_engine_translates_english_and_japanese() -> Result<()> {
        let Some(spec) = std::env::var_os("KIRI_TEST_TRANSLATE") else {
            return Ok(());
        };
        let spec = spec.to_string_lossy().into_owned();
        let (exe, models) = spec.split_once(':').context("ENGINE:MODELS")?;
        let engine = Engine { executable: exe.into(), models: models.into() };
        let stop = AtomicBool::new(false);
        let cases = [
            ("Press Enter to copy the selection,\nor Esc to cancel.\n\n• Open https://example.com/docs", Source::En),
            ("保存するには Enter キーを押してください。\n設定画面で「自動保存」をオンにします。", Source::Ja),
        ];
        for (text, source) in cases {
            let start = Instant::now();
            let out = translate(&engine, &Request::new(text, source)?, &stop)?;
            eprintln!("{:?} {:?}\n{out}", source, start.elapsed());
            assert!(out.contains("Enter") && !out.contains('⟦'));
            assert!(out.chars().any(han));
        }
        Ok(())
    }
}
