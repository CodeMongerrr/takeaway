use std::path::{Path, PathBuf};

use speech_interface::ListenParams;
use speech_interface::batch::Response as BatchResponse;

use super::{STT_PROXY_PROVIDER_NAME, TakeawayAdapter};
use crate::adapter::http::mime_type_from_extension;
use crate::adapter::{BatchFuture, BatchSttAdapter, ClientWithMiddleware, append_path_if_missing};
use crate::error::Error;

impl BatchSttAdapter for TakeawayAdapter {
    const HOSTED: bool = true;

    fn provider_name(&self) -> &'static str {
        STT_PROXY_PROVIDER_NAME
    }

    fn is_supported_languages(
        &self,
        languages: &[takeaway_language::Language],
        model: Option<&str>,
    ) -> bool {
        TakeawayAdapter::is_supported_languages_batch(languages, model)
    }

    fn transcribe_file<'a, P: AsRef<Path> + Send + 'a>(
        &'a self,
        client: &'a ClientWithMiddleware,
        api_base: &'a str,
        api_key: &'a str,
        params: &'a ListenParams,
        file_path: P,
    ) -> BatchFuture<'a> {
        let path = file_path.as_ref().to_path_buf();
        Box::pin(async move { do_transcribe_file(client, api_base, api_key, params, path).await })
    }
}

async fn do_transcribe_file(
    client: &ClientWithMiddleware,
    api_base: &str,
    api_key: &str,
    params: &ListenParams,
    file_path: PathBuf,
) -> Result<BatchResponse, Error> {
    let mut url: url::Url = api_base
        .parse()
        .map_err(|e: url::ParseError| Error::AudioProcessing(e.to_string()))?;
    let mut jobs = url.clone();
    append_path_if_missing(&mut jobs, "jobs");
    append_path_if_missing(&mut url, "listen");
    {
        let mut q = url.query_pairs_mut();
        if let Some(model) = &params.model {
            q.append_pair("model", model);
        }
        q.append_pair("channels", &params.channels.to_string());
        q.append_pair("sample_rate", &params.sample_rate.to_string());
        for lang in &params.languages {
            q.append_pair("language", &lang.to_string());
        }
        for kw in &params.keywords {
            q.append_pair("keyword", kw);
        }
        if let Some(num_speakers) = params.num_speakers {
            q.append_pair("num_speakers", &num_speakers.to_string());
        }
        if let Some(min_speakers) = params.min_speakers {
            q.append_pair("min_speakers", &min_speakers.to_string());
        }
        if let Some(max_speakers) = params.max_speakers {
            q.append_pair("max_speakers", &max_speakers.to_string());
        }
        if let Some(custom) = &params.custom_query {
            for (key, value) in custom {
                q.append_pair(key, value);
            }
        }
    }

    jobs.set_query(url.query());
    // A piece goes as a background job, so a sleep or a dropped connection loses nothing. A
    // server from before jobs (404), or a piece sent without its name (400), goes the old way.
    let submitted = send_file(client, jobs.clone(), api_key, &file_path).await?;
    match submitted.status().as_u16() {
        202 => {
            let id = submitted.json::<Submitted>().await?.id;
            poll_job(client, &jobs, &id, api_key).await
        }
        400 | 404 => answer(send_file(client, url, api_key, &file_path).await?).await,
        _ => answer(submitted).await,
    }
}

#[derive(serde::Deserialize)]
struct Submitted {
    id: String,
}

/// How often a running job is asked after, unless the server says otherwise.
const POLL: std::time::Duration = std::time::Duration::from_secs(2);

async fn send_file(
    client: &ClientWithMiddleware,
    url: url::Url,
    api_key: &str,
    file_path: &Path,
) -> Result<reqwest::Response, Error> {
    let file = tokio::fs::File::open(file_path)
        .await
        .map_err(|e| Error::AudioProcessing(format!("failed to open file: {e}")))?;
    let content_length = file
        .metadata()
        .await
        .map_err(|e| Error::AudioProcessing(format!("failed to inspect file: {e}")))?
        .len();
    Ok(client
        .post(url.to_string())
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", mime_type_from_extension(file_path))
        .header("Content-Length", content_length)
        .body(file)
        .send()
        .await?)
}

/// Asks after a job until it ends. A failed ask is a passing network error, so it asks again;
/// the caller's timeout bounds the whole wait.
async fn poll_job(
    client: &ClientWithMiddleware,
    jobs: &url::Url,
    id: &str,
    api_key: &str,
) -> Result<BatchResponse, Error> {
    let mut url = jobs.clone();
    url.set_query(None);
    append_path_if_missing(&mut url, id);
    loop {
        tokio::time::sleep(POLL).await;
        let Ok(response) = client
            .get(url.as_str())
            .header("Authorization", format!("Bearer {api_key}"))
            .send()
            .await
        else {
            continue;
        };
        if response.status().as_u16() != 202 {
            return answer(response).await;
        }
    }
}

async fn answer(response: reqwest::Response) -> Result<BatchResponse, Error> {
    let status = response.status();
    if status.is_success() {
        Ok(response.json().await?)
    } else {
        Err(Error::UnexpectedStatus {
            status,
            body: crate::adapter::http::error_body(response).await,
        })
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::http_client::create_client;

    #[tokio::test]
    async fn submits_a_job_and_polls_until_it_ends() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(202))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "metadata": { "duration": 1 },
                "results": { "channels": [] }
            })))
            .mount(&server)
            .await;
        Mock::given(path("/listen"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let response = do_transcribe_file(
            &create_client(),
            &server.uri(),
            "test-key",
            &ListenParams::default(),
            takeaway_data::english_1::AUDIO_PATH.into(),
        )
        .await
        .unwrap();
        assert_eq!(response.metadata["duration"], 1);
    }

    #[tokio::test]
    async fn sends_the_old_way_to_a_server_without_jobs() {
        let server = MockServer::start().await;
        Mock::given(path("/jobs"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/listen"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "metadata": {},
                "results": { "channels": [] }
            })))
            .expect(1)
            .mount(&server)
            .await;
        do_transcribe_file(
            &create_client(),
            &server.uri(),
            "test-key",
            &ListenParams::default(),
            takeaway_data::english_1::AUDIO_PATH.into(),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn forwards_audio_format_to_proxy() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/listen"))
            .and(query_param("channels", "2"))
            .and(query_param("sample_rate", "48000"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "metadata": {},
                "results": { "channels": [] }
            })))
            .mount(&server)
            .await;
        let params = ListenParams {
            channels: 2,
            sample_rate: 48_000,
            ..Default::default()
        };

        do_transcribe_file(
            &create_client(),
            &server.uri(),
            "test-key",
            &params,
            takeaway_data::english_1::AUDIO_PATH.into(),
        )
        .await
        .unwrap();
    }
}
