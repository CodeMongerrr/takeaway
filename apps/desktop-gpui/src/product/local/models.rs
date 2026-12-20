use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicU64},
};

use desktop_runtime::{Result, RuntimeHandle};
use futures::future::BoxFuture;
use gpui::{App, Global};
use takeaway_local_model::{AppleSpeechModel, LocalModel, SoniqoModel};

use super::failure;

pub const UNAVAILABLE_ON_PLATFORM: &str = "Unavailable on this platform";

#[derive(Clone, Debug, PartialEq)]
pub enum DownloadStatus {
    Downloading(u8),
    Completed,
    Failed(String),
}

/// What the note's speech-model line shows while a local speech model is getting ready.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SpeechModelStage {
    #[default]
    Ready,
    Downloading {
        done_mb: u64,
        total_mb: u64,
        percent: u8,
    },
    Failed,
}

/// The localized copy for a [`SpeechModelStage`], ready to render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechModelLine {
    Downloading {
        label: String,
        size: String,
        percent: u8,
        locale: &'static str,
    },
    Failed {
        message: String,
        retry: String,
        locale: &'static str,
    },
}

fn model_size_mb(model: &LocalModel) -> u64 {
    let bytes = match model {
        LocalModel::Soniqo(native) => native.size_bytes(),
        LocalModel::AppleSpeech(native) => native.size_bytes(),
    };
    bytes / (1024 * 1024)
}

impl SpeechModelStage {
    /// Maps a model's download status to the note's line. An installed model hides the line.
    pub fn from_status(
        model: &LocalModel,
        installed: bool,
        progress: Option<&DownloadStatus>,
    ) -> Self {
        if installed {
            return Self::Ready;
        }
        match progress {
            Some(DownloadStatus::Downloading(percent)) => {
                let total_mb = model_size_mb(model);
                let percent = (*percent).min(100);
                let done_mb = (total_mb * u64::from(percent) + 50) / 100;
                Self::Downloading {
                    done_mb,
                    total_mb,
                    percent,
                }
            }
            Some(DownloadStatus::Failed(_)) => Self::Failed,
            _ => Self::Ready,
        }
    }

    pub fn from_state(model: &LocalModel, state: &ModelState) -> Self {
        if state.installed || state.unavailable.is_some() {
            return Self::Ready;
        }
        Self::from_status(model, false, state.progress.as_ref())
    }

    pub fn line(&self, locale: &str) -> Option<SpeechModelLine> {
        match self {
            Self::Ready => None,
            Self::Downloading {
                done_mb,
                total_mb,
                percent,
            } => {
                let label = crate::i18n::t_resolved_for(locale, "Getting the speech model");
                let done = done_mb.to_string();
                let total = total_mb.to_string();
                let (size, _) = crate::i18n::tf_resolved_for(
                    locale,
                    "{done} of {total} MB",
                    &[("done", done.as_str()), ("total", total.as_str())],
                );
                Some(SpeechModelLine::Downloading {
                    label: label.text.to_owned(),
                    size,
                    percent: *percent,
                    locale: label.locale,
                })
            }
            Self::Failed => {
                let message = crate::i18n::t_resolved_for(
                    locale,
                    "Couldn't get the speech model. Check your connection.",
                );
                let retry = crate::i18n::t_resolved_for(locale, "Retry");
                Some(SpeechModelLine::Failed {
                    message: message.text.to_owned(),
                    retry: retry.text.to_owned(),
                    locale: message.locale,
                })
            }
        }
    }
}

/// The app-wide speech-model line shown in the note; absent when the model is ready.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechModelNoticeState {
    pub model: Option<LocalModel>,
    pub stage: SpeechModelStage,
}

impl Global for SpeechModelNoticeState {}

/// The model and stage the note should show now, if any.
pub fn current_speech_model_notice(cx: &App) -> Option<(LocalModel, SpeechModelStage)> {
    let state = cx.try_global::<SpeechModelNoticeState>()?;
    if state.stage == SpeechModelStage::Ready {
        return None;
    }
    Some((state.model.clone()?, state.stage.clone()))
}

