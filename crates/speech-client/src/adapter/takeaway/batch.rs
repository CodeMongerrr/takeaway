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
    // A piece goes as a background job, so a sleep or a dropped connection loses nothing. Only a
    // server from before jobs (404) goes the old way; a 400 is the server's answer, and sending the
    // piece again elsewhere would only upload it twice.
    let mut api_key = api_key.to_owned();
    let mut submitted = send_file(client, jobs.clone(), &api_key, &file_path).await?;
    // The token ran out before the piece went in (a retry after busy, a long wait): once more
    // with a renewed one. Signed out only when the account says so; a renewed token refused too
    // (the server's key list not caught up yet) is busy, waited out and tried later.
    if submitted.status().as_u16() == 401 {
        match renewed(&api_key).await {
            Next::Retry(fresh) => {
                api_key = fresh;
                submitted = send_file(client, jobs.clone(), &api_key, &file_path).await?;
                if submitted.status().as_u16() == 401 {
                    return Err(busy());
                }
            }
            Next::Busy => return Err(busy()),
            Next::SignedOut => {}
        }
    }
    let api_key = api_key.as_str();
    match submitted.status().as_u16() {
        202 => {
            let id = submitted.json::<Submitted>().await?.id;
            poll_job(client, &jobs, &id, api_key).await
        }
        404 => answer(send_file(client, url, api_key, &file_path).await?).await,
        _ => answer(submitted).await,
    }
}

/// Tells the hosted API this piece's transcript is on disk, so it keeps it no longer. Best
/// effort: unheard, the server drops it on its own a few minutes later.
pub async fn saved(api_base: &str, api_key: &str, name: &str) {
    let Ok(mut url) = api_base.parse::<url::Url>() else {
        return;
    };
    append_path_if_missing(&mut url, "jobs");
    url.set_query(None);
    append_path_if_missing(&mut url, name);
    let _ = crate::http_client::create_client()
        .delete(url.as_str())
        .header("Authorization", format!("Bearer {api_key}"))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await;
}

/// What to do after a 401.
enum Next {
    Retry(String),
    /// The account refused the session, or no app gave a way to renew: the 401 stands.
    SignedOut,
    /// No usable token for now: busy, tried again later.
    Busy,
}

/// The app renews its session for the refused token.
async fn renewed(refused: &str) -> Next {
    use crate::fresh_token::Renewal;
    match crate::fresh_token::fresh_token(Some(refused)).await {
        None | Some(Renewal::SignedOut) => Next::SignedOut,
        Some(Renewal::Token(fresh)) if fresh != refused => Next::Retry(fresh),
        // The same token back, or none for now: the session isn't refused, only not renewable yet.
        Some(Renewal::Token(_) | Renewal::Unavailable) => Next::Busy,
    }
}

/// Busy, as the hosted contract says it: the app waits it out by time, never counting a try, and
/// a person isn't told to sign in while their session may still be good.
fn busy() -> Error {
    Error::UnexpectedStatus {
        status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
        // The Worker's own words for the same answer.
        body: r#"{"kind":"provider_down","message":"transcription is unavailable, try again"}"#
            .into(),
    }
}

#[derive(serde::Deserialize)]
struct Submitted {
    id: String,
}

/// The first wait between asks after a running job, doubled each time up to `POLL_MOST`: a short
/// piece is often done within a second, and a long one isn't asked after more than every 3 s.
const POLL_FIRST: std::time::Duration = std::time::Duration::from_millis(250);
const POLL_MOST: std::time::Duration = std::time::Duration::from_secs(3);
/// One status check's limit: a socket left half-open by a sleep or a network change fails here
/// rather than hanging the run. Checks are small, so 30 s is far past a slow one.
const POLL_ASK: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(300)
} else {
    std::time::Duration::from_secs(30)
};
/// Checks failing in a row before the run gives up and the retry loop takes over.
const POLL_FAILURES: u32 = 5;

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

