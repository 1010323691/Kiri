use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
};

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::ocr_provider::{
    CredentialMetadataChange, OcrEngineRef, OcrProviderError, OcrProviderPreset,
    OcrProviderProfileMetadata, OcrProviderProtocol, OcrProviderStore,
    PersistedOcrProviderSettings, SaveProfileMetadata, OCR_PROVIDER_SCHEMA_VERSION,
};

const CREDENTIAL_SERVICE: &str = "io.github.gao1010323691.kirislint.ocr-provider";
const CREDENTIAL_JOURNAL_FILENAME: &str = "ocr-provider-credential-journal.json";
const CREDENTIAL_JOURNAL_SCHEMA_VERSION: u32 = 1;
const CREDENTIAL_WARNING: &str = "Some OCR credentials could not be read from system storage.";
const CREDENTIAL_CLEANUP_WARNING: &str =
    "An old OCR credential could not be removed from system storage.";
const SETTINGS_UNAVAILABLE_WARNING: &str =
    "Remote OCR settings are unavailable. Local OCR remains enabled.";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProviderProfileDto {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub provider: OcrProviderPreset,
    pub protocol: OcrProviderProtocol,
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProviderSettingsDto {
    pub schema_version: u32,
    pub active_engine: OcrEngineRef,
    pub profiles: Vec<OcrProviderProfileDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Intentionally does not derive `Debug`: it can contain an API key.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOcrProviderProfileRequest {
    pub id: Option<String>,
    pub revision: Option<u64>,
    pub name: String,
    pub provider: OcrProviderPreset,
    pub protocol: OcrProviderProtocol,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProfileDisclosureDto {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub provider: OcrProviderPreset,
    pub origin: String,
    pub model: String,
    pub has_api_key: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedOcrRequestDto {
    pub request_id: String,
    pub engine: OcrEngineRef,
    pub image_width: u32,
    pub image_height: u32,
    pub byte_length: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<OcrProfileDisclosureDto>,
}

pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError>;
    fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError>;
    fn delete(&self, account: &str) -> Result<(), CredentialError>;
}

pub struct SystemSecretStore;

impl SecretStore for SystemSecretStore {
    fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError> {
        #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
        {
            let entry = keyring::Entry::new(CREDENTIAL_SERVICE, account)
                .map_err(|_| CredentialError::Unavailable)?;
            match entry.get_password() {
                Ok(value) => Ok(Some(value.into())),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(_) => Err(CredentialError::Unavailable),
            }
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            let _ = account;
            Err(CredentialError::Unavailable)
        }
    }

    fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError> {
        #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
        {
            let entry = keyring::Entry::new(CREDENTIAL_SERVICE, account)
                .map_err(|_| CredentialError::Unavailable)?;
            entry
                .set_password(secret.expose_secret())
                .map_err(|_| CredentialError::Unavailable)
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            let _ = (account, secret);
            Err(CredentialError::Unavailable)
        }
    }

    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
        {
            let entry = keyring::Entry::new(CREDENTIAL_SERVICE, account)
                .map_err(|_| CredentialError::Unavailable)?;
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(CredentialError::Unavailable),
            }
        }
        #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
        {
            let _ = account;
            Err(CredentialError::Unavailable)
        }
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum CredentialError {
    #[error("system credential storage is unavailable")]
    Unavailable,
}

enum ProviderManagerState {
    Ready {
        store: OcrProviderStore,
        warning: Option<String>,
    },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CredentialJournal {
    schema_version: u32,
    operation: CredentialJournalOperation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum CredentialJournalOperation {
    Replace {
        profile_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        old_credential_id: Option<String>,
        new_credential_id: String,
    },
    Delete {
        profile_id: String,
        credential_id: String,
    },
}

struct CredentialJournalStore {
    path: PathBuf,
}

impl CredentialJournalStore {
    fn new(config_dir: &Path) -> Self {
        Self {
            path: config_dir.join(CREDENTIAL_JOURNAL_FILENAME),
        }
    }

    fn load(&self) -> Result<Option<CredentialJournal>, OcrManagerError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(OcrManagerError::StorageUnavailable),
        };
        let journal: CredentialJournal =
            serde_json::from_slice(&bytes).map_err(|_| OcrManagerError::StorageUnavailable)?;
        validate_credential_journal(&journal)?;
        Ok(Some(journal))
    }

    fn write(&self, operation: CredentialJournalOperation) -> Result<(), OcrManagerError> {
        let journal = CredentialJournal {
            schema_version: CREDENTIAL_JOURNAL_SCHEMA_VERSION,
            operation,
        };
        validate_credential_journal(&journal)?;
        let parent = self
            .path
            .parent()
            .ok_or(OcrManagerError::StorageUnavailable)?;
        fs::create_dir_all(parent).map_err(|_| OcrManagerError::StorageUnavailable)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .map_err(|_| OcrManagerError::StorageUnavailable)?;
        serde_json::to_writer_pretty(temporary.as_file_mut(), &journal)
            .map_err(|_| OcrManagerError::StorageUnavailable)?;
        temporary
            .as_file_mut()
            .write_all(b"\n")
            .map_err(|_| OcrManagerError::StorageUnavailable)?;
        temporary
            .as_file_mut()
            .sync_all()
            .map_err(|_| OcrManagerError::StorageUnavailable)?;
        temporary
            .persist(&self.path)
            .map_err(|_| OcrManagerError::StorageUnavailable)?;
        sync_parent_directory(parent)?;
        Ok(())
    }

    fn clear(&self) -> Result<(), OcrManagerError> {
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(OcrManagerError::StorageUnavailable),
        }
        let parent = self
            .path
            .parent()
            .ok_or(OcrManagerError::StorageUnavailable)?;
        sync_parent_directory(parent)
    }
}

fn sync_parent_directory(parent: &Path) -> Result<(), OcrManagerError> {
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| OcrManagerError::StorageUnavailable)?;
    #[cfg(not(unix))]
    let _ = parent;
    Ok(())
}

fn validate_credential_journal(journal: &CredentialJournal) -> Result<(), OcrManagerError> {
    if journal.schema_version != CREDENTIAL_JOURNAL_SCHEMA_VERSION {
        return Err(OcrManagerError::StorageUnavailable);
    }
    let valid_id = |value: &str| {
        uuid::Uuid::parse_str(value)
            .map(|id| id.to_string() == value)
            .unwrap_or(false)
    };
    match &journal.operation {
        CredentialJournalOperation::Replace {
            profile_id,
            old_credential_id,
            new_credential_id,
        } => {
            if !valid_id(profile_id)
                || !valid_id(new_credential_id)
                || old_credential_id
                    .as_deref()
                    .is_some_and(|id| !valid_id(id) || id == new_credential_id)
            {
                return Err(OcrManagerError::StorageUnavailable);
            }
        }
        CredentialJournalOperation::Delete {
            profile_id,
            credential_id,
        } => {
            if !valid_id(profile_id) || !valid_id(credential_id) {
                return Err(OcrManagerError::StorageUnavailable);
            }
        }
    }
    Ok(())
}

fn reconcile_credential_journal(
    journal_store: &CredentialJournalStore,
    provider_store: &OcrProviderStore,
    secrets: &dyn SecretStore,
) -> Result<(), OcrManagerError> {
    let Some(journal) = journal_store.load()? else {
        return Ok(());
    };
    match journal.operation {
        CredentialJournalOperation::Replace {
            profile_id,
            old_credential_id,
            new_credential_id,
        } => {
            let metadata_points_to_new = provider_store
                .profile(&profile_id)
                .and_then(|profile| profile.credential_id.as_deref())
                == Some(new_credential_id.as_str());
            if metadata_points_to_new {
                if let Some(old_credential_id) = old_credential_id {
                    secrets.delete(&credential_account(&profile_id, &old_credential_id))?;
                }
            } else {
                secrets.delete(&credential_account(&profile_id, &new_credential_id))?;
            }
        }
        CredentialJournalOperation::Delete {
            profile_id,
            credential_id,
        } => {
            let metadata_still_points_to_old = provider_store
                .profile(&profile_id)
                .and_then(|profile| profile.credential_id.as_deref())
                == Some(credential_id.as_str());
            if !metadata_still_points_to_old {
                secrets.delete(&credential_account(&profile_id, &credential_id))?;
            }
        }
    }
    journal_store.clear()
}

pub struct OcrProviderManager {
    state: Mutex<ProviderManagerState>,
    secrets: Arc<dyn SecretStore>,
    journal: Option<CredentialJournalStore>,
}

impl OcrProviderManager {
    pub fn open(config_dir: &Path) -> Self {
        Self::with_secret_store(config_dir, Arc::new(SystemSecretStore))
    }

    fn with_secret_store(config_dir: &Path, secrets: Arc<dyn SecretStore>) -> Self {
        let journal = CredentialJournalStore::new(config_dir);
        let state = match OcrProviderStore::open(config_dir) {
            Ok(store) => {
                let warning = reconcile_credential_journal(&journal, &store, secrets.as_ref())
                    .err()
                    .map(|_| CREDENTIAL_CLEANUP_WARNING.into());
                ProviderManagerState::Ready { store, warning }
            }
            Err(_) => ProviderManagerState::Unavailable,
        };
        Self {
            state: Mutex::new(state),
            secrets,
            journal: Some(journal),
        }
    }

    fn reconcile_pending_journal(&self, store: &OcrProviderStore) -> Result<(), OcrManagerError> {
        let journal = self
            .journal
            .as_ref()
            .ok_or(OcrManagerError::StorageUnavailable)?;
        reconcile_credential_journal(journal, store, self.secrets.as_ref())
    }

    pub fn settings(&self) -> OcrProviderSettingsDto {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            ProviderManagerState::Ready { store, warning } => {
                let mut settings =
                    settings_dto(store.settings(), self.secrets.as_ref(), warning.clone());
                if settings.active_engine == OcrEngineRef::Local
                    && store.settings().active_engine != OcrEngineRef::Local
                    && store
                        .plan_set_active(OcrEngineRef::Local)
                        .and_then(|next| store.commit(next))
                        .is_err()
                {
                    *warning = Some(SETTINGS_UNAVAILABLE_WARNING.into());
                    settings.warning = warning.clone();
                }
                settings
            }
            ProviderManagerState::Unavailable => unavailable_settings(),
        }
    }

    pub fn save(
        &self,
        request: SaveOcrProviderProfileRequest,
    ) -> Result<OcrProviderSettingsDto, OcrManagerError> {
        let SaveOcrProviderProfileRequest {
            id,
            revision,
            name,
            provider,
            protocol,
            base_url,
            model,
            api_key,
        } = request;
        let replacement_secret = match api_key {
            None => None,
            Some(value) if value.is_empty() => None,
            Some(value) => Some(validate_api_key(value)?),
        };
        let new_credential_id = replacement_secret
            .as_ref()
            .map(|_| uuid::Uuid::new_v4().to_string());

        let mut state = self.state.lock().unwrap();
        let ProviderManagerState::Ready { store, warning } = &mut *state else {
            return Err(OcrManagerError::SettingsUnavailable);
        };
        if let Err(error) = self.reconcile_pending_journal(store) {
            *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
            return Err(error);
        }

        let old_credential_id = id
            .as_deref()
            .and_then(|profile_id| store.profile(profile_id))
            .and_then(|profile| profile.credential_id.clone());
        let credential_change = new_credential_id
            .clone()
            .map(CredentialMetadataChange::Replace)
            .unwrap_or(CredentialMetadataChange::Preserve);
        let metadata = SaveProfileMetadata {
            id,
            revision,
            name,
            provider,
            protocol,
            base_url,
            model,
        };
        let (next, profile) = store.plan_save(metadata, credential_change)?;

        if let (Some(secret), Some(new_credential_id)) =
            (replacement_secret.as_ref(), new_credential_id.as_ref())
        {
            let journal = self
                .journal
                .as_ref()
                .ok_or(OcrManagerError::StorageUnavailable)?;
            journal.write(CredentialJournalOperation::Replace {
                profile_id: profile.id.clone(),
                old_credential_id,
                new_credential_id: new_credential_id.clone(),
            })?;

            let new_account = credential_account(&profile.id, new_credential_id);
            if let Err(error) = self.secrets.set(&new_account, secret) {
                if self.reconcile_pending_journal(store).is_err() {
                    *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
                }
                return Err(error.into());
            }

            if let Err(error) = store.commit(next) {
                if self.reconcile_pending_journal(store).is_err() {
                    *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
                }
                return Err(error.into());
            }
            if self.reconcile_pending_journal(store).is_err() {
                *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
            }
        } else {
            store.commit(next)?;
        }
        Ok(settings_dto(
            store.settings(),
            self.secrets.as_ref(),
            warning.clone(),
        ))
    }

    pub fn delete(
        &self,
        profile_id: &str,
        revision: u64,
    ) -> Result<OcrProviderSettingsDto, OcrManagerError> {
        let mut state = self.state.lock().unwrap();
        let ProviderManagerState::Ready { store, warning } = &mut *state else {
            return Err(OcrManagerError::SettingsUnavailable);
        };
        if let Err(error) = self.reconcile_pending_journal(store) {
            *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
            return Err(error);
        }
        let (next, profile) = store.plan_delete(profile_id, revision)?;
        if let Some(credential_id) = &profile.credential_id {
            let journal = self
                .journal
                .as_ref()
                .ok_or(OcrManagerError::StorageUnavailable)?;
            journal.write(CredentialJournalOperation::Delete {
                profile_id: profile.id.clone(),
                credential_id: credential_id.clone(),
            })?;
            if let Err(error) = store.commit(next) {
                if self.reconcile_pending_journal(store).is_err() {
                    *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
                }
                return Err(error.into());
            }
            if self.reconcile_pending_journal(store).is_err() {
                *warning = Some(CREDENTIAL_CLEANUP_WARNING.into());
            }
        } else {
            store.commit(next)?;
        }
        Ok(settings_dto(
            store.settings(),
            self.secrets.as_ref(),
            warning.clone(),
        ))
    }

    pub fn set_active(
        &self,
        active_engine: OcrEngineRef,
    ) -> Result<OcrProviderSettingsDto, OcrManagerError> {
        let mut state = self.state.lock().unwrap();
        let ProviderManagerState::Ready { store, warning } = &mut *state else {
            return Err(OcrManagerError::SettingsUnavailable);
        };
        if let OcrEngineRef::Profile { profile_id } = &active_engine {
            let profile = store
                .profile(profile_id)
                .ok_or(OcrManagerError::ProfileNotFound)?;
            let credential_id = profile
                .credential_id
                .as_deref()
                .ok_or(OcrManagerError::CredentialMissing)?;
            if self
                .secrets
                .get(&credential_account(&profile.id, credential_id))?
                .is_none()
            {
                return Err(OcrManagerError::CredentialMissing);
            }
        }
        let next = store.plan_set_active(active_engine)?;
        store.commit(next)?;
        Ok(settings_dto(
            store.settings(),
            self.secrets.as_ref(),
            warning.clone(),
        ))
    }

    pub fn prepared_engine(&self) -> Result<PreparedEngine, OcrManagerError> {
        let mut state = self.state.lock().unwrap();
        let ProviderManagerState::Ready { store, warning } = &mut *state else {
            return Ok(PreparedEngine::Local);
        };
        match store.settings().active_engine.clone() {
            OcrEngineRef::Local => Ok(PreparedEngine::Local),
            OcrEngineRef::Profile { profile_id } => {
                let profile = store
                    .profile(&profile_id)
                    .cloned()
                    .ok_or(OcrManagerError::ProfileNotFound)?;
                let has_api_key = match &profile.credential_id {
                    Some(credential_id) => self
                        .secrets
                        .get(&credential_account(&profile.id, credential_id))
                        .map(|secret| secret.is_some()),
                    None => Ok(false),
                };
                match has_api_key {
                    Ok(true) => Ok(PreparedEngine::Profile {
                        profile,
                        has_api_key: true,
                    }),
                    _ => {
                        *warning = Some(CREDENTIAL_WARNING.into());
                        if store
                            .plan_set_active(OcrEngineRef::Local)
                            .and_then(|next| store.commit(next))
                            .is_err()
                        {
                            *warning = Some(SETTINGS_UNAVAILABLE_WARNING.into());
                        }
                        Ok(PreparedEngine::Local)
                    }
                }
            }
        }
    }

    pub fn resolve_remote(
        &self,
        profile_id: &str,
        revision: u64,
        require_active: bool,
    ) -> Result<ResolvedRemoteProfile, OcrManagerError> {
        let state = self.state.lock().unwrap();
        let ProviderManagerState::Ready { store, .. } = &*state else {
            return Err(OcrManagerError::SettingsUnavailable);
        };
        if require_active
            && !matches!(&store.settings().active_engine,
                OcrEngineRef::Profile { profile_id: active } if active == profile_id)
        {
            return Err(OcrManagerError::RevisionConflict);
        }
        let profile = store
            .profile(profile_id)
            .filter(|profile| profile.revision == revision)
            .cloned()
            .ok_or(OcrManagerError::RevisionConflict)?;
        let credential_id = profile
            .credential_id
            .as_deref()
            .ok_or(OcrManagerError::CredentialMissing)?;
        let api_key = self
            .secrets
            .get(&credential_account(&profile.id, credential_id))?
            .ok_or(OcrManagerError::CredentialMissing)?;
        Ok(ResolvedRemoteProfile { profile, api_key })
    }
}

