include!("provider_store.rs");
use std::sync::{atomic::{AtomicU64,Ordering},Weak};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
const PENDING_TTL: Duration = Duration::from_secs(5 * 60);
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrRequestOwner {
    pub label: String,
    pub capture_id: uuid::Uuid,
}

impl OcrRequestOwner {
    pub fn history() -> Self {
        // The resident library has one request slot and no capture session.
        Self { label: "library".into(), capture_id: uuid::Uuid::nil() }
    }
}

impl PreparedEngine {
    fn dto(&self) -> Result<(OcrEngineRef, Option<OcrProfileDisclosureDto>), OcrManagerError> {
        match self {
            Self::Local => Ok((OcrEngineRef::Local, None)),
            Self::Profile {
                profile,
                has_api_key,
            } => Ok((
                OcrEngineRef::Profile {
                    profile_id: profile.id.clone(),
                },
                Some(OcrProfileDisclosureDto {
                    id: profile.id.clone(),
                    revision: profile.revision,
                    name: profile.name.clone(),
                    provider: profile.provider,
                    origin: profile.origin()?,
                    model: profile.model.clone(),
                    has_api_key: *has_api_key,
                }),
            )),
        }
    }
}

struct PendingOcrRequest {
    owner: OcrRequestOwner,
    created_at: Instant,
    in_flight: bool,
    cancellation: CancellationToken,
    png: Arc<[u8]>,
    engine: PreparedEngine,
    history_source: Option<crate::ocr_source::SavedOcrSource>,
}

pub struct OcrRequestLease {
    pub request_id: String,
    pub png: Arc<[u8]>,
    pub engine: PreparedEngine,
    pub cancellation: CancellationToken,
    pub(crate) history_source: Option<crate::ocr_source::SavedOcrSource>,
}

pub struct OcrRequestController {
    pending: Mutex<HashMap<String, PendingOcrRequest>>,
    history_generation: AtomicU64,
    ttl: Duration,
}

impl Default for OcrRequestController {
    fn default() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            history_generation: AtomicU64::new(0),
            ttl: PENDING_TTL,
        }
    }
}

impl OcrRequestController {
    pub fn prepare(
        self: &Arc<Self>,
        owner: OcrRequestOwner,
        png: Vec<u8>,
        dimensions: (u32, u32),
        engine: PreparedEngine,
        history_source: Option<crate::ocr_source::SavedOcrSource>,
    ) -> Result<PreparedOcrRequestDto, OcrRequestError> {
        self.prepare_inner(owner, png, dimensions, engine, history_source, None)
    }

    pub fn history_generation(&self) -> u64 {
        self.history_generation.load(Ordering::Acquire)
    }

    pub fn prepare_history(
        self: &Arc<Self>,
        png: Vec<u8>,
        dimensions: (u32, u32),
        engine: PreparedEngine,
        history_source: Option<crate::ocr_source::SavedOcrSource>,
        expected_generation: u64,
    ) -> Result<PreparedOcrRequestDto, OcrRequestError> {
        self.prepare_inner(
            OcrRequestOwner::history(),
            png,
            dimensions,
            engine,
            history_source,
            Some(expected_generation),
        )
    }

    fn prepare_inner(
        self: &Arc<Self>,
        owner: OcrRequestOwner,
        png: Vec<u8>,
        dimensions: (u32, u32),
        engine: PreparedEngine,
        history_source: Option<crate::ocr_source::SavedOcrSource>,
        expected_history_generation: Option<u64>,
    ) -> Result<PreparedOcrRequestDto, OcrRequestError> {
        let (image_width, image_height) = dimensions;
        if owner.label.is_empty() || png.is_empty() || image_width == 0 || image_height == 0 {
            return Err(OcrRequestError::InvalidRequest);
        }
        let request_id = uuid::Uuid::new_v4().to_string();
        let byte_length = png.len();
        let (engine_dto, profile) = engine.dto().map_err(|_| OcrRequestError::InvalidRequest)?;
        let mut pending = self.pending.lock().unwrap();
        if expected_history_generation
            .is_some_and(|generation| generation != self.history_generation())
        {
            return Err(OcrRequestError::Canceled);
        }
        purge_expired(&mut pending, self.ttl);
        pending.retain(|_, request| {
            let keep = request.owner != owner;
            if !keep {
                request.cancellation.cancel();
            }
            keep
        });
        pending.insert(
            request_id.clone(),
            PendingOcrRequest {
                owner,
                created_at: Instant::now(),
                in_flight: false,
                cancellation: CancellationToken::new(),
                png: png.into(),
                engine,
                history_source,
            },
        );
        drop(pending);
        schedule_expiry(Arc::downgrade(self), request_id.clone(), self.ttl);
        Ok(PreparedOcrRequestDto {
            request_id,
            engine: engine_dto,
            image_width,
            image_height,
            byte_length,
            profile,
        })
    }

