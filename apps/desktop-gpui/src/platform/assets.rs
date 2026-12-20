//! Models the app downloads once instead of shipping, fetched quietly from first launch so they
//! are usually in place before the first meeting ends.

use std::path::Path;

use serde_json::Value;

const BASE: &str = include_str!("../../packaging/config/desktop.conf.json");
const STAGING: &str = include_str!("../../packaging/config/desktop.conf.staging.json");

/// The channel config's `assets.url`: staging has its own host, every other build the base one.
fn base_url(channel: Option<&str>) -> String {
    let url = |source: &str| {
        serde_json::from_str::<Value>(source)
            .ok()?
            .pointer("/assets/url")?
            .as_str()
            .map(str::to_owned)
    };
    (channel == Some("staging"))
        .then(|| url(STAGING))
        .flatten()
        .or_else(|| url(BASE))
        .expect("desktop.conf.json names assets.url")
}

/// Points the downloader at this profile's cache and starts any download still missing.
pub fn start(root: &Path) {
    takeaway_asset_download::configure(
        root.join("assets"),
        base_url(crate::launch::COMPILED_CHANNEL),
    );
    for asset in launch_assets() {
        takeaway_asset_download::prefetch(asset);
    }
}

/// What every launch fetches. The speaker segmentation model is left out: only a local
/// transcription run asks for it, so a hosted-only install never downloads it.
fn launch_assets() -> [&'static takeaway_asset_download::Asset; 1] {
    [&takeaway_embedding::ASSET]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_hashes_match_the_repository_models() {
        use sha2::Digest;
        let models = [
            &takeaway_embedding::ASSET,
            &takeaway_pyannote_local::segmentation::ASSET,
        ];
        for asset in models.into_iter().chain(&takeaway_export_core::PRETENDARD) {
            let bytes = std::fs::read(asset.bundled.unwrap()).unwrap();
            let sha: String = sha2::Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            // upload-models.sh publishes the repository file under this name.
            assert_eq!(sha, asset.sha256, "{}", asset.file);
            assert_eq!(bytes.len() as u64, asset.size, "{}", asset.file);
            let extension = asset.bundled.unwrap().rsplit('.').next().unwrap();
            assert_eq!(asset.file, format!("{sha}.{extension}"));
        }
    }

    #[test]
    fn a_launch_fetches_no_speaker_segmentation_model() {
        let launch = launch_assets();
        assert!(
            launch
                .iter()
                .all(|asset| asset.file != takeaway_pyannote_local::segmentation::ASSET.file)
        );
    }

    #[test]
    fn each_channel_reads_its_own_host() {
        assert_eq!(
            base_url(Some("staging")),
            "https://takeaway-staging.theconveniencestore.ai/models"
        );
        for channel in [None, Some("stable"), Some("nightly")] {
            assert_eq!(
                base_url(channel),
                "https://takeaway-downloads.theconveniencestore.ai/models"
            );
        }
    }
}
