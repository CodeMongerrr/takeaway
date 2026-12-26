//! Services the person connects with a link of their own. Such a link lets anyone post there, so
//! it lives only in the secure store: never in the library, a log, an error or an export.

use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use desktop_runtime::Result;
use gpui::{App, Global};
use takeaway_http::TAKEAWAY_USER_AGENT;
use zeroize::Zeroizing;

use super::{developers_view::Developers, failure};
use crate::product::secure_store::SecureStore;

const SLACK_KEY: &str = "connection:slack";
/// The channel "Add to Slack" picked. A pasted link doesn't name one.
const CHANNEL_KEY: &str = "connection:slack:channel";
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Slack,
    Zapier,
}

impl Service {
    fn key(self) -> &'static str {
        match self {
            Self::Slack => SLACK_KEY,
            Self::Zapier => "connection:zapier",
        }
    }

    /// Only the service's own webhook host and path, over https: notes go nowhere else.
    fn link(self, text: &str) -> Option<reqwest::Url> {
        let (host, path) = match self {
            Self::Slack => ("hooks.slack.com", "/services/"),
            Self::Zapier => ("hooks.zapier.com", "/hooks/"),
        };
        let url = reqwest::Url::parse(text.trim()).ok()?;
        (url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().starts_with(path))
        .then_some(url)
    }

    fn not_a_link(self) -> &'static str {
        match self {
            Self::Slack => "That isn't a Slack channel link.",
            Self::Zapier => "That isn't a Zapier hook link.",
        }
    }

    fn not_sent(self) -> &'static str {
        match self {
            Self::Slack => "Couldn't send to Slack. Try again.",
            Self::Zapier => "Couldn't send to Zapier. Try again.",
        }
    }
}

/// What became of a message that may have left.
#[derive(Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// No clear answer: the service may have it, so it is not offered again.
    Unclear,
}

static SECRETS: OnceLock<Arc<dyn SecureStore>> = OnceLock::new();

pub fn use_secure_store(store: Arc<dyn SecureStore>) {
    let _ = SECRETS.set(store);
}

fn secrets(service: Service) -> Result<&'static Arc<dyn SecureStore>> {
    SECRETS.get().ok_or_else(|| failure(service.not_sent()))
}

pub async fn connect(service: Service, link: Zeroizing<String>) -> Result<()> {
    let url = service
        .link(&link)
        .ok_or_else(|| failure(service.not_a_link()))?;
    let store = secrets(service)?;
    if service == Service::Slack {
        store.remove(CHANNEL_KEY.into()).await?;
    }
    store
        .write(service.key().into(), Zeroizing::new(url.to_string()))
        .await
}

/// Keeps what "Add to Slack" was handed, checked like a pasted link.
pub async fn save_slack(link: Zeroizing<String>, channel: String) -> Result<()> {
    connect(Service::Slack, link).await?;
    if channel.is_empty() {
        return Ok(());
    }
    secrets(Service::Slack)?
        .write(CHANNEL_KEY.into(), Zeroizing::new(channel))
        .await
}

pub async fn disconnect(service: Service) -> Result<()> {
    let store = secrets(service)?;
    if service == Service::Slack {
        store.remove(CHANNEL_KEY.into()).await?;
    }
    store.remove(service.key().into()).await
}

/// Signing out takes the links with it: whoever signs in next on this Mac must not post to them.
/// A session that only expires keeps them.
pub async fn forget(store: &dyn SecureStore) -> Result<()> {
    for key in [
        CHANNEL_KEY,
        Service::Slack.key(),
        Service::Zapier.key(),
        OWNER_KEY,
    ] {
        store.remove(key.into()).await?;
    }
    Ok(())
}

/// The account the links were last kept for.
const OWNER_KEY: &str = "connection:owner";

/// Forgets the links when `user` is not who they were kept for: a sign-in that expired left them.
pub async fn keep_for(store: &dyn SecureStore, user: &str) -> Result<()> {
    let owner = store.read(OWNER_KEY.into()).await?;
    match owner.as_ref().map(|owner| owner.as_str()) {
        Some(owner) if owner == user => return Ok(()),
        Some(_) => forget(store).await?,
        None => {}
    }
    store
        .write(OWNER_KEY.into(), Zeroizing::new(user.to_owned()))
        .await
}

/// What the menus draw from, so drawing never reads the keychain.
#[derive(Default)]
pub struct Connected {
    /// The channel's name, empty for a pasted link.
    slack: Option<String>,
    zapier: bool,
}

impl Global for Connected {}

impl Connected {
    pub fn has(service: Service, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|state| match service {
            Service::Slack => state.slack.is_some(),
            Service::Zapier => state.zapier,
        })
    }

    pub fn channel(cx: &App) -> Option<&str> {
        cx.try_global::<Self>()?.slack.as_deref()
    }
}

/// Asked without a click, so it never raises a keychain dialog.
async fn read() -> Connected {
    let Some(store) = SECRETS.get() else {
        return Connected::default();
    };
    let has = |key: &str| store.read_quietly(key.into());
    let slack = if matches!(has(SLACK_KEY).await, Ok(Some(_))) {
        let channel = has(CHANNEL_KEY).await.ok().flatten();
        Some(channel.map(|name| name.to_string()).unwrap_or_default())
    } else {
        None
    };
    Connected {
        slack,
        zapier: matches!(has(Service::Zapier.key()).await, Ok(Some(_))),
    }
}

