use super::*;
use anyhow::{Context, Result, ensure};
use kiri_core::{
    core::library::AssetLibrary,
    qr::{self, QrCode},
};
use std::cell::Cell;
pub struct Report {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub text: String,
    pub codes: Vec<QrCode>,
    pub qr: bool,
}
impl Report {
    pub fn empty(&self) -> bool {
        if self.qr {
            self.codes.is_empty()
        } else {
            self.text.trim().is_empty()
        }
    }
    fn save(&self, lib: &mut AssetLibrary, index: usize, text: String) -> Result<()> {
        ensure!(!text.trim().is_empty(), "没有可保存的文本");
        if self.qr {
            let code = self.codes.get(index).context("二维码已失效")?;
            ensure!(
                code.text.as_deref() == Some(text.as_str()),
                "二维码内容已改变"
            );
            let (png, w, h) = qr::crop_code(&self.png, code).map_err(anyhow::Error::msg)?;
            lib.import_qr(&png, w.into(), h.into(), text)?;
        } else {
            lib.import_ocr(&self.png, self.width.into(), self.height.into(), text, None)?;
        }
        Ok(())
    }
    fn present(&self, ui: &Recognition, index: usize) {
        ui.set_qr(self.qr);
        ui.set_total(self.codes.len() as _);
        if let Some(code) = self.codes.get(index) {
            ui.set_caption(
                format!(
                    "二维码   {} / {}    {}",
                    index + 1,
                    self.codes.len(),
                    code.host.as_deref().unwrap_or("")
                )
                .into(),
            );
            ui.set_can_open(code.url.is_some() && !code.suspicious);
            ui.set_result(code.text.as_deref().unwrap_or("").into());
            ui.set_status(
                if code.suspicious {
                    "链接或文字可能存在风险，已禁用打开"
                } else if code.text.is_none() {
                    "已定位，无法解码"
                } else {
                    "仅本地识别，未访问链接"
                }
                .into(),
            );
        } else {
            ui.set_caption("识别文本".into());
            ui.set_result(self.text.clone().into());
            ui.set_status(
                if ui.get_history() {
                    "来自素材库"
                } else if self.text.is_empty() {
                    "未识别到文字，未上传。可重新框选或手动选择远程识别"
                } else {
                    "在本机处理，保存后可从素材库搜索"
                }
                .into(),
            );
        }
    }
}
// Give the user a real, cancellable window before rendering, PNG encoding
// or model startup. Never share the worker queue with QR or library indexing.
pub fn start(
    overlay: Option<slint::Weak<Overlay>>,
    render_image: impl FnOnce() -> Result<image::RgbaImage> + Send + 'static,
) -> Result<slint::Weak<Recognition>> {
    prepare(overlay, move || {
        let image = render_image()?;
        Ok((
            Report {
                width: image.width(),
                height: image.height(),
                png: render::png(&image)?,
                text: String::new(),
                codes: vec![],
                qr: false,
            },
            None,
        ))
    })
}

pub fn start_asset(id: uuid::Uuid, history: bool) -> Result<()> {
    let queue = desktop(|d| d.jobs.output.clone());
    prepare(None, move || {
        let (tx, rx) = std::sync::mpsc::channel();
        queue
            .try_send(Output::Library(Box::new(move |ctx| {
                let opened = (|| -> Result<_> {
                    let lib = ctx.library()?;
                    let a = lib.asset_by_id(&id).context("素材不存在")?;
                    ensure!(a.trashed_at.is_none(), "请先恢复素材");
                    let file = std::fs::File::open(lib.readable_asset_url(a)?)?;
                    Ok((a.clone(), file))
                })();
                let _ = tx.send(opened);
                Ok(())
            })))
            .map_err(|_| anyhow::anyhow!("素材库忙，请稍后重试"))?;
        let (a, file) = rx
            .recv_timeout(std::time::Duration::from_secs(8))
            .context("读取素材超时，请重试")??;
        let qr = history && a.qr_text.is_some();
        load_asset(&a, file, qr)
    })?;
    Ok(())
}

