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
                } else {
                    "在本机处理，保存后可从素材库搜索"
                }
                .into(),
            );
        }
    }
}
pub fn history(text: String, qr: bool) -> Result<()> {
    let codes = if qr {
        vec![qr::describe(0, [[0.; 2]; 4], Some(text.clone()))]
    } else {
        vec![]
    };
    show(
        Report {
            png: vec![],
            width: 0,
            height: 0,
            text,
            codes,
            qr,
        },
        None,
    )
}
pub fn show(report: Report, overlay: Option<slint::Weak<Overlay>>) -> Result<()> {
    let ui = Recognition::new()?;
    ui.set_history(overlay.is_none());
    let report = Arc::new(report);
    report.present(&ui, 0);
    let at = Cell::new(0usize);
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        let i = at.get();
        let text = ui.get_result().to_string();
        match key.as_str() {
            "prev" | "next" if !report.codes.is_empty() => {
                let n = report.codes.len();
                at.set((i + if key == "prev" { n - 1 } else { 1 }) % n);
                report.present(&ui, at.get());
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
    ui.show()?;
    Ok(())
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
