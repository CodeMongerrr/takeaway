//! Where a hosted run gets a fresh access token. Tokens live minutes, and a long recording's
//! segments and status checks outlast the first one, so each asks again rather than reusing it.

pub type TokenSource = std::sync::Arc<
    dyn Fn() -> futures_util::future::BoxFuture<'static, Option<String>> + Send + Sync,
>;

tokio::task_local! {
    /// Set by the app around a hosted run; without it the run's own token is used throughout.
    pub static FRESH_TOKEN: TokenSource;
}

/// A fresh token, when the app gave a way to get one.
pub(crate) async fn fresh_token() -> Option<String> {
    let source = FRESH_TOKEN.try_with(Clone::clone).ok()?;
    source().await
}