pub struct ResolvedRemoteProfile {
    pub profile: OcrProviderProfileMetadata,
    pub api_key: SecretString,
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum OcrManagerError {
    #[error("remote OCR settings are unavailable")]
    SettingsUnavailable,
    #[error("OCR provider profile was not found")]
    ProfileNotFound,
    #[error("OCR provider profile changed; prepare the request again")]
    RevisionConflict,
    #[error("OCR provider credential is missing")]
    CredentialMissing,
    #[error("OCR provider credential is invalid")]
    InvalidCredential,
    #[error("system credential storage is unavailable")]
    CredentialUnavailable,
    #[error("OCR provider settings could not be saved")]
    StorageUnavailable,
    #[error("OCR provider request is invalid")]
    InvalidRequest,
}

impl From<OcrProviderError> for OcrManagerError {
    fn from(value: OcrProviderError) -> Self {
        match value {
            OcrProviderError::StorageUnavailable | OcrProviderError::InvalidSettings => {
                Self::StorageUnavailable
            }
            OcrProviderError::InvalidRequest => Self::InvalidRequest,
            OcrProviderError::ProfileNotFound => Self::ProfileNotFound,
            OcrProviderError::RevisionConflict => Self::RevisionConflict,
        }
    }
}

impl From<CredentialError> for OcrManagerError {
    fn from(_: CredentialError) -> Self {
        Self::CredentialUnavailable
    }
}

fn validate_api_key(value: String) -> Result<SecretString, OcrManagerError> {
    // Windows Credential Manager limits the stored blob to 2560 bytes. Use
    // the strictest supported target limit everywhere so profiles remain
    // portable between Kiri installations.
    let utf16_bytes = value
        .encode_utf16()
        .count()
        .checked_mul(2)
        .ok_or(OcrManagerError::InvalidCredential)?;
    if value.trim() != value
        || value.is_empty()
        || utf16_bytes > 2_560
        || value.chars().any(char::is_control)
    {
        return Err(OcrManagerError::InvalidCredential);
    }
    Ok(value.into())
}

fn credential_account(profile_id: &str, credential_id: &str) -> String {
    format!("{profile_id}:{credential_id}")
}

fn unavailable_settings() -> OcrProviderSettingsDto {
    OcrProviderSettingsDto {
        schema_version: OCR_PROVIDER_SCHEMA_VERSION,
        active_engine: OcrEngineRef::Local,
        profiles: Vec::new(),
        warning: Some(SETTINGS_UNAVAILABLE_WARNING.into()),
    }
}

fn settings_dto(
    settings: &PersistedOcrProviderSettings,
    secrets: &dyn SecretStore,
    mut warning: Option<String>,
) -> OcrProviderSettingsDto {
    let profiles: Vec<OcrProviderProfileDto> = settings
        .profiles
        .iter()
        .map(|profile| {
            let has_api_key = profile
                .credential_id
                .as_ref()
                .map(|credential_id| secrets.get(&credential_account(&profile.id, credential_id)))
                .transpose()
                .map(|secret| secret.flatten().is_some())
                .unwrap_or_else(|_| {
                    warning = Some(CREDENTIAL_WARNING.into());
                    false
                });
            OcrProviderProfileDto {
                id: profile.id.clone(),
                revision: profile.revision,
                name: profile.name.clone(),
                provider: profile.provider,
                protocol: profile.protocol,
                base_url: profile.base_url.clone(),
                model: profile.model.clone(),
                has_api_key,
            }
        })
        .collect();
    let active_engine = match &settings.active_engine {
        OcrEngineRef::Profile { profile_id }
            if profiles
                .iter()
                .any(|profile| profile.id == *profile_id && profile.has_api_key) =>
        {
            settings.active_engine.clone()
        }
        OcrEngineRef::Profile { .. } => {
            warning.get_or_insert_with(|| CREDENTIAL_WARNING.into());
            OcrEngineRef::Local
        }
        OcrEngineRef::Local => OcrEngineRef::Local,
    };
    OcrProviderSettingsDto {
        schema_version: settings.schema_version,
        active_engine,
        profiles,
        warning,
    }
}

#[derive(Clone)]
pub enum PreparedEngine {
    Local,
    Profile {
        profile: OcrProviderProfileMetadata,
        has_api_key: bool,
    },
}