fn prepare(
    overlay: Option<slint::Weak<Overlay>>,
    load: impl FnOnce() -> Result<(Report, Option<History>)> + Send + 'static,
) -> Result<slint::Weak<Recognition>> {
    let ui = Recognition::new()?;
    locale::init(ui.global::<Locale>());
    ui.set_caption("识别文本".into());
    ui.set_pending(true);
    ui.set_running(true);
    ui.set_status("正在准备识别区域…".into());
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        if key == "stop-ocr"
            && let Some(ui) = weak.upgrade()
        {
            let _ = ui.hide();
        }
    });
    ui.show()?;
    if let Some(shot) = overlay.as_ref().and_then(|w| w.upgrade()) {
        super::dismiss_overlay(&shot, false);
    }
    raise(&ui);
    let weak = ui.as_weak();
    let spawn = std::thread::Builder::new()
        .name("ocr-prepare".into())
        .spawn(move || {
            let result = load();
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if !ui.window().is_visible() {
                    return;
                }
                ui.set_running(false);
                match result {
                    Ok((data, history)) => {
                        ui.set_pending(false);
                        let run = history.is_none() && !data.qr;
                        bind_report(&ui, data, overlay, history, run)
                    }
                    Err(e) => ui.set_status(format!("准备失败：{e}").into()),
                }
            });
        });
    if spawn.is_err() {
        ui.set_status("无法启动识别任务，请关闭后重试".into());
        ui.set_running(false);
    }
    Ok(ui.as_weak())
}

