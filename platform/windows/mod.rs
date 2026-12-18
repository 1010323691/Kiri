use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait};
pub fn cpal_input_device(selected: Option<&str>) -> Result<cpal::Device> {
    let host = cpal::default_host();
    match selected {
        Some(id) => host
            .input_devices()?
            .find(|d| d.id().is_ok_and(|v| v.to_string() == id))
            .context(crate::microphone::devices::SELECTED_UNAVAILABLE),
        None => host
            .default_input_device()
            .context("No microphone input device is available."),
    }
}
