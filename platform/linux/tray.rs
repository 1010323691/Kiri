use super::*;
use ksni::blocking::TrayMethods;
pub struct Tray(slint::Weak<Overlay>);
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        settings::APP_ID.into()
    }
    fn title(&self) -> String {
        "Kiri Slint".into()
    }
    fn icon_name(&self) -> String {
        "camera-photo".into()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.0.upgrade_in_event_loop(|u| library::open(&u));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        commands::MENU
            .into_iter()
            .map(|(label, i)| {
                ksni::menu::StandardItem {
                    label: label.into(),
                    activate: Box::new(move |t: &mut Self| {
                        let _ = t.0.upgrade_in_event_loop(move |u| commands::tray(&u, i));
                    }),
                    ..Default::default()
                }
                .into()
            })
            .collect()
    }
}
pub fn install(ui: &Overlay) -> anyhow::Result<ksni::blocking::Handle<Tray>> {
    Ok(Tray(ui.as_weak()).spawn()?)
}
