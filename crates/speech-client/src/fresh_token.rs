//! Where a hosted run gets a fresh access token. Tokens live minutes, and a long recording's
//! segments and status checks outlast the first one, so each asks again rather than reusing it.

/// Asked with the token the server just refused, if any: then the app renews its session rather
/// than handing back a cached token that is still in date (key-list stall, clock skew), and
/// answers None only when that renewal fails, which is a real sign-out.
pub type TokenSource = std::sync::Arc<
    dyn Fn(Option<String>) -> futures_util::future::BoxFuture<'static, Option<String>>
        + Send
        + Sync,
>;

tokio::task_local! {
    /// Set by the app around a hosted run; without it the run's own token is used throughout.
    pub static FRESH_TOKEN: TokenSource;
}

/// A fresh token, when the app gave a way to get one.
pub(crate) async fn fresh_token(refused: Option<&str>) -> Option<String> {
    let source = FRESH_TOKEN.try_with(Clone::clone).ok()?;
    source(refused.map(str::to_owned)).await
}