/// Reads the store again and tells whoever draws from it.
pub fn refresh(cx: &mut App) {
    let Some(developers) = cx.try_global::<Developers>() else {
        return;
    };
    let runtime = developers.runtime.clone();
    cx.spawn(async move |cx| {
        let Ok(reply) = runtime.service(|_| async { Ok(read().await) }) else {
            return;
        };
        if let Ok(connected) = reply.receive().await {
            cx.update(|cx| cx.set_global(connected));
        }
    })
    .detach();
}

/// Posts `text` to the connected service. Only the preview's Send calls this.
pub async fn send(service: Service, text: &str) -> Result<Delivery> {
    let link = secrets(service)?
        .read(service.key().into())
        .await?
        .ok_or_else(|| failure(service.not_sent()))?;
    // Checked again: whatever is in the store, nothing is posted anywhere but the service.
    let url = service
        .link(&link)
        .ok_or_else(|| failure(service.not_sent()))?;
    post(service, url, text, TIMEOUT).await
}

/// Meeting text must not be able to page a channel or forge a link.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Every failure reads the same: a reqwest error could carry the link.
async fn post(
    service: Service,
    url: reqwest::Url,
    text: &str,
    timeout: Duration,
) -> Result<Delivery> {
    let client = reqwest::Client::builder()
        .user_agent(TAKEAWAY_USER_AGENT)
        .timeout(timeout)
        .retry(reqwest::retry::never())
        // A redirect would hand the notes to wherever it points.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| failure(service.not_sent()))?;
    let response = client
        .post(url)
        // Only Slack reads markup in what it is sent.
        .json(&serde_json::json!({ "text": match service {
            Service::Slack => escaped(text),
            Service::Zapier => text.to_owned(),
        } }))
        .send()
        .await;
    match response {
        Ok(response) if response.status().is_success() => Ok(Delivery::Sent),
        Ok(response) => {
            tracing::warn!(status = %response.status(), "a connected service did not take a message");
            if response.status().is_server_error() {
                Ok(Delivery::Unclear)
            } else {
                Err(failure(service.not_sent()))
            }
        }
        // Never connected, so nothing left this Mac.
        Err(error) if error.is_connect() => Err(failure(service.not_sent())),
        Err(_) => Ok(Delivery::Unclear),
    }
}

#[cfg(test)]
mod tests {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, method, path},
    };

    use super::*;

    #[test]
    fn only_the_services_own_webhook_link_is_taken() {
        assert!(
            Service::Slack
                .link(" https://hooks.slack.com/services/T0/B0/x ")
                .is_some()
        );
        let zap = "https://hooks.zapier.com/hooks/catch/1/x/";
        assert!(Service::Zapier.link(zap).is_some());
        assert!(Service::Slack.link(zap).is_none());
        for bad in [
            "http://hooks.zapier.com/hooks/catch/1",
            "https://hooks.zapier.com.example.com/hooks/catch/1",
            "https://hooks.zapier.com/other",
        ] {
            assert!(Service::Zapier.link(bad).is_none(), "{bad}");
        }
        for bad in [
            "http://hooks.slack.com/services/T0/B0/x",
            "https://hooks.slack.com.example.com/services/T0",
            "https://example.com/services/T0",
            "https://hooks.slack.com@example.com/services/T0",
            "https://me@hooks.slack.com/services/T0",
            "https://hooks.slack.com:8443/services/T0",
            "https://hooks.slack.com/other",
            "not a link",
        ] {
            assert!(Service::Slack.link(bad).is_none(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_message_is_escaped_and_each_answer_is_read_once() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ok"))
            .and(body_json(
                serde_json::json!({ "text": "&lt;!channel&gt; Q&amp;A" }),
            ))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        for (route, answer) in [
            (
                "/moved",
                ResponseTemplate::new(307).insert_header("location", "/ok"),
            ),
            ("/refused", ResponseTemplate::new(404)),
            ("/broken", ResponseTemplate::new(500)),
            (
                "/slow",
                ResponseTemplate::new(200).set_delay(Duration::from_secs(2)),
            ),
        ] {
            Mock::given(path(route))
                .respond_with(answer)
                .expect(1)
                .mount(&server)
                .await;
        }
        let send = |url: String| async move {
            let url = reqwest::Url::parse(&url).unwrap();
            post(
                Service::Slack,
                url,
                "<!channel> Q&A",
                Duration::from_millis(500),
            )
            .await
        };
        let at = |route: &str| format!("{}{route}", server.uri());

        assert_eq!(send(at("/ok")).await.unwrap(), Delivery::Sent);
        for route in ["/moved", "/refused"] {
            let refused = send(at(route)).await.unwrap_err();
            assert!(!refused.to_string().contains(route), "{refused}");
        }
        for route in ["/broken", "/slow"] {
            assert_eq!(send(at(route)).await.unwrap(), Delivery::Unclear);
        }
        // Nothing listens on port 1: it never left, so it may be tried again.
        assert!(send("http://127.0.0.1:1/".into()).await.is_err());
    }
}
