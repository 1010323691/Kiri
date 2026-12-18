use super::*;
use kiri_desktop::{core::ocr_provider::*, providers::*};
pub struct Profiles {
    store: OcrProviderManager,
    rows: RefCell<Vec<OcrProviderProfileDto>>,
}
pub fn bind(ui: &Recognition, enable: bool) -> Result<Option<Profiles>> {
    if !enable || settings::directory().as_os_str().is_empty() {
        return Ok(None);
    }
    let p = Profiles {
        store: OcrProviderManager::open(&settings::directory()),
        rows: Default::default(),
    };
    ui.set_profiles_enabled(true);
    refresh(ui, &p, p.store.settings());
    Ok(Some(p))
}
fn refresh(ui: &Recognition, p: &Profiles, state: OcrProviderSettingsDto) {
    let mut list = vec![slint::SharedString::from("本地 / 新配置")];
    let mut selected = 0;
    for row in &state.profiles {
        let active =
            matches!(&state.active_engine,OcrEngineRef::Profile{profile_id} if profile_id==&row.id);
        if active {
            selected = list.len() as i32;
        }
        list.push(format!("{}{}", if active { "★ " } else { "" }, row.name).into());
    }
    p.rows.replace(state.profiles);
    ui.set_profiles(slint::ModelRc::new(slint::VecModel::from(list)));
    ui.set_profile_index(selected);
    select(ui, p);
    if let Some(message) = state.warning {
        ui.set_status(message.into());
    }
}
fn current(ui: &Recognition, p: &Profiles) -> Option<OcrProviderProfileDto> {
    p.rows
        .borrow()
        .get((ui.get_profile_index() - 1) as usize)
        .cloned()
}
fn select(ui: &Recognition, p: &Profiles) {
    let row = current(ui, p);
    ui.set_api_key("".into());
    ui.set_profile_name(
        row.as_ref()
            .map(|r| r.name.as_str())
            .unwrap_or_default()
            .into(),
    );
    ui.set_endpoint(
        row.as_ref()
            .map(|r| r.base_url.as_str())
            .unwrap_or_default()
            .into(),
    );
    ui.set_model_name(
        row.as_ref()
            .map(|r| r.model.as_str())
            .unwrap_or_default()
            .into(),
    );
}
pub fn action(ui: &Recognition, profiles: &Option<Profiles>, key: &str) -> Result<()> {
    let p = profiles.as_ref().context("配置不可用")?;
    let row = current(ui, p);
    let state = match key {
        "profile-select" => {
            select(ui, p);
            return Ok(());
        }
        "profile-delete" => {
            let r = row.context("请选择配置")?;
            if rfd::MessageDialog::new()
                .set_description(format!("删除配置 {} 和关联密钥？", r.name))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                != rfd::MessageDialogResult::Yes
            {
                return Ok(());
            }
            p.store.delete(&r.id, r.revision)?
        }
        "profile-active" => p.store.set_active(
            row.map(|r| OcrEngineRef::Profile { profile_id: r.id })
                .unwrap_or_default(),
        )?,
        "profile-save" => {
            let token = ui.get_api_key().to_string();
            ui.set_api_key("".into());
            let base_url = ui.get_endpoint().trim().to_owned();
            let model = ui.get_model_name().trim().to_owned();
            destination(&base_url, &model)?;
            if let Some(old) = &row {
                ensure!(
                    old.base_url == base_url || !token.is_empty(),
                    "更换接口时请重新输入密钥"
                );
            }
            p.store.save(SaveOcrProviderProfileRequest {
                id: row.as_ref().map(|r| r.id.clone()),
                revision: row.map(|r| r.revision),
                name: ui.get_profile_name().trim().to_owned(),
                base_url,
                model,
                provider: OcrProviderPreset::CustomOpenAi,
                protocol: OcrProviderProtocol::OpenAiChatCompletions,
                api_key: (!token.is_empty()).then_some(token),
            })?
        }
        _ => anyhow::bail!("未知配置操作"),
    };
    ui.set_status("配置已更新，发送前仍需逐图确认".into());
    refresh(ui, p, state);
    Ok(())
}
pub fn credential(
    ui: &Recognition,
    profiles: &Option<Profiles>,
) -> Result<Option<(url::Url, secrecy::SecretString)>> {
    let Some(p) = profiles else { return Ok(None) };
    if !ui.get_api_key().is_empty() {
        return Ok(None);
    }
    let Some(r) = current(ui, p) else {
        return Ok(None);
    };
    ensure!(
        r.base_url == ui.get_endpoint().as_str() && r.model == ui.get_model_name().as_str(),
        "配置已改变，保存前请重新填写密钥"
    );
    let saved = p.store.resolve_remote(&r.id, r.revision, false)?;
    Ok(Some((saved.profile.endpoint()?.clone(), saved.api_key)))
}
