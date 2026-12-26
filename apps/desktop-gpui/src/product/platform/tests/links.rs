use super::*;

const LINKS: [&str; 3] = [
    "connection:slack",
    "connection:slack:channel",
    "connection:zapier",
];

/// Keeps each name apart, unlike [`MemoryStore`].
#[derive(Default)]
struct NamedStore(std::sync::Mutex<std::collections::BTreeMap<String, String>>);

impl SecureStore for NamedStore {
    fn read(&self, key: String) -> BoxFuture<'static, Result<Option<Zeroizing<String>>>> {
        let value = self
            .0
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .map(Zeroizing::new);
        Box::pin(async move { Ok(value) })
    }
    fn write(&self, key: String, value: Zeroizing<String>) -> BoxFuture<'static, Result<()>> {
        self.0.lock().unwrap().insert(key, value.to_string());
        Box::pin(async { Ok(()) })
    }
    fn remove(&self, key: String) -> BoxFuture<'static, Result<()>> {
        self.0.lock().unwrap().remove(&key);
        Box::pin(async { Ok(()) })
    }
}

fn connected(expires_at: u64) -> Arc<NamedStore> {
    let store = Arc::new(NamedStore::default());
    let session = serde_json::json!(
        { "access_token": "a", "refresh_token": "refresh-1", "expires_at": expires_at }
    );
    let mut values = store.0.lock().unwrap();
    values.insert(TOKENS_KEY.into(), session.to_string());
    values.extend(LINKS.map(|key| (key.into(), "made up".into())));
    drop(values);
    store
}

fn held_links(store: &NamedStore) -> usize {
    let values = store.0.lock().unwrap();
    LINKS
        .iter()
        .filter(|key| values.contains_key(**key))
        .count()
}

#[tokio::test]
async fn signing_out_offline_forgets_the_connected_links() {
    // Nothing listens here.
    let config = Config::new("http://127.0.0.1:9", "http://127.0.0.1:9", None).unwrap();
    let store = connected(u64::MAX / 2);
    let platform = Platform::new(config, store.clone()).await;
    platform.sign_out().await.unwrap();
    assert_eq!(held_links(&store), 0);
    // The same person signing in again starts without them.
    let again = connected(u64::MAX / 2).0.lock().unwrap()[TOKENS_KEY].clone();
    store.0.lock().unwrap().insert(TOKENS_KEY.into(), again);
    let platform = Platform::new(
        Config::new("http://127.0.0.1:9", "http://127.0.0.1:9", None).unwrap(),
        store.clone(),
    )
    .await;
    assert!(platform.account().stored_sign_in);
    assert_eq!(held_links(&store), 0);
}

#[tokio::test]
async fn a_session_that_expires_keeps_the_connected_links() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(
            ResponseTemplate::new(400)
                .set_body_json(serde_json::json!({ "error": "invalid_grant" })),
        )
        .mount(&server)
        .await;
    let store = connected(1);
    let config = Config::new(&server.uri(), &server.uri(), None).unwrap();
    let platform = Platform::new(config, store.clone()).await;
    assert!(platform.access_token().await.is_err());
    assert!(!platform.account().signed_in());
    assert_eq!(held_links(&store), LINKS.len());
}

/// Links left by `usr_1`, whose sign-in expired, after `id` signs in.
async fn links_after_an_expiry_and_a_sign_in_as(id: &str) -> usize {
    let server = MockServer::start().await;
    let store = connected(u64::MAX / 2);
    let config = Config::new(&server.uri(), &server.uri(), None).unwrap();
    let platform = Platform::new(config, store.clone()).await;
    for user in ["usr_1", id] {
        let _me = Mock::given(method("GET"))
            .and(path("/me"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": user })),
            )
            .mount_as_scoped(&server)
            .await;
        let _allowance = Mock::given(method("GET"))
            .and(path("/allowance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(allowance("pro", "active", 60)))
            .mount_as_scoped(&server)
            .await;
        if platform.account().stored_sign_in {
            platform.refresh_account().await.unwrap();
            platform.forget().await;
        } else {
            let again = serde_json::json!(
                { "access_token": "b", "refresh_token": "refresh-2", "expires_at": u64::MAX / 2 }
            );
            platform
                .switched(serde_json::from_value(again).unwrap())
                .await;
            platform.refresh_account().await.unwrap();
        }
    }
    held_links(&store)
}

#[tokio::test]
async fn another_account_signing_in_after_an_expiry_forgets_the_links() {
    assert_eq!(links_after_an_expiry_and_a_sign_in_as("usr_2").await, 0);
}

#[tokio::test]
async fn the_same_account_signing_in_after_an_expiry_keeps_the_links() {
    assert_eq!(
        links_after_an_expiry_and_a_sign_in_as("usr_1").await,
        LINKS.len()
    );
}