pub fn show(report: Report, overlay: Option<slint::Weak<Overlay>>) -> Result<()> {
    present(report, overlay, None, false)
}
type History = (uuid::Uuid, Option<uuid::Uuid>, String, bool);
fn present(
    report: Report,
    overlay: Option<slint::Weak<Overlay>>,
    history: Option<History>,
    run: bool,
) -> Result<()> {
    let ui = Recognition::new()?;
    locale::init(ui.global::<Locale>());
    bind_report(&ui, report, overlay, history, run);
    ui.show()?;
    raise(&ui);
    Ok(())
}
/// Bring the window to the front of the active app. Kiri is a tray
/// (accessory) app, so winit's focus request alone can leave the window
/// behind the app that becomes frontmost once the capture overlay hides.
fn raise(ui: &Recognition) {
    fn focus(ui: &Recognition) {
        ui.window().with_winit_window(|w| {
            #[cfg(target_os = "macos")]
            macos::focus_capture(w);
            #[cfg(not(target_os = "macos"))]
            w.focus_window();
        });
    }
    focus(ui);
    // Repeat after the overlay's order-out has been processed.
    let weak = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(30), move || {
        if let Some(ui) = weak.upgrade()
            && ui.window().is_visible()
        {
            focus(&ui);
        }
    });
}
fn bind_report(
    ui: &Recognition,
    report: Report,
    overlay: Option<slint::Weak<Overlay>>,
    history: Option<History>,
    run: bool,
) {
    ui.set_history(history.is_some());
    ui.set_corrected(history.as_ref().is_some_and(|v| v.3));
    ui.set_can_reselect(overlay.is_some());
    let stop = std::rc::Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    let translation = std::rc::Rc::new(Translation::default());
    ui.set_can_translate(!report.qr && translation::enabled());
    let token = stop.clone();
    let pending = translation.clone();
    ui.window().on_close_requested(move || {
        if let Some(flag) = token.take() {
            flag.store(true, Ordering::Release)
        }
        pending.cancel();
        slint::CloseRequestResponse::HideWindow
    });
    #[cfg(target_os = "macos")]
    let profiles = std::cell::OnceCell::new();
    let report = Arc::new(report);
    report.present(ui, 0);
    let at = Cell::new(0usize);
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        let i = at.get();
        let text = ui.get_result().to_string();
        match key.as_str() {
            #[cfg(target_os = "macos")]
            "load-profiles" if !report.qr => {
                if profiles.get().is_none() {
                    match profiles::bind(&ui, true) {
                        Ok(state) => {
                            let _ = profiles.set(state);
                        }
                        Err(e) => ui.set_status(e.to_string().into()),
                    }
                }
            }
            #[cfg(target_os = "macos")]
            k if k.starts_with("profile-") => {
                if let Err(e) = profiles::action(&ui, profiles.get().unwrap_or(&None), k) {
                    ui.set_status(e.to_string().into());
                }
            }
            "stop-ocr" => {
                if let Some(flag) = stop.take() {
                    flag.store(true, Ordering::Release);
                }
                ui.set_running(false);
                ui.set_pending(false);
                ui.set_status("已取消".into());
            }
            "local" if !ui.get_pending() && !report.qr => {
                let flag = Arc::new(AtomicBool::new(false));
                stop.replace(Some(flag.clone()));
                local(&ui, report.clone(), flag);
            }
            "remote" if !report.qr && !ui.get_pending() => {
                let flag = Arc::new(AtomicBool::new(false));
                stop.replace(Some(flag.clone()));
                #[cfg(target_os = "macos")]
                let credential = profiles::credential(&ui, profiles.get().unwrap_or(&None));
                #[cfg(not(target_os = "macos"))]
                let credential = Ok(None);
                if let Err(err) =
                    credential.and_then(|secret| remote(&ui, report.clone(), secret, flag))
                {
                    ui.set_status(err.to_string().into());
                }
            }
            "prev" | "next" if !report.codes.is_empty() => {
                let n = report.codes.len();
                at.set((i + if key == "prev" { n - 1 } else { 1 }) % n);
                report.present(&ui, at.get());
            }
            "translate" if !report.qr && !ui.get_pending() => translation.start(&ui, &text),
            "stop-translate" => {
                translation.cancel();
                ui.set_translating(false);
                ui.set_status("已取消翻译".into());
            }
            "close-translation" => {
                translation.cancel();
                ui.set_translating(false);
                ui.set_translation("".into());
            }
            "copy-translation" if !ui.get_translation().is_empty() => {
                let text = ui.get_translation().to_string();
                let ok = desktop(|d| d.jobs.output.try_send(Output::Text(text)).is_ok());
                ui.set_status(if ok { "已提交复制译文" } else { "剪贴板忙，请重试" }.into());
            }
            "copy" => {
                let ok = desktop(|d| d.jobs.output.try_send(Output::Text(text)).is_ok());
                ui.set_status(
                    if ok {
                        "已提交复制"
                    } else {
                        "剪贴板忙，请重试"
                    }
                    .into(),
                );
            }
            "link" => {
                let Some(code) = report.codes.get(i).filter(|c| !c.suspicious) else {
                    return;
                };
                let Some(url) = code.url.as_deref().and_then(qr::link) else {
                    return;
                };
                if rfd::MessageDialog::new()
                    .set_title("用默认浏览器打开？")
                    .set_description(url.as_str())
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    == rfd::MessageDialogResult::Yes
                {
                    if let Err(e) = webbrowser::open(url.as_str()) {
                        ui.set_status(e.to_string().into());
                    }
                }
            }
            "again" => {
                if let Some(shot) = overlay.clone() {
                    let _ = ui.hide();
                    let qr = report.qr;
                    slint::Timer::single_shot(std::time::Duration::from_millis(70), move || {
                        if let Some(u) = shot.upgrade() {
                            commands::run(
                                &u,
                                if qr {
                                    commands::Command::Qr
                                } else {
                                    commands::Command::Ocr
                                },
                            );
                        }
                    });
                }
            }
            "save" | "restore-text" if history.is_some() && !report.qr && !ui.get_pending() => {
                let (id, rev, old, corrected) = history.clone().unwrap();
                let replace = key == "save";
                let fresh = replace && !text.trim().is_empty() && ui.get_fresh().as_str() == text;
                if (!replace || (fresh && corrected))
                    && rfd::MessageDialog::new()
                        .set_description(if fresh {
                            "用这次识别的结果替换原文及已保存的修订？"
                        } else {
                            "还原为上次识别的原文？"
                        })
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show()
                        != rfd::MessageDialogResult::Yes
                {
                    return;
                }
                let weak = ui.as_weak();
                ui.set_pending(true);
                let job = Output::Library(Box::new(move |ctx| {
                    let result = (|| -> Result<()> {
                        let lib = ctx.library_mut()?;
                        if fresh {
                            lib.replace_ocr_recognition(&id, rev, corrected, text)?
                                .context("识别内容为空")?;
                        } else {
                            lib.update_ocr_text(&id, &old, rev, replace.then_some(text))?;
                        }
                        Ok(())
                    })();
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        ui.set_pending(false);
                        match result {
                            Ok(()) => {
                                let _ = ui.hide();
                                library::refresh();
                            }
                            Err(e) => ui.set_status(e.to_string().into()),
                        }
                    });
                    Ok(())
                }));
                if desktop(|d| d.jobs.output.try_send(job).is_err()) {
                    ui.set_pending(false);
                    ui.set_status("保存队列忙".into());
                }
            }
            "save" if !ui.get_pending() && !ui.get_history() => {
                let weak = ui.as_weak();
                let data = report.clone();
                ui.set_pending(true);
                let job = Output::Library(Box::new(move |ctx| {
                    let result = ctx
                        .library_mut()
                        .map_err(anyhow::Error::from)
                        .and_then(|lib| data.save(lib, i, text));
                    if result.is_ok() {
                        let _ = slint::invoke_from_event_loop(library::refresh);
                    }
                    let _ = weak.upgrade_in_event_loop(move |u| {
                        u.set_pending(false);
                        u.set_status(
                            result
                                .map_or_else(|e| e.to_string(), |_| "已保存到识别历史".to_owned())
                                .into(),
                        );
                    });
                    Ok(())
                }));
                if desktop(|d| d.jobs.output.try_send(job).is_err()) {
                    ui.set_pending(false);
                    ui.set_status("保存队列忙".into());
                }
            }
            _ => {}
        }
    });
    if run {
        ui.invoke_action("local".into());
    }
}
#[test]
fn history_keeps_only_chosen_code_and_searches_recognized_text() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut lib = AssetLibrary::open(tmp.path().join("lib"))?;
    let png = include_bytes!("../../src-tauri/tests/fixtures/qr/multi.png").to_vec();
    let (width, height, codes) = qr::decode(&png).map_err(anyhow::Error::msg)?;
    let text = codes[1].text.clone().unwrap();
    let mut r = Report {
        png,
        width,
        height,
        text: String::new(),
        codes,
        qr: true,
    };
    assert_eq!(r.codes[0].text, r.codes[1].text);
    assert_ne!(r.codes[0].corners, r.codes[1].corners);
    assert!(r.save(&mut lib, 2, text.clone()).is_err());
    r.save(&mut lib, 1, text.clone())?;
    assert_eq!(lib.all_assets(false)[0].qr_text.as_ref(), Some(&text));
    r.qr = false;
    r.save(&mut lib, 0, "Kiri 本地识别".into())?;
    assert_eq!(lib.search("本地识别", false).len(), 1);
    Ok(())
}

