use super::*;
use std::cell::Cell;
// Pins own only the rendered crop. Never retain a capture or its GPU texture.
pub fn show(data: image::RgbaImage) -> Result<(), slint::PlatformError> {
    let pin = Pin::new()?;
    locale::init(pin.global::<Locale>());
    let (width, height) = data.dimensions();
    pin.set_picture(slint::Image::from_rgba8(
        slint::SharedPixelBuffer::clone_from_slice(data.as_raw(), width, height),
    ));
    pin.window()
        .set_size(slint::PhysicalSize::new(width, height));
    let weak = pin.as_weak();
    pin.on_dismiss(move || {
        if let Some(pin) = weak.upgrade() {
            let _ = pin.hide();
        }
    });
    let weak = pin.as_weak();
    pin.on_drag(move || {
        if let Some(pin) = weak.upgrade() {
            pin.window().with_winit_window(|w| {
                let _ = w.drag_window();
            });
        }
    });
    let weak = pin.as_weak();
    let factor = Cell::new(1f32);
    pin.on_zoom(move |delta| {
        let Some(pin) = weak.upgrade() else {
            return;
        };
        let next = (factor.get() * if delta > 0. { 1.1 } else { 1. / 1.1 }).clamp(0.125, 4.);
        factor.set(next);
        let scaled = |v: u32| ((v as f32 * next).round() as u32).max(1);
        pin.window()
            .set_size(slint::PhysicalSize::new(scaled(width), scaled(height)));
    });
    let data = Arc::new(data);
    let snapshot = data.clone();
    pin.on_edit(move || {
        if let Err(e) = photo::edit_pin(snapshot.clone()) {
            library::error(e.to_string());
        }
    });
    let pixels = data.clone();
    let weak = pin.as_weak();
    pin.on_sample(move |x, y, copy| {
        let Some(pin) = weak.upgrade() else { return };
        let px = (x * width as f32) as u32;
        let py = (y * height as f32) as u32;
        let [r, g, b, _] = pixels.get_pixel(px.min(width - 1), py.min(height - 1)).0;
        let color = format!("#{r:02X}{g:02X}{b:02X}");
        pin.set_color_hex(color.clone().into());
        if copy {
            desktop(|d| {
                let _ = d.jobs.output.try_send(Output::Text(color));
            });
        }
    });
    pin.on_copy_image(move || {
        desktop(|d| {
            if d.jobs
                .output
                .try_send(Output::Clipboard(data.clone()))
                .is_err()
            {
                eprintln!("Clipboard busy");
            }
        })
    });
    pin.show()
}
