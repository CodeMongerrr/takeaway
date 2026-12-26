//! "Add to Slack": the server runs Slack's sign-in, the browser comes back to this Mac with a
//! one-time ticket, and the channel's link is claimed once. The secret behind the claim never
//! leaves memory, so nobody else can claim it.

use std::time::Duration;

use desktop_runtime::Result;
use reqwest::{Method, Url};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use zeroize::Zeroizing;

use super::{CALLBACK_READ_TIMEOUT, Platform, ids};
use crate::product::local::{connections, failure};

/// How long the person has on Slack's page; the server forgets the connect after the same time.
const WINDOW: Duration = Duration::from_secs(300);
const FAILED: &str = "Slack wasn't connected. Try again.";
const PAGE: &str = "Go back to Takeaway.";

#[derive(serde::Deserialize)]
struct Started {
    url: String,
}

#[derive(serde::Deserialize)]
struct Claimed {
    url: String,
    channel: String,
}

impl Platform {
    pub async fn add_to_slack<F>(&self, open: impl FnOnce(Url) -> F) -> Result<()>
    where
        F: std::future::Future<Output = Result<()>>,
    {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| failure(FAILED))?;
        let port = listener.local_addr().map_err(|_| failure(FAILED))?.port();
        let (secret, _) = ids::pkce();
        let body = serde_json::json!({ "claim_hash": ids::sha256_hex(&secret), "port": port });
        let started: Started = self
            .api_with(Method::POST, "/slack/connect", Some(body))
            .await?;
        // Only Slack's own page is ever opened.
        let page = Url::parse(&started.url)
            .ok()
            .filter(|url| url.scheme() == "https" && url.host_str() == Some("slack.com"))
            .ok_or_else(|| failure(FAILED))?;
        open(page).await?;
        let ticket = tokio::time::timeout(WINDOW, wait_for_ticket(&listener))
            .await
            .map_err(|_| failure(FAILED))??;
        // Cancelled on Slack's page: nothing to say.
        let Some(ticket) = ticket else {
            return Ok(());
        };
        let body = serde_json::json!({ "secret": secret, "ticket": ticket });
        let claimed: Claimed = self
            .api_with(Method::POST, "/slack/claim", Some(body))
            .await?;
        connections::save_slack(Zeroizing::new(claimed.url), claimed.channel).await
    }
}

/// `Some(ticket)` or a cancel; None for any other request, which is left waiting.
fn parse(request: &str) -> Option<Option<String>> {
    let target = request.strip_prefix("GET ")?.split(' ').next()?;
    let query = target.strip_prefix("/slack?")?;
    if query == "error=cancelled" {
        return Some(None);
    }
    let ticket = query.strip_prefix("ticket=")?;
    (!ticket.is_empty()).then(|| Some(ticket.to_owned()))
}

async fn wait_for_ticket(listener: &TcpListener) -> Result<Option<String>> {
    loop {
        let (mut stream, _) = listener.accept().await.map_err(|_| failure(FAILED))?;
        let mut buffer = vec![0u8; 2048];
        // A connection that sends nothing must not hold up the one carrying the ticket.
        let read = tokio::time::timeout(CALLBACK_READ_TIMEOUT, stream.read(&mut buffer))
            .await
            .ok()
            .and_then(|read| read.ok())
            .unwrap_or(0);
        let outcome = parse(&String::from_utf8_lossy(&buffer[..read]));
        let (status, page) = match outcome {
            Some(_) => ("200 OK", PAGE),
            None => ("404 Not Found", ""),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        let _ = stream.write_all(reply.as_bytes()).await;
        let _ = stream.shutdown().await;
        if let Some(outcome) = outcome {
            return Ok(outcome);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_slack_return_is_taken() {
        assert_eq!(
            parse("GET /slack?ticket=abc HTTP/1.1"),
            Some(Some("abc".into()))
        );
        assert_eq!(parse("GET /slack?error=cancelled HTTP/1.1"), Some(None));
        for other in [
            "GET /favicon.ico HTTP/1.1",
            "GET /slack?ticket= HTTP/1.1",
            "POST /slack?ticket=abc HTTP/1.1",
            "",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }
}