pub fn set_speech_model_notice(model: LocalModel, stage: SpeechModelStage, cx: &mut App) {
    let next = SpeechModelNoticeState {
        model: Some(model),
        stage,
    };
    if cx.try_global::<SpeechModelNoticeState>() == Some(&next) {
        return;
    }
    cx.set_global(next);
    cx.refresh_windows();
}

pub fn clear_speech_model_notice(cx: &mut App) {
    if cx
        .try_global::<SpeechModelNoticeState>()
        .is_some_and(|state| state.stage != SpeechModelStage::Ready)
    {
        cx.set_global(SpeechModelNoticeState::default());
        cx.refresh_windows();
    }
}

/// What Retry starts: only a failed download retries, and a successful start returns to the
/// downloading line while the partial files are resumed.
pub async fn retry_download<F>(
    stage: SpeechModelStage,
    model: &LocalModel,
    start: F,
) -> SpeechModelStage
where
    F: std::future::Future<Output = Result<()>>,
{
    if !matches!(stage, SpeechModelStage::Failed) {
        return stage;
    }
    match start.await {
        Ok(()) => SpeechModelStage::Downloading {
            done_mb: 0,
            total_mb: model_size_mb(model),
            percent: 0,
        },
        Err(_) => SpeechModelStage::Failed,
    }
}

/// The model service and runtime used by the note's Retry button.
#[derive(Clone)]
pub struct SpeechModelControls {
    pub models: Arc<ModelService>,
    pub runtime: RuntimeHandle,
}

impl Global for SpeechModelControls {}

/// Retries the speech-model download from the note, resuming the files already fetched.
pub fn retry_speech_model_download(cx: &mut App) {
    let Some((model, stage)) = current_speech_model_notice(cx) else {
        return;
    };
    if !matches!(stage, SpeechModelStage::Failed) {
        return;
    }
    let Some(controls) = cx.try_global::<SpeechModelControls>().cloned() else {
        return;
    };
    set_speech_model_notice(
        model.clone(),
        SpeechModelStage::Downloading {
            done_mb: 0,
            total_mb: model_size_mb(&model),
            percent: 0,
        },
        cx,
    );
    let task_model = model.clone();
    let models = controls.models;
    let runtime = controls.runtime;
    cx.spawn(async move |cx| {
        let start_model = task_model.clone();
        let start = async move {
            match runtime.service(move |_| async move { models.download(start_model).await }) {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            }
        };
        let next = retry_download(SpeechModelStage::Failed, &task_model, start).await;
        let _ = cx.update(move |cx| set_speech_model_notice(task_model, next, cx));
    })
    .detach();
}

pub type SpeechModelDownloader =
    Arc<dyn Fn(LocalModel) -> BoxFuture<'static, Result<()>> + Send + Sync>;

pub struct ModelService {
    /// Download progress seen by the last `state` read, for the app toast.
    progress: Mutex<HashMap<LocalModel, DownloadStatus>>,
    capture_active: Arc<dyn Fn() -> bool + Send + Sync>,
    downloader: Option<SpeechModelDownloader>,
    /// Bumped when a model is downloaded, cancelled or deleted, so cached installed state is
    /// dropped instead of hiding the model's new progress or failure.
    revision: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct ModelState {
    pub model: LocalModel,
    pub installed: bool,
    pub in_use: bool,
    pub progress: Option<DownloadStatus>,
    /// Why this model can't be downloaded or started here, if it can't.
    pub unavailable: Option<&'static str>,
}

impl Default for ModelService {
    fn default() -> Self {
        Self {
            progress: Mutex::new(HashMap::new()),
            capture_active: Arc::new(|| false),
            downloader: None,
            revision: AtomicU64::new(0),
        }
    }
}

impl ModelService {
    pub fn with_capture_active(
        mut self,
        capture_active: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        self.capture_active = capture_active;
        self
    }

    pub fn with_downloader(mut self, downloader: SpeechModelDownloader) -> Self {
        self.downloader = Some(downloader);
        self
    }

    pub fn is_in_process_busy(&self, _model: &LocalModel) -> bool {
        (self.capture_active)()
    }

    pub fn registry() -> Vec<LocalModel> {
        vec![
            LocalModel::Soniqo(SoniqoModel::ParakeetBatch),
            LocalModel::AppleSpeech(AppleSpeechModel::Default),
        ]
    }

