//! Local translation in the recognition window. Each request starts one
//! `kiri-translate` process; a newer request or a cancel ends the older one,
//! and its result is dropped.
use super::*;
use kiri_core::translate::{self, Detected, Engine, Request, Source};

fn engine() -> Option<Engine> {
    std::env::current_exe().ok().map(|exe| Engine::beside(&exe))
}

/// The setting is on and this installation ships the engine.
pub fn enabled() -> bool {
    settings::TRANSLATE.load(Ordering::Acquire) && engine().is_some_and(|e| e.available())
}

#[derive(Default)]
pub struct Translation {
    generation: Arc<std::sync::atomic::AtomicU64>,
    stop: RefCell<Option<Arc<AtomicBool>>>,
}

impl Translation {
    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(flag) = self.stop.take() {
            flag.store(true, Ordering::Release);
        }
    }

    pub fn start(&self, ui: &Recognition, text: &str) {
        self.cancel();
        let source = match ui.get_source_index() {
            1 => Source::En,
            2 => Source::Ja,
            _ => match translate::detect(text) {
                Detected::Source(source) => source,
                Detected::Chinese => {
                    ui.set_status("文字已是中文，无需翻译".into());
                    return;
                }
                Detected::Nothing => {
                    ui.set_status("没有可翻译的文字".into());
                    return;
                }
            },
        };
        let request = match Request::new(text, source) {
            Ok(request) => request,
            Err(e) => {
                ui.set_status(e.to_string().into());
                return;
            }
        };
        let Some(engine) = engine().filter(Engine::available) else {
            ui.set_status("本地翻译组件不可用".into());
            return;
        };
        let pair = match source {
            Source::En => "英 → 中",
            Source::Ja => "日 → 中",
        };
        let flag = Arc::new(AtomicBool::new(false));
        self.stop.replace(Some(flag.clone()));
        let current = self.generation.clone();
        let generation = current.load(Ordering::Acquire);
        ui.set_translating(true);
        ui.set_translation("".into());
        ui.set_translation_caption(format!("译文   {pair}").into());
        ui.set_status("正在本机翻译…".into());
        let weak = ui.as_weak();
        let spawned = std::thread::Builder::new()
            .name("translate".into())
            .spawn(move || {
                let start = std::time::Instant::now();
                let result = translate::translate(&engine, &request, &flag);
                let elapsed = start.elapsed();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if flag.load(Ordering::Acquire) || current.load(Ordering::Acquire) != generation {
                        return;
                    }
                    ui.set_translating(false);
                    match result {
                        Ok(text) => {
                            ui.set_translation(text.into());
                            ui.set_status(
                                format!("已在本机翻译，用时 {:.1} 秒，未上传", elapsed.as_secs_f32())
                                    .into(),
                            );
                        }
                        Err(e) => {
                            ui.set_translation("".into());
                            ui.set_status(format!("翻译失败：{e}").into());
                        }
                    }
                });
            });
        if spawned.is_err() {
            self.stop.take();
            ui.set_translating(false);
            ui.set_status("无法启动翻译任务，请重试".into());
        }
    }
}
