use super::*;
use image::RgbaImage;
use kiri_core::core::library_location::LibraryContext;
use std::sync::{
    Arc,
    mpsc::{SyncSender, sync_channel},
};

fn whole_image(frame: &RgbaImage, rect: PxRect, marks: &[render::Mark]) -> bool {
    marks.is_empty() && rect == PxRect::new(0, 0, frame.width() as _, frame.height() as _)
}

pub enum Frozen {
    #[cfg(target_os = "macos")]
    Metal(wgpu::Texture),
    #[cfg(target_os = "macos")]
    Cpu(Arc<RgbaImage>),
    #[cfg(not(target_os = "macos"))]
    Display(Arc<RgbaImage>, Box<kiri_desktop::capture::CapturedDisplay>),
}
impl Frozen {
    fn capture(_device: &wgpu::Device, _display: u32) -> anyhow::Result<Self> {
        #[cfg(target_os = "macos")]
        if let Some(texture) = macos::capture(_device, _display) {
            return Ok(Self::Metal(texture));
        }
        #[cfg(target_os = "macos")]
        {
            eprintln!("CPU capture fallback, excluded from GPU acceptance");
            let screen = xcap::Monitor::all()?
                .into_iter()
                .find(|s| s.id().ok() == Some(_display))
                .ok_or_else(|| anyhow::anyhow!("Capture display disconnected"))?;
            Ok(Self::Cpu(Arc::new(screen.capture_image()?)))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut screen = kiri_desktop::capture::current::capture_active_display()?;
            let data = screen
                .rgba
                .take()
                .ok_or_else(|| anyhow::anyhow!("Missing frozen display pixels"))?;
            screen.png_data = Default::default();
            Ok(Self::Display(data, Box::new(screen)))
        }
    }
    pub fn view(&self) -> slint::Image {
        match self {
            #[cfg(target_os = "macos")]
            Self::Metal(t) => {
                slint::Image::try_from(t.clone()).expect("validated Metal RGBA8 texture")
            }
            #[cfg(not(target_os = "macos"))]
            Self::Display(data, _) => {
                slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
                    data.as_raw(),
                    data.width(),
                    data.height(),
                ))
            }
            #[cfg(target_os = "macos")]
            Self::Cpu(data) => {
                slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
                    data.as_raw(),
                    data.width(),
                    data.height(),
                ))
            }
        }
    }
}
pub enum Job {
    Grab(Ticket, u32),
    #[cfg(target_os = "macos")]
    Read(Ticket, wgpu::Texture),
    Retire(Frozen),
}
pub type Task = Box<dyn FnOnce(&mut LibraryContext) -> anyhow::Result<()> + Send>;
pub enum Output {
    Library(Task),
    Clipboard(Arc<RgbaImage>),
    Copy(bool, Arc<RgbaImage>, PxRect, Vec<render::Mark>, f32),
    Text(String),
}
pub enum Reply {
    Text(Ticket, anyhow::Result<recognition::Report>),
    Frame(Ticket, anyhow::Result<Frozen>),
    #[cfg(target_os = "macos")]
    Pixels(Ticket, Arc<RgbaImage>),
}
pub struct Scan {
    pub ticket: Ticket,
    pub cancelled: Arc<std::sync::atomic::AtomicBool>,
    pub frame: Arc<RgbaImage>,
    pub rect: PxRect,
    pub marks: Vec<Mark>,
    pub scale: f32,
}
impl Scan {
    fn execute(&self) -> anyhow::Result<recognition::Report> {
        let r = self.rect;
        let crop = render::Export::crop(&self.frame, r, &self.marks, self.scale)?.rendered;
        let png = render::png(&crop)?;
        let mut result = recognition::Report {
            png,
            width: r.w as _,
            height: r.h as _,
            qr: true,
            text: String::new(),
            codes: vec![],
        };
        result.codes = kiri_core::qr::decode(&result.png)
            .map_err(anyhow::Error::msg)?
            .2;
        Ok(result)
    }
}
pub struct Workers {
    threads: [std::thread::JoinHandle<()>; 3],
    pub capture: SyncSender<Job>,
    pub output: SyncSender<Output>,
    pub scan: SyncSender<Scan>,
}
pub fn spawn(ui: slint::Weak<Overlay>, device: wgpu::Device, root: std::path::PathBuf) -> Workers {
    let (capture, rx) = sync_channel(6);
    let (scan, requests) = sync_channel::<Scan>(1);
    let target = ui.clone();
    let recognition = std::thread::spawn(move || {
        for request in requests {
            if request.cancelled.load(std::sync::atomic::Ordering::Acquire) {
                continue;
            }
            let reply = Reply::Text(request.ticket, request.execute());
            if target
                .upgrade_in_event_loop(move |ui| receive(&ui, reply))
                .is_err()
            {
                break;
            }
        }
    });
    let grab = std::thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            let reply = match job {
                Job::Grab(id, display) => {
                    #[cfg(feature = "probe")]
                    let t = std::time::Instant::now();
                    let frozen = Frozen::capture(&device, display);
                    #[cfg(feature = "probe")]
                    eprintln!("grab_ms={:.2}", t.elapsed().as_secs_f64() * 1000.);
                    Reply::Frame(id, frozen)
                }
                #[cfg(target_os = "macos")]
                Job::Read(id, t) => Reply::Pixels(id, Arc::new(macos::pixels(&t))),
                Job::Retire(frame) => {
                    #[cfg(target_os = "macos")]
                    if let Frozen::Metal(texture) = &frame {
                        texture.destroy();
                    }
                    drop(frame);
                    let _ = device.poll(wgpu::PollType::Poll);
                    continue;
                }
            };
            if ui
                .upgrade_in_event_loop(move |ui| receive(&ui, reply))
                .is_err()
            {
                break;
            }
        }
    });
    let (output, commands) = sync_channel(2);
    let write = std::thread::spawn(move || {
        // Keep clipboard ownership alive between captures on X11.
        let mut clipboard = None;
        let mut context = None;
        let config = settings::config(&root);
        for job in commands {
            let result = (|| -> anyhow::Result<()> {
                if let Output::Library(task) = job {
                    if context.is_none() {
                        context = Some(LibraryContext::resident(root.clone(), config.clone())?);
                    }
                    return task(context.as_mut().unwrap());
                }
                if let Output::Copy(true, frame, rect, marks, scale) = job {
                    let data = if whole_image(&frame, rect, &marks) {
                        Arc::unwrap_or_clone(frame)
                    } else {
                        render::Export::crop(&frame, rect, &marks, scale)?.rendered
                    };
                    slint::invoke_from_event_loop(move || {
                        if let Err(e) = pin::show(data) {
                            eprintln!("Pin failed: {e}");
                        }
                    })?;
                    return Ok(());
                }
                if clipboard.is_none() {
                    clipboard = Some(arboard::Clipboard::new()?);
                }
                let target = clipboard.as_mut().unwrap();
                match job {
                    Output::Library(_) => unreachable!(),
                    Output::Clipboard(data) => target.set_image(arboard::ImageData {
                        width: data.width() as _,
                        height: data.height() as _,
                        bytes: std::borrow::Cow::Borrowed(data.as_raw()),
                    })?,
                    Output::Copy(_, frame, rect, marks, scale) => {
                        // An unmarked scroll document is already the final image. Avoid two full-size copies.
                        let export = if whole_image(&frame, rect, &marks) {
                            None
                        } else {
                            Some(render::Export::crop(&frame, rect, &marks, scale)?)
                        };
                        let pixels = export.as_ref().map_or(frame.as_ref(), |e| &e.rendered);
                        target.set_image(arboard::ImageData {
                            width: rect.w as _,
                            height: rect.h as _,
                            bytes: std::borrow::Cow::Borrowed(pixels.as_raw()),
                        })?;
                        if settings::AUTO_SAVE.load(Ordering::Acquire) {
                            if context.is_none() {
                                context =
                                    Some(LibraryContext::resident(root.clone(), config.clone())?);
                            }
                            let ctx = context.as_mut().unwrap();
                            let asset = if let Some(e) = &export {
                                e.persist(ctx.library_mut()?)?
                            } else {
                                ctx.library_mut()?.import_data(
                                    &render::png(pixels)?,
                                    kiri_core::core::asset::CaptureKind::Image,
                                    "png",
                                    rect.w as i64,
                                    rect.h as i64,
                                    None,
                                    None,
                                    None,
                                )?
                            };
                            let id = asset.id;
                            let thumb = image::DynamicImage::ImageRgba8(match export {
                                Some(e) => e.rendered,
                                None => Arc::unwrap_or_clone(frame),
                            })
                            .thumbnail(184, 184)
                            .into_rgba8();
                            let _ = slint::invoke_from_event_loop(move || {
                                let _ =
                                    feedback::saved(id, thumb, format!("{} × {}", rect.w, rect.h));
                            });
                            if settings::INDEX.load(Ordering::Acquire) {
                                recognition::index(ctx, &asset);
                            }
                            let _ = slint::invoke_from_event_loop(library::refresh);
                        }
                    }
                    Output::Text(value) => target.set_text(value)?,
                }
                Ok(())
            })();
            if let Err(e) = result {
                eprintln!("Output failed: {e:#}");
                let _ = slint::invoke_from_event_loop(move || library::error(format!("{e}")));
            }
        }
    });
    Workers {
        threads: [recognition, grab, write],
        capture,
        output,
        scan,
    }
}

// Only at process exit. An overlay dismissal must never block the event loop.
impl Workers {
    pub fn shutdown(self) {
        drop((self.capture, self.output, self.scan));
        for worker in self.threads {
            if worker.join().is_err() {
                eprintln!("Worker exited unexpectedly");
            }
        }
    }
}