    pub fn begin(
        &self,
        owner: &OcrRequestOwner,
        request_id: &str,
    ) -> Result<OcrRequestLease, OcrRequestError> {
        let mut pending = self.pending.lock().unwrap();
        purge_expired(&mut pending, self.ttl);
        let request = pending
            .get_mut(request_id)
            .ok_or(OcrRequestError::NotFound)?;
        if &request.owner != owner {
            return Err(OcrRequestError::WrongOwner);
        }
        if request.in_flight {
            return Err(OcrRequestError::Busy);
        }
        request.in_flight = true;
        Ok(OcrRequestLease {
            request_id: request_id.into(),
            png: request.png.clone(),
            engine: request.engine.clone(),
            cancellation: request.cancellation.clone(),
            history_source: request.history_source.clone(),
        })
    }

    pub fn complete(&self, lease: &OcrRequestLease) {
        self.pending.lock().unwrap().remove(&lease.request_id);
    }

    pub fn restore_after_failure(&self, lease: &OcrRequestLease) {
        let mut pending = self.pending.lock().unwrap();
        if let Some(request) = pending.get_mut(&lease.request_id) {
            if request.created_at.elapsed() < self.ttl {
                request.in_flight = false;
            } else {
                pending.remove(&lease.request_id);
            }
        }
    }