fn destination(raw: &str, model: &str) -> Result<url::Url> {
    let endpoint = url::Url::parse(raw.trim()).map_err(|_| anyhow::anyhow!("接口地址无效"))?;
    ensure!(
        endpoint.host().is_some()
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none()
            && (endpoint.scheme() == "https"
                || (endpoint.scheme() == "http"
                    && kiri_core::core::ocr_provider::is_loopback_url(&endpoint))),
        "请使用无凭据、无查询参数的 HTTPS 接口或本机回环地址"
    );
    ensure!(
        !model.is_empty() && model.len() <= 256 && !model.chars().any(char::is_control),
        "模型名称无效"
    );
    Ok(endpoint)
}
fn remote(
    ui: &Recognition,
    report: Arc<Report>,
    saved: Option<(url::Url, secrecy::SecretString)>,
    flag: Arc<AtomicBool>,
) -> Result<()> {
    let model = ui.get_model_name().trim().to_owned();
    let endpoint = match &saved {
        Some((url, _)) => destination(url.as_str(), &model)?,
        None => destination(&ui.get_endpoint(), &model)?,
    };
    ensure!(
        !report.png.is_empty() && report.png.len() <= 20 * 1024 * 1024,
        "选区图片必须在 20 MiB 以内"
    );
    ensure!(
        saved.is_some() || !ui.get_api_key().trim().is_empty(),
        "请输入 API 密钥"
    );
    let token = saved
        .map(|(_, secret)| secret)
        .unwrap_or_else(|| secrecy::SecretString::from(ui.get_api_key().to_string()));
    ui.set_api_key("".into());
    let disclosure = format!(
        "服务来源  {}\n模型  {}\n选区  {} × {} 像素，PNG 共 {} 字节\n\n将发送这张选区图片并替换识别结果。仅此次有效。",
        endpoint.origin().ascii_serialization(),
        model,
        report.width,
        report.height,
        report.png.len()
    );
    if rfd::MessageDialog::new()
        .set_title("允许发送本次选区？")
        .set_description(disclosure)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        != rfd::MessageDialogResult::Yes
    {
        return Ok(());
    }
    ui.set_pending(true);
    ui.set_running(true);
    ui.set_status("正在识别，最多等待 45 秒…".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| -> Result<String> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                let client = kiri_desktop::remote_ocr::RemoteOcrClient::new()?;
                tokio::select!{
                    result=client.recognize(&endpoint,&model,&token,&report.png)=>Ok(result?),
                    _=async{while !flag.load(Ordering::Acquire){tokio::time::sleep(std::time::Duration::from_millis(50)).await;}}=>anyhow::bail!("取消"),
                }
            })
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if flag.load(Ordering::Acquire) {
                return;
            }
            ui.set_running(false);
            ui.set_pending(false);
            match result {
                Ok(text) if !text.trim().is_empty() => {
                    ui.set_fresh(text.clone().into());
                    ui.set_result(text.into());
                    ui.set_status("远程识别完成，未自动保存".into());
                }
                _ => ui.set_status("远程识别失败，保留原文，未重试".into()),
            }
        });
    });
    Ok(())
}