    /// A local model with a download in progress, if any. A remembered failure belongs to the
    /// model that was selected when it failed, so choosing cloud or another model abandons it.
    pub fn unfinished_download(&self) -> Option<LocalModel> {
        let progress = self.progress.lock().ok()?;
        let mut models = progress
            .iter()
            .filter_map(|(model, status)| {
                matches!(status, DownloadStatus::Downloading(_)).then(|| model.clone())
            })
            .collect::<Vec<_>>();
        models.sort_by_key(LocalModel::cli_name);
        models.into_iter().next()
    }

    /// Changes whenever an explicit model action starts, so the app stops trusting a cached
    /// installed state and polls the model's new state.
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn changed(&self) {
        self.revision
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn record_progress_for_test(&self, model: LocalModel, status: DownloadStatus) {
        self.progress
            .lock()
            .expect("model progress lock")
            .insert(model, status);
    }

    /// Models downloading, with their percentage, for the app toast.
    pub fn active_downloads(&self) -> Vec<(String, u8)> {
        let mut downloads = self
            .progress
            .lock()
            .map(|progress| {
                progress
                    .iter()
                    .filter_map(|(model, status)| match status {
                        DownloadStatus::Downloading(percent) => {
                            Some((model.display_name(), *percent))
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        downloads.sort();
        downloads
    }

    pub fn resolve(key: &str) -> Result<LocalModel> {
        // Older builds offered the streaming model; batch runs always used the batch one.
        let key = if key == SoniqoModel::ParakeetStreaming.as_str() {
            SoniqoModel::ParakeetBatch.as_str()
        } else {
            key
        };
        Self::registry()
            .into_iter()
            .find(|m| m.cli_name() == key)
            .ok_or_else(|| failure("Unknown or unsupported model"))
    }

    pub fn unavailable(&self, model: &LocalModel) -> Option<&'static str> {
        (!model.is_available_on_current_platform()).then_some(UNAVAILABLE_ON_PLATFORM)
    }

    fn ensure_available(&self, model: &LocalModel) -> Result<()> {
        match self.unavailable(model) {
            Some(_) => Err(failure(
                "This model requires Apple Silicon; choose a cloud transcription provider on this platform",
            )),
            None => Ok(()),
        }
    }

    pub async fn state(&self, model: LocalModel) -> Result<ModelState> {
        let unavailable = self.unavailable(&model);
        if unavailable.is_some() {
            return Ok(ModelState {
                model,
                installed: false,
                in_use: false,
                progress: None,
                unavailable,
            });
        }
        let (installed, progress) = match model.clone() {
            LocalModel::Soniqo(native) => {
                let state = tokio::task::spawn_blocking(move || {
                    takeaway_transcribe_soniqo::model_download_state(native)
                })
                .await
                .map_err(failure)?
                .map_err(failure)?;
                (
                    state.status == "ready",
                    download_status(&state.status, state.progress_percent, state.error),
                )
            }
            LocalModel::AppleSpeech(_) => {
                match tokio::task::spawn_blocking(|| {
                    takeaway_transcribe_speechanalyzer::settings_locale().and_then(|locale| {
                        takeaway_transcribe_speechanalyzer::model_download_state(&locale)
                    })
                })
                .await
                .map_err(failure)?
                {
                    Ok(state) => (
                        state.status == "ready",
                        download_status(&state.status, state.progress_percent, state.error),
                    ),
                    Err(
                        error
                        @ takeaway_transcribe_speechanalyzer::Error::NoSupportedSystemLanguage,
                    ) => (false, Some(DownloadStatus::Failed(error.to_string()))),
                    Err(error) => return Err(failure(error)),
                }
            }
        };
        if let Ok(mut seen) = self.progress.lock() {
            match &progress {
                Some(status) => seen.insert(model.clone(), status.clone()),
                None => seen.remove(&model),
            };
        }
        Ok(ModelState {
            in_use: self.is_in_process_busy(&model),
            progress,
            model,
            installed,
            unavailable,
        })
    }

    pub async fn download(&self, model: LocalModel) -> Result<()> {
        self.changed();
        self.ensure_available(&model)?;
        if let Some(downloader) = &self.downloader {
            return downloader(model).await;
        }
        match model {
            LocalModel::Soniqo(native) => tokio::task::spawn_blocking(move || {
                takeaway_transcribe_soniqo::start_model_download(native)
            })
            .await
            .map_err(failure)?
            .map_err(failure),
            LocalModel::AppleSpeech(_) => tokio::task::spawn_blocking(|| {
                takeaway_transcribe_speechanalyzer::settings_locale().and_then(|locale| {
                    takeaway_transcribe_speechanalyzer::start_model_download(&locale)
                })
            })
            .await
            .map_err(failure)?
            .map_err(failure),
        }
    }

    pub async fn cancel(&self, model: LocalModel) -> Result<()> {
        self.changed();
        if self.is_in_process_busy(&model) {
            return Err(failure(
                "Finish the active recording before changing or resetting this model",
            ));
        }
        match model {
            LocalModel::Soniqo(native) => {
                tokio::task::spawn_blocking(move || takeaway_transcribe_soniqo::reset_model(native))
                    .await
                    .map_err(failure)?
                    .map_err(failure)
            }
            LocalModel::AppleSpeech(_) => tokio::task::spawn_blocking(|| {
                takeaway_transcribe_speechanalyzer::settings_locale()
                    .and_then(|locale| takeaway_transcribe_speechanalyzer::release_locale(&locale))
            })
            .await
            .map_err(failure)?
            .map_err(failure),
        }
    }

    pub async fn delete(&self, model: LocalModel) -> Result<()> {
        self.changed();
        if self.is_in_process_busy(&model) {
            return Err(failure(
                "Finish the active recording before deleting this model",
            ));
        }
        self.cancel(model.clone()).await?;
        match model {
            LocalModel::Soniqo(native) => tokio::task::spawn_blocking(move || {
                takeaway_transcribe_soniqo::delete_model(native)
            })
            .await
            .map_err(failure)?
            .map_err(failure),
            LocalModel::AppleSpeech(_) => Ok(()),
        }
    }

    /// Soniqo and Apple Speech transcribe in process, so starting one only checks
    /// availability and download state and returns the local pseudo-URL.
    pub async fn start(&self, model: LocalModel) -> Result<String> {
        self.ensure_available(&model)?;
        if !self.state(model.clone()).await?.installed {
            return Err(failure(
                "Download the model in Manage local models before starting it",
            ));
        }
        Ok(match model {
            LocalModel::Soniqo(_) => takeaway_transcribe_soniqo::LOCAL_BASE_URL,
            LocalModel::AppleSpeech(_) => takeaway_transcribe_speechanalyzer::LOCAL_BASE_URL,
        }
        .into())
    }
}

fn download_status(
    status: &str,
    percent: Option<u8>,
    error: Option<String>,
) -> Option<DownloadStatus> {
    match status {
        "ready" => Some(DownloadStatus::Completed),
        "downloading" => Some(DownloadStatus::Downloading(percent.unwrap_or(0))),
        _ => error.map(DownloadStatus::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn soniqo_batch_start_checks_availability_without_opening_live_session() {
        let service = ModelService::default();
        let batch = LocalModel::Soniqo(takeaway_local_model::SoniqoModel::ParakeetBatch);
        match service.start(batch.clone()).await {
            Ok(url) => assert_eq!(url, takeaway_transcribe_soniqo::LOCAL_BASE_URL),
            Err(error) => {
                let message = error.to_string();
                assert!(
                    !message.contains("realtime transcription"),
                    "batch start should not require realtime capability: {message}"
                );
                if batch.is_available_on_current_platform() {
                    assert!(
                        message.contains("Download"),
                        "unexpected error on supported platform: {message}"
                    );
                } else {
                    assert!(
                        message.contains("Apple Silicon"),
                        "unexpected error on unsupported platform: {message}"
                    );
                }
            }
        }
    }

    #[test]
    fn speech_model_stage_maps_to_progress_and_failure_text() {
        let model = LocalModel::Soniqo(takeaway_local_model::SoniqoModel::ParakeetBatch);
        assert_eq!(model_size_mb(&model), 632);

        let ready =
            SpeechModelStage::from_status(&model, true, Some(&DownloadStatus::Downloading(42)));
        assert_eq!(ready, SpeechModelStage::Ready);
        assert_eq!(ready.line("en"), None);

        let downloading =
            SpeechModelStage::from_status(&model, false, Some(&DownloadStatus::Downloading(42)));
        assert_eq!(
            downloading,
            SpeechModelStage::Downloading {
                done_mb: 265,
                total_mb: 632,
                percent: 42,
            }
        );
        assert_eq!(
            downloading.line("en"),
            Some(SpeechModelLine::Downloading {
                label: "Getting the speech model".to_owned(),
                size: "265 of 632 MB".to_owned(),
                percent: 42,
                locale: "en",
            })
        );

        let failed = SpeechModelStage::from_status(
            &model,
            false,
            Some(&DownloadStatus::Failed("offline".to_owned())),
        );
        assert_eq!(failed, SpeechModelStage::Failed);
        assert_eq!(
            failed.line("en"),
            Some(SpeechModelLine::Failed {
                message: "Couldn't get the speech model. Check your connection.".to_owned(),
                retry: "Retry".to_owned(),
                locale: "en",
            })
        );
    }

    #[tokio::test]
    async fn retry_resumes_a_failed_speech_model_download() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let service = ModelService::default().with_downloader(Arc::new(move |_model| {
            let counter = counter.clone();
            Box::pin(async move {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
        }));
        let model = LocalModel::Soniqo(takeaway_local_model::SoniqoModel::ParakeetBatch);
        let next = retry_download(
            SpeechModelStage::Failed,
            &model,
            service.download(model.clone()),
        )
        .await;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            next,
            SpeechModelStage::Downloading {
                done_mb: 0,
                total_mb: 632,
                percent: 0,
            }
        );

        let failing = ModelService::default().with_downloader(Arc::new(move |_model| {
            Box::pin(async { Err::<(), _>(failure("offline")) })
        }));
        let still_failed = retry_download(
            SpeechModelStage::Failed,
            &model,
            failing.download(model.clone()),
        )
        .await;
        assert_eq!(still_failed, SpeechModelStage::Failed);
    }

    #[tokio::test]
    async fn in_process_model_delete_and_cancel_reject_while_capture_is_active() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let capturing = Arc::new(AtomicBool::new(true));
        let capture_flag = capturing.clone();
        let service = ModelService::default()
            .with_capture_active(Arc::new(move || capture_flag.load(Ordering::SeqCst)));

        let soniqo = LocalModel::Soniqo(takeaway_local_model::SoniqoModel::ParakeetBatch);
        let apple_speech = LocalModel::AppleSpeech(takeaway_local_model::AppleSpeechModel::Default);
        for model in [soniqo.clone(), apple_speech.clone()] {
            let delete_err = service.delete(model.clone()).await.unwrap_err().to_string();
            assert!(delete_err.contains("recording"), "{delete_err}");
            let cancel_err = service.cancel(model.clone()).await.unwrap_err().to_string();
            assert!(cancel_err.contains("recording"), "{cancel_err}");
            if model.is_available_on_current_platform() {
                assert!(service.state(model.clone()).await.unwrap().in_use);
            }
        }

        capturing.store(false, Ordering::SeqCst);
        for model in [soniqo, apple_speech] {
            if model.is_available_on_current_platform() {
                assert!(!service.state(model).await.unwrap().in_use);
            }
        }
    }

    #[tokio::test]
    async fn model_changes_invalidate_the_cached_installed_state() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let capturing = Arc::new(AtomicBool::new(true));
        let capture_flag = capturing.clone();
        let service = ModelService::default()
            .with_capture_active(Arc::new(move || capture_flag.load(Ordering::SeqCst)));
        let model = LocalModel::Soniqo(takeaway_local_model::SoniqoModel::ParakeetBatch);
        let before = service.revision();
        assert!(service.delete(model.clone()).await.is_err());
        assert_ne!(
            service.revision(),
            before,
            "attempting to delete a model drops the cached installed state so a re-download polls"
        );

        let downloader =
            ModelService::default().with_downloader(Arc::new(|_| Box::pin(async { Ok(()) })));
        let before = downloader.revision();
        let _ = downloader.download(model).await;
        assert_ne!(
            downloader.revision(),
            before,
            "starting a download polls the model again"
        );
    }
}