    pub fn cancel(&self, owner: &OcrRequestOwner, request_id: &str) -> Result<(), OcrRequestError> {
        let mut pending = self.pending.lock().unwrap();
        purge_expired(&mut pending, self.ttl);
        match pending.get(request_id) {
            Some(request) if &request.owner != owner => Err(OcrRequestError::WrongOwner),
            Some(_) => {
                if let Some(request) = pending.remove(request_id) {
                    request.cancellation.cancel();
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    pub fn clear_owner(&self, owner: &OcrRequestOwner) {
        if owner == &OcrRequestOwner::history() {
            // Invalidate history preparation that has not registered its request yet.
            // The pending lock orders the generation check with this cleanup.
            self.history_generation.fetch_add(1, Ordering::AcqRel);
        }
        self.pending.lock().unwrap().retain(|_, request| {
            let keep = &request.owner != owner;
            if !keep {
                request.cancellation.cancel();
            }
            keep
        });
    }

    #[cfg(test)]
    fn with_ttl(ttl: Duration) -> Arc<Self> {
        Arc::new(Self {
            pending: Mutex::new(HashMap::new()),
            history_generation: AtomicU64::new(0),
            ttl,
        })
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum OcrRequestError {
    #[error("The OCR request was canceled.")]
    Canceled,
    #[error("prepared OCR request is invalid")]
    InvalidRequest,
    #[error("prepared OCR request was not found or expired")]
    NotFound,
    #[error("prepared OCR request belongs to another window")]
    WrongOwner,
    #[error("prepared OCR request is already running")]
    Busy,
}

fn purge_expired(pending: &mut HashMap<String, PendingOcrRequest>, ttl: Duration) {
    pending.retain(|_, request| {
        let keep = request.created_at.elapsed() < ttl;
        if !keep {
            request.cancellation.cancel();
        }
        keep
    });
}

fn schedule_expiry(controller: Weak<OcrRequestController>, request_id: String, ttl: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(ttl).await;
        if let Some(controller) = controller.upgrade() {
            let mut pending = controller.pending.lock().unwrap();
            if pending
                .get(&request_id)
                .is_some_and(|request| request.created_at.elapsed() >= controller.ttl)
            {
                if let Some(request) = pending.remove(&request_id) {
                    request.cancellation.cancel();
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ocr_provider::{OPEN_AI_BASE_URL, OPEN_AI_MODEL};
    use std::fs;

    #[derive(Default)]
    struct MemorySecrets(Mutex<HashMap<String, String>>);

    impl SecretStore for MemorySecrets {
        fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError> {
            Ok(self.0.lock().unwrap().get(account).cloned().map(Into::into))
        }

        fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError> {
            self.0
                .lock()
                .unwrap()
                .insert(account.into(), secret.expose_secret().into());
            Ok(())
        }

        fn delete(&self, account: &str) -> Result<(), CredentialError> {
            self.0.lock().unwrap().remove(account);
            Ok(())
        }
    }

    fn save_request(api_key: Option<&str>) -> SaveOcrProviderProfileRequest {
        SaveOcrProviderProfileRequest {
            id: None,
            revision: None,
            name: "OpenAI".into(),
            provider: OcrProviderPreset::OpenAi,
            protocol: OcrProviderProtocol::OpenAiChatCompletions,
            base_url: OPEN_AI_BASE_URL.into(),
            model: OPEN_AI_MODEL.into(),
            api_key: api_key.map(Into::into),
        }
    }

    fn seed_profile_metadata(directory: &Path, credential_id: &str) -> OcrProviderProfileMetadata {
        let mut store = OcrProviderStore::open(directory).unwrap();
        let (next, profile) = store
            .plan_save(
                SaveProfileMetadata {
                    id: None,
                    revision: None,
                    name: "OpenAI".into(),
                    provider: OcrProviderPreset::OpenAi,
                    protocol: OcrProviderProtocol::OpenAiChatCompletions,
                    base_url: OPEN_AI_BASE_URL.into(),
                    model: OPEN_AI_MODEL.into(),
                },
                CredentialMetadataChange::Replace(credential_id.into()),
            )
            .unwrap();
        store.commit(next).unwrap();
        profile
    }

    fn insert_memory_secret(
        secrets: &MemorySecrets,
        profile_id: &str,
        credential_id: &str,
        value: &str,
    ) {
        secrets
            .0
            .lock()
            .unwrap()
            .insert(credential_account(profile_id, credential_id), value.into());
    }

    fn has_memory_secret(secrets: &MemorySecrets, profile_id: &str, credential_id: &str) -> bool {
        secrets
            .0
            .lock()
            .unwrap()
            .contains_key(&credential_account(profile_id, credential_id))
    }

    fn owner() -> OcrRequestOwner {
        OcrRequestOwner {
            label: "overlay".into(),
            capture_id: uuid::Uuid::new_v4(),
        }
    }

    #[test]
    fn manager_defaults_local_and_never_serializes_credential_pointer() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets);
        assert_eq!(manager.settings().active_engine, OcrEngineRef::Local);

        let settings = manager.save(save_request(Some("secret-value"))).unwrap();
        assert!(settings.profiles[0].has_api_key);
        let serialized = serde_json::to_string(&settings).unwrap();
        assert!(!serialized.contains("secret-value"));
        assert!(!serialized.contains("credentialId"));
        let metadata = fs::read_to_string(directory.path().join("ocr-providers.json")).unwrap();
        assert!(!metadata.contains("secret-value"));
    }

    #[test]
    fn startup_rolls_back_an_unpublished_credential_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let old_credential_id = uuid::Uuid::new_v4().to_string();
        let new_credential_id = uuid::Uuid::new_v4().to_string();
        let profile = seed_profile_metadata(directory.path(), &old_credential_id);
        let secrets = Arc::new(MemorySecrets::default());
        insert_memory_secret(&secrets, &profile.id, &old_credential_id, "old-secret");
        insert_memory_secret(&secrets, &profile.id, &new_credential_id, "new-secret");
        let journal = CredentialJournalStore::new(directory.path());
        journal
            .write(CredentialJournalOperation::Replace {
                profile_id: profile.id.clone(),
                old_credential_id: Some(old_credential_id.clone()),
                new_credential_id: new_credential_id.clone(),
            })
            .unwrap();
        let journal_json = fs::read_to_string(&journal.path).unwrap();
        assert!(!journal_json.contains("old-secret"));
        assert!(!journal_json.contains("new-secret"));

        let _manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        assert!(has_memory_secret(&secrets, &profile.id, &old_credential_id));
        assert!(!has_memory_secret(
            &secrets,
            &profile.id,
            &new_credential_id
        ));
        assert!(!journal.path.exists());
    }

    #[test]
    fn startup_finishes_a_published_credential_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let old_credential_id = uuid::Uuid::new_v4().to_string();
        let new_credential_id = uuid::Uuid::new_v4().to_string();
        let profile = seed_profile_metadata(directory.path(), &old_credential_id);
        let secrets = Arc::new(MemorySecrets::default());
        insert_memory_secret(&secrets, &profile.id, &old_credential_id, "old-secret");
        insert_memory_secret(&secrets, &profile.id, &new_credential_id, "new-secret");
        let journal = CredentialJournalStore::new(directory.path());
        journal
            .write(CredentialJournalOperation::Replace {
                profile_id: profile.id.clone(),
                old_credential_id: Some(old_credential_id.clone()),
                new_credential_id: new_credential_id.clone(),
            })
            .unwrap();
        let mut store = OcrProviderStore::open(directory.path()).unwrap();
        let (next, _) = store
            .plan_save(
                SaveProfileMetadata {
                    id: Some(profile.id.clone()),
                    revision: Some(profile.revision),
                    name: profile.name.clone(),
                    provider: profile.provider,
                    protocol: profile.protocol,
                    base_url: profile.base_url.clone(),
                    model: profile.model.clone(),
                },
                CredentialMetadataChange::Replace(new_credential_id.clone()),
            )
            .unwrap();
        store.commit(next).unwrap();
        drop(store);

        let _manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        assert!(!has_memory_secret(
            &secrets,
            &profile.id,
            &old_credential_id
        ));
        assert!(has_memory_secret(&secrets, &profile.id, &new_credential_id));
        assert!(!journal.path.exists());
    }

    #[test]
    fn startup_preserves_a_credential_when_profile_delete_was_not_published() {
        let directory = tempfile::tempdir().unwrap();
        let credential_id = uuid::Uuid::new_v4().to_string();
        let profile = seed_profile_metadata(directory.path(), &credential_id);
        let secrets = Arc::new(MemorySecrets::default());
        insert_memory_secret(&secrets, &profile.id, &credential_id, "secret-value");
        let journal = CredentialJournalStore::new(directory.path());
        journal
            .write(CredentialJournalOperation::Delete {
                profile_id: profile.id.clone(),
                credential_id: credential_id.clone(),
            })
            .unwrap();

        let _manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        assert!(has_memory_secret(&secrets, &profile.id, &credential_id));
        assert!(!journal.path.exists());
    }

    #[test]
    fn startup_finishes_a_published_profile_delete() {
        let directory = tempfile::tempdir().unwrap();
        let credential_id = uuid::Uuid::new_v4().to_string();
        let profile = seed_profile_metadata(directory.path(), &credential_id);
        let secrets = Arc::new(MemorySecrets::default());
        insert_memory_secret(&secrets, &profile.id, &credential_id, "secret-value");
        let journal = CredentialJournalStore::new(directory.path());
        journal
            .write(CredentialJournalOperation::Delete {
                profile_id: profile.id.clone(),
                credential_id: credential_id.clone(),
            })
            .unwrap();
        let mut store = OcrProviderStore::open(directory.path()).unwrap();
        let (next, _) = store.plan_delete(&profile.id, profile.revision).unwrap();
        store.commit(next).unwrap();
        drop(store);

        let _manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        assert!(!has_memory_secret(&secrets, &profile.id, &credential_id));
        assert!(!journal.path.exists());
    }

    #[test]
    fn empty_key_update_preserves_existing_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets);
        let first = manager.save(save_request(Some("secret-value"))).unwrap();
        let profile = &first.profiles[0];
        let mut update = save_request(Some(""));
        update.id = Some(profile.id.clone());
        update.revision = Some(profile.revision);
        update.model = "gpt-5".into();
        let updated = manager.save(update).unwrap();
        assert!(updated.profiles[0].has_api_key);
        assert_eq!(updated.profiles[0].revision, 2);
    }

    #[test]
    fn private_network_http_update_preserves_existing_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets);
        let first = manager.save(save_request(Some("secret-value"))).unwrap();
        let profile = &first.profiles[0];
        let mut update = save_request(None);
        update.id = Some(profile.id.clone());
        update.revision = Some(profile.revision);
        update.name = "Alibaba Cloud".into();
        update.provider = OcrProviderPreset::AliyunBailian;
        update.base_url = "http://192.168.96.241:8002/v1".into();
        update.model = "qwen3.5-ocr".into();

        let updated = manager.save(update).unwrap();
        assert_eq!(
            updated.profiles[0].base_url,
            "http://192.168.96.241:8002/v1"
        );
        assert!(updated.profiles[0].has_api_key);
        assert_eq!(updated.profiles[0].revision, 2);
        let resolved = manager
            .resolve_remote(&updated.profiles[0].id, updated.profiles[0].revision, false)
            .unwrap();
        assert_eq!(resolved.api_key.expose_secret(), "secret-value");
    }

    #[test]
    fn active_remote_profile_requires_a_system_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets);
        let settings = manager.save(save_request(None)).unwrap();
        let profile_id = settings.profiles[0].id.clone();
        assert_eq!(
            manager
                .set_active(OcrEngineRef::Profile { profile_id })
                .err()
                .unwrap(),
            OcrManagerError::CredentialMissing
        );
        assert_eq!(manager.settings().active_engine, OcrEngineRef::Local);
    }

    #[test]
    fn externally_missing_active_credential_fails_closed_and_persists_local() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        let saved = manager.save(save_request(Some("secret-value"))).unwrap();
        manager
            .set_active(OcrEngineRef::Profile {
                profile_id: saved.profiles[0].id.clone(),
            })
            .unwrap();
        secrets.0.lock().unwrap().clear();

        assert!(matches!(
            manager.prepared_engine().unwrap(),
            PreparedEngine::Local
        ));
        assert_eq!(manager.settings().active_engine, OcrEngineRef::Local);
        let metadata: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(directory.path().join("ocr-providers.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(metadata["activeEngine"]["kind"], "local");
    }

    #[test]
    fn failed_metadata_publish_removes_the_new_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        fs::create_dir(directory.path().join("ocr-providers.json")).unwrap();

        assert_eq!(
            manager
                .save(save_request(Some("secret-value")))
                .err()
                .unwrap(),
            OcrManagerError::StorageUnavailable
        );
        assert!(secrets.0.lock().unwrap().is_empty());
        assert!(manager.settings().profiles.is_empty());
    }

    #[test]
    fn failed_key_replacement_keeps_old_revision_and_removes_new_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        let settings = manager.save(save_request(Some("old-secret"))).unwrap();
        let profile = settings.profiles[0].clone();
        let metadata_path = directory.path().join("ocr-providers.json");
        fs::remove_file(&metadata_path).unwrap();
        fs::create_dir(&metadata_path).unwrap();

        let mut update = save_request(Some("new-secret"));
        update.id = Some(profile.id);
        update.revision = Some(profile.revision);
        assert_eq!(
            manager.save(update).err().unwrap(),
            OcrManagerError::StorageUnavailable
        );
        let stored: Vec<String> = secrets.0.lock().unwrap().values().cloned().collect();
        assert_eq!(stored, vec!["old-secret"]);
        assert_eq!(manager.settings().profiles[0].revision, 1);
    }

    #[test]
    fn failed_delete_publish_restores_the_old_credential() {
        let directory = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        let manager = OcrProviderManager::with_secret_store(directory.path(), secrets.clone());
        let settings = manager.save(save_request(Some("secret-value"))).unwrap();
        let profile = settings.profiles[0].clone();
        let metadata_path = directory.path().join("ocr-providers.json");
        fs::remove_file(&metadata_path).unwrap();
        fs::create_dir(&metadata_path).unwrap();

        assert_eq!(
            manager.delete(&profile.id, profile.revision).err().unwrap(),
            OcrManagerError::StorageUnavailable
        );
        assert_eq!(secrets.0.lock().unwrap().len(), 1);
        assert!(manager.settings().profiles[0].has_api_key);
    }

    #[test]
    fn replacing_owner_request_prevents_failed_request_resurrection() {
        let controller = OcrRequestController::with_ttl(Duration::from_secs(30));
        let owner = owner();
        let first = controller
            .prepare(owner.clone(), vec![1], (1, 1), PreparedEngine::Local, None)
            .unwrap();
        let lease = controller.begin(&owner, &first.request_id).unwrap();
        let second = controller
            .prepare(owner.clone(), vec![2], (1, 1), PreparedEngine::Local, None)
            .unwrap();
        assert!(lease.cancellation.is_cancelled());
        controller.restore_after_failure(&lease);
        assert_eq!(
            controller.begin(&owner, &first.request_id).err().unwrap(),
            OcrRequestError::NotFound
        );
        assert_eq!(
            &*controller.begin(&owner, &second.request_id).unwrap().png,
            &[2]
        );
    }

    #[test]
    fn same_label_in_a_new_capture_cannot_access_the_old_request() {
        let controller = OcrRequestController::with_ttl(Duration::from_secs(30));
        let old_owner = owner();
        let new_owner = owner();
        let request = controller
            .prepare(old_owner.clone(), vec![1], (1, 1), PreparedEngine::Local, None)
            .unwrap();
        assert_eq!(
            controller
                .begin(&new_owner, &request.request_id)
                .err()
                .unwrap(),
            OcrRequestError::WrongOwner
        );
        assert!(controller.begin(&old_owner, &request.request_id).is_ok());
    }

    #[test]
    fn cancel_during_in_flight_prevents_restore() {
        let controller = OcrRequestController::with_ttl(Duration::from_secs(30));
        let owner = owner();
        let request = controller
            .prepare(owner.clone(), vec![1], (1, 1), PreparedEngine::Local, None)
            .unwrap();
        let lease = controller.begin(&owner, &request.request_id).unwrap();
        controller.cancel(&owner, &request.request_id).unwrap();
        assert!(lease.cancellation.is_cancelled());
        controller.restore_after_failure(&lease);
        assert_eq!(
            controller.begin(&owner, &request.request_id).err().unwrap(),
            OcrRequestError::NotFound
        );
    }

    #[test]
    fn history_close_rejects_preparation_that_finishes_after_cleanup() {
        let controller = OcrRequestController::with_ttl(Duration::from_secs(30));
        let owner = OcrRequestOwner::history();
        let stale_generation = controller.history_generation();

        // CloseRequested clears registered requests before the resident window hides.
        // A preparation already reading the image must not register after that cleanup.
        controller.clear_owner(&owner);
        assert_eq!(
            controller
                .prepare_history(
                    vec![1],
                    (1, 1),
                    PreparedEngine::Local,
                    None,
                    stale_generation,
                )
                .err()
                .unwrap(),
            OcrRequestError::Canceled
        );
        assert!(controller.pending.lock().unwrap().is_empty());

        // A later preparation after reopening the library uses the new generation.
        let current_request = controller
            .prepare_history(
                vec![2],
                (1, 1),
                PreparedEngine::Local,
                None,
                controller.history_generation(),
            )
            .unwrap();
        assert_eq!(
            &*controller
                .begin(&owner, &current_request.request_id)
                .unwrap()
                .png,
            &[2]
        );
    }

    #[test]
    fn pending_request_expires() {
        let controller = OcrRequestController::with_ttl(Duration::ZERO);
        let owner = owner();
        let request = controller
            .prepare(owner.clone(), vec![1], (1, 1), PreparedEngine::Local, None)
            .unwrap();
        assert_eq!(
            controller.begin(&owner, &request.request_id).err().unwrap(),
            OcrRequestError::NotFound
        );
    }
}