/// Asks after a job until it ends: at once, then backing off. A failed ask is a passing network
/// error, so it asks again, up to `POLL_FAILURES` in a row.
async fn poll_job(
    client: &ClientWithMiddleware,
    jobs: &url::Url,
    id: &str,
    api_key: &str,
) -> Result<BatchResponse, Error> {
    let mut url = jobs.clone();
    url.set_query(None);
    append_path_if_missing(&mut url, id);
    let mut wait = POLL_FIRST;
    let mut failures = 0;
    let mut api_key = api_key.to_owned();
    let mut renewed = false;
    loop {
        let asked = client
            .get(url.as_str())
            .header("Authorization", format!("Bearer {api_key}"))
            .timeout(POLL_ASK)
            .send()
            .await;
        match asked {
            // 202: still running. 429: asked too often, so wait longer and ask again.
            Ok(response) if matches!(response.status().as_u16(), 202 | 429) => {
                failures = 0;
                renewed = false;
            }
            // The token a long job started with ran out: ask again with a fresh one, once.
            Ok(response) if response.status().as_u16() == 401 && !renewed => {
                match self::renewed(&api_key).await {
                    Next::Retry(fresh) => {
                        api_key = fresh;
                        renewed = true;
                        continue;
                    }
                    Next::Busy => return Err(busy()),
                    Next::SignedOut => return answer(response).await,
                }
            }
            // The renewed token refused too: the server's key list hasn't caught up. Busy, with no
            // second renewal spent.
            Ok(response) if response.status().as_u16() == 401 => return Err(busy()),
            Ok(response) => return answer(response).await,
            Err(error) => {
                failures += 1;
                if failures >= POLL_FAILURES {
                    return Err(error.into());
                }
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(POLL_MOST);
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
    async fn says_a_piece_is_saved_by_its_name() {
        let server = MockServer::start().await;
        Mock::given(method("DELETE"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        saved(&server.uri(), "test-key", "chunk_rec_1").await;
    }

    /// Answers with `status`, noting when each request arrived.
    struct Timed(
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<std::time::Instant>>>,
    );

    impl wiremock::Respond for Timed {
        fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
            self.1.lock().unwrap().push(std::time::Instant::now());
            ResponseTemplate::new(self.0).set_body_json(serde_json::json!({ "id": "chunk_rec_1" }))
        }
    }

    #[tokio::test]
    async fn asks_at_once_then_backs_off() {
        let server = MockServer::start().await;
        let (submitted, asked) = (Default::default(), std::sync::Arc::default());
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(Timed(202, std::sync::Arc::clone(&submitted)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(Timed(202, std::sync::Arc::clone(&asked)))
            .up_to_n_times(2)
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
        do_transcribe_file(
            &create_client(),
            &server.uri(),
            "test-key",
            &ListenParams::default(),
            takeaway_data::english_1::AUDIO_PATH.into(),
        )
        .await
        .unwrap();
        let submitted: std::sync::Arc<std::sync::Mutex<Vec<std::time::Instant>>> = submitted;
        let (submitted, asked) = (submitted.lock().unwrap()[0], asked.lock().unwrap().clone());
        // Asked right after the job went in, then 250 ms on: a fixed 2 s came before every ask.
        assert!(asked[0] - submitted < std::time::Duration::from_secs(1));
        assert!(asked[1] - asked[0] < std::time::Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_check_whose_token_ran_out_asks_again_with_a_fresh_one() {
        use wiremock::matchers::header;
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .mount(&server)
            .await;
        // The token the job went in with has run out by the time it's done.
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .and(header("authorization", "Bearer fresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "metadata": { "duration": 1 },
                "results": { "channels": [] }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(401).set_body_string("sign in again"))
            .mount(&server)
            .await;
        let source: crate::TokenSource =
            std::sync::Arc::new(|_| Box::pin(async { crate::Renewal::Token("fresh".to_owned()) }));
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let response = crate::FRESH_TOKEN
            .scope(
                source,
                do_transcribe_file(
                    &client,
                    &uri,
                    "first",
                    &params,
                    takeaway_data::english_1::AUDIO_PATH.into(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(response.metadata["duration"], 1);
    }

    #[tokio::test]
    async fn a_submit_whose_token_ran_out_goes_again_with_a_fresh_one() {
        use wiremock::matchers::header;
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .and(header("authorization", "Bearer fresh"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(401).set_body_string("sign in again"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .and(header("authorization", "Bearer fresh"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "metadata": { "duration": 1 },
                "results": { "channels": [] }
            })))
            .mount(&server)
            .await;
        let source: crate::TokenSource =
            std::sync::Arc::new(|_| Box::pin(async { crate::Renewal::Token("fresh".to_owned()) }));
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let response = crate::FRESH_TOKEN
            .scope(
                source,
                do_transcribe_file(
                    &client,
                    &uri,
                    "stale",
                    &params,
                    takeaway_data::english_1::AUDIO_PATH.into(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(response.metadata["duration"], 1);
    }

    #[tokio::test]
    async fn a_revoked_session_is_a_sign_out_not_a_retry() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(401).set_body_string("sign in again"))
            .expect(1)
            .mount(&server)
            .await;
        // Told which token was refused, the app renews its session, and the renewal fails: the
        // session was revoked.
        let source: crate::TokenSource = std::sync::Arc::new(|refused: Option<String>| {
            assert_eq!(refused.as_deref(), Some("revoked"));
            Box::pin(async { crate::Renewal::SignedOut })
        });
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let error = crate::FRESH_TOKEN
            .scope(
                source,
                do_transcribe_file(
                    &client,
                    &uri,
                    "revoked",
                    &params,
                    takeaway_data::english_1::AUDIO_PATH.into(),
                ),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.transcription_kind(),
            crate::TranscriptionErrorKind::SignedOut
        );
        server.verify().await;
    }

    /// A submit answered 401, with what the app's token source then says.
    async fn refused_submit(renewal: crate::Renewal, posts: u64) -> Error {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(401).set_body_string("sign in again"))
            .expect(posts)
            .mount(&server)
            .await;
        let source: crate::TokenSource = std::sync::Arc::new(move |_| {
            let renewal = renewal.clone();
            Box::pin(async move { renewal })
        });
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let error = crate::FRESH_TOKEN
            .scope(
                source,
                do_transcribe_file(
                    &client,
                    &uri,
                    "stale",
                    &params,
                    takeaway_data::english_1::AUDIO_PATH.into(),
                ),
            )
            .await
            .unwrap_err();
        server.verify().await;
        error
    }

    #[tokio::test]
    async fn only_a_refused_session_reads_as_signed_out() {
        use crate::{Renewal, TranscriptionErrorKind as Kind};
        // The server's key list hasn't caught up: the renewed token is refused too. Busy, waited
        // out, no second renewal.
        let stall = refused_submit(Renewal::Token("renewed".into()), 2).await;
        assert_eq!(stall.transcription_kind(), Kind::ProviderDown);
        // Offline, an issuer fault or a held lock: no token for now. Busy, nothing sent again.
        let offline = refused_submit(Renewal::Unavailable, 1).await;
        assert_eq!(offline.transcription_kind(), Kind::ProviderDown);
        // The same token back: not renewable yet, not refused.
        let same = refused_submit(Renewal::Token("stale".into()), 1).await;
        assert_eq!(same.transcription_kind(), Kind::ProviderDown);
        // The account refused the session: signed out.
        let refused = refused_submit(Renewal::SignedOut, 1).await;
        assert_eq!(refused.transcription_kind(), Kind::SignedOut);
    }

    #[tokio::test]
    async fn a_status_check_refused_after_renewal_is_busy_not_signed_out() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(401))
            .expect(2)
            .mount(&server)
            .await;
        let renewals = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = renewals.clone();
        let source: crate::TokenSource = std::sync::Arc::new(move |_| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { crate::Renewal::Token("renewed".to_owned()) })
        });
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let error = crate::FRESH_TOKEN
            .scope(
                source,
                do_transcribe_file(
                    &client,
                    &uri,
                    "stale",
                    &params,
                    takeaway_data::english_1::AUDIO_PATH.into(),
                ),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.transcription_kind(),
            crate::TranscriptionErrorKind::ProviderDown
        );
        // One renewal, not one per refusal: refresh tokens rotate on use.
        assert_eq!(renewals.load(std::sync::atomic::Ordering::SeqCst), 1);
        server.verify().await;
    }

    #[tokio::test]
    async fn keeps_asking_after_too_many_asks() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .mount(&server)
            .await;
        // More 429s than the client's own retries take: the job is still asked after, not failed.
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(429))
            .up_to_n_times(8)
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
    async fn answers_a_refused_piece_without_uploading_it_again() {
        let server = MockServer::start().await;
        Mock::given(path("/jobs"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(serde_json::json!({ "kind": "bad_request" })),
            )
            .mount(&server)
            .await;
        Mock::given(path("/listen"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let error = do_transcribe_file(
            &create_client(),
            &server.uri(),
            "test-key",
            &ListenParams::default(),
            takeaway_data::english_1::AUDIO_PATH.into(),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, Error::UnexpectedStatus { status, .. } if status == 400));
    }

    #[tokio::test]
    async fn gives_up_on_checks_that_never_answer_instead_of_hanging() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/jobs"))
            .respond_with(ResponseTemplate::new(202).set_body_json(serde_json::json!({
                "id": "chunk_rec_1"
            })))
            .mount(&server)
            .await;
        // A socket gone quiet after a sleep: each check hangs.
        Mock::given(method("GET"))
            .and(path("/jobs/chunk_rec_1"))
            .respond_with(ResponseTemplate::new(202).set_delay(std::time::Duration::from_secs(60)))
            .mount(&server)
            .await;
        let (client, uri, params) = (create_client(), server.uri(), ListenParams::default());
        let run = do_transcribe_file(
            &client,
            &uri,
            "test-key",
            &params,
            takeaway_data::english_1::AUDIO_PATH.into(),
        );
        let ended = tokio::time::timeout(std::time::Duration::from_secs(30), run).await;
        assert!(
            matches!(ended, Ok(Err(_))),
            "the run fails, so the retry loop takes over"
        );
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
