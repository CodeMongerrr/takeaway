//! Fetches a large file (a model, a font) once, checks it against a known SHA-256 and keeps it.
//! An interrupted download resumes from its `.part` file; only verified bytes reach `dest`.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("couldn't reach {0}; check the connection and try again")]
    Offline(String),
    #[error("download failed with HTTP {0}")]
    Status(u16),
    #[error("the downloaded file doesn't match its checksum")]
    Checksum,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// A file the app can fetch on first use.
#[derive(Clone, Copy, Debug)]
pub struct Asset {
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the whole file.
    pub sha256: &'static str,
}

/// `dest` when it already holds the right bytes. Never touches the network.
pub async fn ready(asset: &Asset, dest: &Path) -> Option<PathBuf> {
    (sha256_file(dest).await.ok()? == asset.sha256).then(|| dest.to_path_buf())
}

/// Returns `dest` holding the verified file, downloading (or resuming) it if needed.
/// `progress` gets (bytes so far, total if known). The caller serialises calls per `dest`.
pub async fn fetch(
    client: &reqwest::Client,
    asset: &Asset,
    dest: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    if let Some(path) = ready(asset, dest).await {
        return Ok(path);
    }
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = dest.with_extension("part");
    let have = tokio::fs::metadata(&partial).await.map_or(0, |m| m.len());

    let mut request = client.get(asset.url);
    if have > 0 {
        request = request.header(header::RANGE, format!("bytes={have}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|_| Error::Offline(asset.url.into()))?;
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
        let chunk = chunk.map_err(|_| Error::Offline(asset.url.into()))?;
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

    fn asset(server: &MockServer, sha256: String) -> Asset {
        Asset {
            url: Box::leak(format!("{}/m.onnx", server.uri()).into_boxed_str()),
            sha256: Box::leak(sha256.into_boxed_str()),
        }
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
        let asset = asset(&server, hex(BODY));
        let client = reqwest::Client::new();

        fetch(&client, &asset, &dest, |_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), BODY);
        // Second call finds the verified file; `expect(1)` fails the test on another request.
        fetch(&client, &asset, &dest, |_, _| {}).await.unwrap();
        assert!(ready(&asset, &dest).await.is_some());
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
            &asset(&server, hex(BODY)),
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
            &asset(&server, hex(BODY)),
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
        let asset = Asset {
            url: "http://127.0.0.1:9/m.onnx",
            sha256: "00",
        };
        let error = fetch(
            &reqwest::Client::new(),
            &asset,
            &dir.path().join("m.onnx"),
            |_, _| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::Offline(_)), "{error}");
    }
}
