//! Where a hosted run gets a fresh access token. Tokens live minutes, and a long recording's
//! segments and status checks outlast the first one, so each asks again rather than reusing it.

/// Asked with the token the server just refused, if any: then the app renews its session rather
/// than handing back a cached token that is still in date (key-list stall, clock skew).
pub type TokenSource = std::sync::Arc<
    dyn Fn(Option<String>) -> futures_util::future::BoxFuture<'static, Renewal> + Send + Sync,
>;

/// What the app's token source answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Renewal {
    Token(String),
    /// The account refused the session itself: the person must sign in again.
    SignedOut,
    /// No token for now (offline, a server fault, a lock held elsewhere): the session may still
    /// be good, so the work waits and tries again later.
    Unavailable,
}

tokio::task_local! {
    /// Set by the app around a hosted run; without it the run's own token is used throughout.
    pub static FRESH_TOKEN: TokenSource;
}

/// A fresh token, when the app gave a way to get one.
pub(crate) async fn fresh_token(refused: Option<&str>) -> Option<Renewal> {
    let source = FRESH_TOKEN.try_with(Clone::clone).ok()?;
    Some(source(refused.map(str::to_owned)).await)
}
