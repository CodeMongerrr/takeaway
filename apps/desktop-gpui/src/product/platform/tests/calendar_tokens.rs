use super::*;

#[tokio::test]
async fn the_google_calendar_token_is_cached_and_refusals_say_what_to_do() {
    let server = MockServer::start().await;
    let store = Arc::new(MemoryStore::default());
    *store.0.lock().unwrap() =
        Some(serde_json::json!({ "access_token": "ours", "expires_at": now() + 3600 }).to_string());
    let platform = platform(&server, store).await;
    let granted = Mock::given(method("POST"))
        .and(path("/google/calendar-token"))
        .and(header("authorization", "Bearer ours"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({ "access_token": "google", "expires_at": now() + 3600 }),
        ))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    for _ in 0..2 {
        assert_eq!(
            platform.google_calendar().await.unwrap(),
            GoogleCalendar::Token("google".into())
        );
    }
    drop(granted);

    // Google refused the token, so the next call asks the platform, which says it's gone.
    platform.forget_google_calendar().await;
    let gone = Mock::given(method("POST"))
        .and(path("/google/calendar-token"))
        .respond_with(ResponseTemplate::new(409))
        .mount_as_scoped(&server)
        .await;
    assert_eq!(
        platform.google_calendar().await.unwrap(),
        GoogleCalendar::NotConnected
    );
    drop(gone);
    // Google calendars switched off in this environment: the button hides.
    let off = Mock::given(method("POST"))
        .and(path("/google/calendar-token"))
        .respond_with(ResponseTemplate::new(404))
        .mount_as_scoped(&server)
        .await;
    assert_eq!(
        platform.google_calendar().await.unwrap(),
        GoogleCalendar::Unavailable
    );
    drop(off);
    // A token from before Takeaway asked for calendar access means signing in again.
    Mock::given(method("POST"))
        .and(path("/google/calendar-token"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    assert_eq!(
        platform.google_calendar().await.unwrap(),
        GoogleCalendar::SignIn
    );
}

#[tokio::test]
async fn a_refused_refresh_during_a_calendar_token_signs_out_instead_of_hanging() {
    let server = MockServer::start().await;
    let store = Arc::new(MemoryStore::default());
    *store.0.lock().unwrap() = Some(
        serde_json::json!({ "access_token": "old", "refresh_token": "refresh-1", "expires_at": 1 })
            .to_string(),
    );
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;
    let platform = platform(&server, store.clone()).await;
    let calendar = tokio::time::timeout(Duration::from_secs(5), platform.google_calendar())
        .await
        .expect("the calendar token must not wait on itself");
    assert_eq!(calendar.unwrap(), GoogleCalendar::SignIn);
    // Every hosted request, recording start included, waits on this lock.
    tokio::time::timeout(Duration::from_secs(5), platform.access_token())
        .await
        .expect("the refresh lock is released")
        .unwrap_err();
    assert!(
        store.0.lock().unwrap().is_none(),
        "the sign-in is forgotten"
    );
}

#[tokio::test]
async fn the_outlook_calendar_token_is_cached_and_refusals_say_what_to_do() {
    let server = MockServer::start().await;
    let store = Arc::new(MemoryStore::default());
    *store.0.lock().unwrap() =
        Some(serde_json::json!({ "access_token": "ours", "expires_at": now() + 3600 }).to_string());
    let platform = platform(&server, store).await;
    let granted = Mock::given(method("POST"))
        .and(path("/microsoft/calendar-token"))
        .and(header("authorization", "Bearer ours"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            serde_json::json!({ "access_token": "graph", "expires_at": now() + 3600 }),
        ))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    for _ in 0..2 {
        assert_eq!(
            platform.outlook_calendar().await.unwrap(),
            OutlookCalendar::Token("graph".into())
        );
    }
    drop(granted);

    platform.forget_outlook_calendar().await;
    for (status, expected) in [
        (409, OutlookCalendar::NotConnected),
        (401, OutlookCalendar::SignIn),
        (403, OutlookCalendar::SignIn),
        (404, OutlookCalendar::Unavailable),
    ] {
        let refused = Mock::given(method("POST"))
            .and(path("/microsoft/calendar-token"))
            .respond_with(ResponseTemplate::new(status))
            .mount_as_scoped(&server)
            .await;
        assert_eq!(platform.outlook_calendar().await.unwrap(), expected);
        drop(refused);
    }
    Mock::given(method("POST"))
        .and(path("/microsoft/calendar-token"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    assert!(platform.outlook_calendar().await.is_err());
}
