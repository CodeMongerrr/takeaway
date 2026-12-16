//! Large files (models, fonts) the app fetches once instead of shipping inside the binary.
//!
//! An asset is found, in order: in `TAKEAWAY_ASSETS_DIR` (a local folder for source builds),
//! at its path in the repository (so clones and tests need no network), or in the cache the app
//! configured. Otherwise a background thread downloads it from the configured base URL, checks
//! its SHA-256, resumes after interruptions and retries with backoff until it lands.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A folder holding assets by their file names; skips both the cache and the network.
pub const OVERRIDE_ENV: &str = "TAKEAWAY_ASSETS_DIR";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("couldn't reach {0}; check the connection and try again")]
    Offline(String),
    #[error("download failed with HTTP {0}")]
    Status(u16),
    #[error("the downloaded file doesn't match its checksum")]
    Checksum,
    #[error("{0} isn't downloaded yet")]
    NotReady(&'static str),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug)]
pub struct Asset {
    /// Name in the cache and under the base URL: `<sha256>.<ext>`, so a new file never
    /// overwrites an old one any release still asks for.
    pub file: &'static str,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: &'static str,
    /// Where the file sits in the repository this binary was built from, if anywhere.
    pub bundled: Option<&'static str>,
}

struct Config {
    cache: PathBuf,
    base_url: String,
}

static CONFIG: OnceLock<Config> = OnceLock::new();
static RUNNING: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

/// Called once at startup by the app; without it only the override and repository copies count.
pub fn configure(cache: PathBuf, base_url: String) {
    let _ = CONFIG.set(Config {
        cache,
        base_url: base_url.trim_end_matches('/').to_string(),
    });
}

/// The asset's path if it is already here. Never touches the network.
pub fn locate(asset: &Asset) -> Option<PathBuf> {
    let overridden = std::env::var_os(OVERRIDE_ENV).map(|dir| PathBuf::from(dir).join(asset.file));
    let cached = CONFIG.get().map(|config| config.cache.join(asset.file));
    // The cache only ever receives verified bytes, by rename, so presence is enough there.
    overridden
        .into_iter()
        .chain(asset.bundled.map(PathBuf::from))
        .chain(cached)
        .find(|path| path.is_file())
}

/// Starts downloading in the background unless the asset is here or already on its way.
pub fn prefetch(asset: &'static Asset) {
    let Some(config) = CONFIG.get() else {
        return;
    };
    if locate(asset).is_some() {
        return;
    }
    {
        let mut running = RUNNING.lock().unwrap_or_else(|poison| poison.into_inner());
        if !running.get_or_insert_with(HashSet::new).insert(asset.file) {
            return;
        }
    }
    let url = format!("{}/{}", config.base_url, asset.file);
    let dest = config.cache.join(asset.file);
    let spawned = std::thread::Builder::new()
        .name("asset-download".into())
        .spawn(move || {
            download_with_retry(asset, &url, &dest);
            let mut running = RUNNING.lock().unwrap_or_else(|poison| poison.into_inner());
            running.get_or_insert_with(HashSet::new).remove(asset.file);
        });
    if spawned.is_err() {
        let mut running = RUNNING.lock().unwrap_or_else(|poison| poison.into_inner());
        running.get_or_insert_with(HashSet::new).remove(asset.file);
    }
}

/// The asset's path, starting its download if needed and waiting up to `timeout` for it.
/// Blocks, so call it off async executors.
pub fn wait(asset: &'static Asset, timeout: Duration) -> Result<PathBuf> {
    prefetch(asset);
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(path) = locate(asset) {
            return Ok(path);
        }
        if Instant::now() >= deadline || CONFIG.get().is_none() {
            tracing::warn!(asset = asset.file, "asset_not_ready");
            return Err(Error::NotReady(asset.file));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn download_with_retry(asset: &Asset, url: &str, dest: &Path) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let client = reqwest::Client::new();
    let mut backoff = Duration::from_secs(5);
    loop {
        match runtime.block_on(fetch(&client, url, asset, dest, |_, _| {})) {
            Ok(_) => {
                tracing::info!(asset = asset.file, "asset_downloaded");
                return;
            }
            Err(error) => {
                tracing::warn!(asset = asset.file, %error, "asset_download_failed");
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(600));
            }
        }
    }
}

/// Returns `dest` holding the verified file, downloading (or resuming) it from `url` if needed.
/// `progress` gets (bytes so far, total if known). The caller serialises calls per `dest`.
pub async fn fetch(
    client: &reqwest::Client,
    url: &str,
    asset: &Asset,
    dest: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    if sha256_file(dest).await.ok().as_deref() == Some(asset.sha256) {
        return Ok(dest.to_path_buf());
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = dest.with_extension("part");
    let have = tokio::fs::metadata(&partial).await.map_or(0, |m| m.len());

    let mut request = client.get(url);
    if have > 0 {
        request = request.header(header::RANGE, format!("bytes={have}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|_| Error::Offline(url.into()))?;
    let resumed = response.status() == StatusCode::PARTIAL_CONTENT;
    if !resumed && !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    // A server that ignores Range sends the whole file again: start over.
    let start = if resumed { have } else { 0 };
    let total = response.content_length().map(|len| len + start);
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(resumed)
        .truncate(!resumed)
        .open(&partial)
        .await?;
    let mut done = start;
    progress(done, total);
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|_| Error::Offline(url.into()))?;
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        progress(done, total);
    }
    file.flush().await?;
    drop(file);

    if sha256_file(&partial).await? != asset.sha256 {
        // Bad bytes can't be resumed into good ones.
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(Error::Checksum);
    }
    tokio::fs::rename(&partial, dest).await?;
    Ok(dest.to_path_buf())
}

async fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const BODY: &[u8] = b"model bytes that matter";

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn asset(sha256: String) -> Asset {
        Asset {
            file: "m.onnx",
            sha256: Box::leak(sha256.into_boxed_str()),
            bundled: None,
        }
    }

    fn url(server: &MockServer) -> String {
        format!("{}/m.onnx", server.uri())
    }

    #[tokio::test]
    async fn downloads_verifies_and_then_stays_offline() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.onnx");
        let asset = asset(hex(BODY));
        let client = reqwest::Client::new();

        fetch(&client, &url(&server), &asset, &dest, |_, _| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), BODY);
        // Once verified it is used as is; `expect(1)` fails the test on a second request.
        drop(server);
        fetch(
            &client,
            "http://127.0.0.1:9/m.onnx",
            &asset,
            &dest,
            |_, _| {},
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn resumes_from_the_partial_file() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header("range", "bytes=6-"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(&BODY[6..]))
            .expect(1)
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.onnx");
        std::fs::write(dest.with_extension("part"), &BODY[..6]).unwrap();

        let mut last = (0, None);
        fetch(
            &reqwest::Client::new(),
            &url(&server),
            &asset(hex(BODY)),
            &dest,
            |done, total| last = (done, total),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), BODY);
        assert_eq!(last, (BODY.len() as u64, Some(BODY.len() as u64)));
    }

    #[tokio::test]
    async fn rejects_wrong_bytes_and_keeps_nothing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"tampered".as_slice()))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.onnx");
        let error = fetch(
            &reqwest::Client::new(),
            &url(&server),
            &asset(hex(BODY)),
            &dest,
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Checksum));
        assert!(!dest.exists() && !dest.with_extension("part").exists());
    }

    #[tokio::test]
    async fn offline_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let error = fetch(
            &reqwest::Client::new(),
            "http://127.0.0.1:9/m.onnx",
            &asset("00".into()),
            &dir.path().join("m.onnx"),
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Offline(_)), "{error}");
    }

    #[test]
    fn a_repository_copy_is_found_without_any_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo.onnx");
        std::fs::write(&path, BODY).unwrap();
        let bundled: &'static str = Box::leak(path.to_string_lossy().into_owned().into_boxed_str());
        let asset: &'static Asset = Box::leak(Box::new(Asset {
            file: "absent.onnx",
            sha256: "00",
            bundled: Some(bundled),
        }));
        assert_eq!(wait(asset, Duration::ZERO).unwrap(), path);
        let missing: &'static Asset = Box::leak(Box::new(Asset {
            file: "absent.onnx",
            sha256: "00",
            bundled: Some("/nonexistent/repo.onnx"),
        }));
        assert!(matches!(
            wait(missing, Duration::ZERO),
            Err(Error::NotReady("absent.onnx"))
        ));
    }
}

#[cfg(test)]
mod background {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    // The only test that calls configure(): CONFIG is process-wide.
    #[tokio::test(flavor = "multi_thread")]
    async fn prefetch_downloads_in_the_background_and_wait_returns_it() {
        let body = b"speaker model".as_slice();
        let sha: String = Sha256::digest(body)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
        let cache = tempfile::tempdir().unwrap();
        configure(cache.path().to_path_buf(), format!("{}/", server.uri()));
        let asset: &'static Asset = Box::leak(Box::new(Asset {
            file: "bg.onnx",
            sha256: Box::leak(sha.into_boxed_str()),
            bundled: None,
        }));

        let path = tokio::task::spawn_blocking(move || wait(asset, Duration::from_secs(10)))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(path, cache.path().join("bg.onnx"));
        assert_eq!(std::fs::read(path).unwrap(), body);
    }
}