#[test]
fn reject_unsafe_ocr_destinations_before_confirmation() {
    for address in [
        "http://example.net/api",
        "https://user:secret@example.net",
        "https://example.net/?key=secret",
        "https://example.net/#x",
        "file:///tmp/x",
    ] {
        assert!(destination(address, "model").is_err());
    }
    assert!(destination("https://example.net/v1/chat/completions", "model").is_ok());
    assert!(destination("http://127.0.0.1:8000/v1/chat/completions", "model").is_ok());
    assert!(destination("https://example.net", "model\nspoof").is_err());
}
#[cfg(target_os = "macos")]
pub(super) mod profiles;
mod translation;
use translation::Translation;
pub(super) fn recognize(png: &[u8], cancel: &AtomicBool) -> Result<String> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    let models = exe
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("Resources/models");
    #[cfg(not(target_os = "macos"))]
    let models = exe.with_file_name("models");
    kiri_core::recognize_local(&models, png, cancel)
}
fn local(ui: &Recognition, data: Arc<Report>, cancel: Arc<AtomicBool>) {
    ui.set_pending(true);
    ui.set_running(true);
    ui.set_status("正在本地识别…".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = recognize(&data.png, &cancel);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if cancel.load(Ordering::Acquire) {
                return;
            }
            ui.set_pending(false);
            ui.set_running(false);
            if let Ok(text) = result
                && !text.trim().is_empty()
            {
                ui.set_fresh(text.clone().into());
                ui.set_result(text.into());
                ui.set_status(
                    if ui.get_history() {
                        "本地识别完成，保存后生效"
                    } else {
                        "本地识别完成，未自动保存"
                    }
                    .into(),
                );
            } else {
                ui.set_status("未识别到文字或模型不可用，保留原文".into());
            }
        });
    });
}
#[cfg(target_os = "macos")]
pub fn asset(
    a: &kiri_core::core::asset::CaptureAsset,
    path: &std::path::Path,
    qr_mode: bool,
) -> Result<()> {
    let (data, history) = load_asset(a, std::fs::File::open(path)?, qr_mode)?;
    let _ = slint::invoke_from_event_loop(move || {
        if let Err(e) = present(data, None, history, false) {
            library::error(e.to_string());
        }
    });
    Ok(())
}
fn load_asset(
    a: &kiri_core::core::asset::CaptureAsset,
    file: std::fs::File,
    qr_mode: bool,
) -> Result<(Report, Option<History>)> {
    ensure!(a.trashed_at.is_none(), "请先恢复素材");
    let original = if qr_mode {
        a.qr_text.clone()
    } else {
        a.ocr_text.clone()
    };
    let history = original
        .clone()
        .map(|s| (a.id, a.ocr_revision, s, a.ocr_original_text.is_some()));
    use std::io::{BufReader, Seek};
    let mut reader = BufReader::new(file);
    let (w, h) = image::ImageReader::new(&mut reader)
        .with_guessed_format()?
        .into_dimensions()?;
    reader.rewind()?;
    ensure!(w as u64 * h as u64 <= 33554432, "图片尺寸超限");
    let png = render::png(
        &image::ImageReader::new(reader)
            .with_guessed_format()?
            .decode()?
            .into_rgba8(),
    )?;
    let mut data = Report {
        png,
        width: w,
        height: h,
        qr: qr_mode,
        text: original.unwrap_or_default(),
        codes: vec![],
    };
    if qr_mode {
        data.codes = if history.is_some() {
            vec![qr::describe(0, [[0.; 2]; 4], Some(data.text.clone()))]
        } else {
            qr::decode(&data.png).map_err(anyhow::Error::msg)?.2
        };
        ensure!(!data.codes.is_empty(), "未发现二维码");
    }
    Ok((data, history))
}
pub fn index(
    ctx: &kiri_core::core::library_location::LibraryContext,
    a: &kiri_core::core::asset::CaptureAsset,
) {
    use std::sync::mpsc::{SyncSender, sync_channel};
    type Job = (
        uuid::Uuid,
        uuid::Uuid,
        uuid::Uuid,
        Option<uuid::Uuid>,
        std::path::PathBuf,
        u64,
    );
    static WORKER: std::sync::OnceLock<SyncSender<Job>> = std::sync::OnceLock::new();
    let sender = WORKER.get_or_init(|| {
        let (tx, rx) = sync_channel::<Job>(8);
        std::thread::spawn(move || {
            for (lid, generation, id, rev, path, epoch) in rx {
                if !settings::INDEX.load(Ordering::Acquire)
                    || settings::INDEX_EPOCH.load(Ordering::Acquire) != epoch
                {
                    continue;
                }
                let Ok(meta) = path.symlink_metadata() else {
                    continue;
                };
                if !meta.is_file() || meta.len() > 20 * 1024 * 1024 {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Ok(text) = recognize(&bytes, &AtomicBool::new(false)) else {
                    continue;
                };
                let _ = slint::invoke_from_event_loop(move || {
                    library::send(move |ctx| {
                        if settings::INDEX.load(Ordering::Acquire)
                            && settings::INDEX_EPOCH.load(Ordering::Acquire) == epoch
                            && ctx.expected_library_id() == lid
                            && ctx.expected_library_generation() == generation
                        {
                            ctx.library_mut()?.index_screenshot_text(&id, rev, text)?;
                        }
                        Ok(())
                    });
                });
            }
        });
        tx
    });
    let _ = sender.try_send((
        ctx.expected_library_id(),
        ctx.expected_library_generation(),
        a.id,
        a.ocr_revision,
        ctx.root().join("Assets").join(&a.filename),
        settings::INDEX_EPOCH.load(Ordering::Acquire),
    ));
}
