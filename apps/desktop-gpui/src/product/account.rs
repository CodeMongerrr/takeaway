//! The signed-in Takeaway account and what its plan has left, as one app-wide value every
//! hosted surface reads.

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{App, Global};

/// The allowance key for hosted transcription time.
pub const TRANSCRIPTION: &str = "transcribe_seconds";
/// The allowance key for hosted summaries and chat.
pub const LANGUAGE: &str = "ai_tokens";
/// The subscription status the account service reports during a trial.
const TRIALING: &str = "trialing";
/// The plan the account service reports for an account without one.
pub const NO_PLAN: &str = "none";

/// Shown when the plan's hours or AI use ran out. Views offer "Choose a plan" next to it.
pub const PLAN_LIMIT: &str =
    "You've used everything your plan includes. Choose a plan to keep going.";
/// The daily cap on notes and Ask anything. Hours have no daily cap.
pub const DAILY_AI_LIMIT: &str =
    "You've reached today's limit for notes and questions. It resets tomorrow.";
/// Shown when the hosted service is briefly unavailable or busy.
pub const UNAVAILABLE: &str = "Takeaway is busy right now. Try again shortly.";

/// Turns the hosted API's `limit_reached` refusal, or its 503 pause, into a sentence a person
/// can act on.
pub fn limit_message(error: &str) -> Option<String> {
    if [PLAN_LIMIT, DAILY_AI_LIMIT, UNAVAILABLE].contains(&error) {
        return None;
    }
    // Both pauses end at the next UTC midnight, which the Worker's Retry-After counts down to.
    let until = || {
        let midnight = (chrono::Utc::now().date_naive() + chrono::Days::new(1))
            .and_time(chrono::NaiveTime::MIN)
            .and_utc();
        let local = midnight.with_timezone(&chrono::Local);
        let whole_hour = chrono::Timelike::minute(&local) == 0;
        local
            .format(if whole_hour { "%-I %p" } else { "%-I:%M %p" })
            .to_string()
    };
    if error.contains("app_paused") {
        return Some(format!(
            "Takeaway is paused for everyone until {}. It isn't anything you did.",
            until()
        ));
    }
    // This person's hidden spend ceiling: never an amount, never a plan limit.
    if error.contains("paused until tomorrow") {
        return Some(format!("Takeaway is temporarily paused until {}.", until()));
    }
    if error.contains("503") && (error.contains("unavailable") || error.contains("busy")) {
        return Some(UNAVAILABLE.into());
    }
    // Unquoted: the batch path hands over the error's Debug form, where quotes are escaped.
    error.contains("limit_reached").then(|| {
        if error.contains("daily_limit") {
            DAILY_AI_LIMIT
        } else {
            PLAN_LIMIT
        }
        .into()
    })
}

/// Opens checkout in the browser. The account refreshes on its own while payment finishes.
pub fn open_checkout(cx: &App) {
    if let Some(account) = cx
        .try_global::<crate::application_services::PlatformAccount>()
        .cloned()
    {
        let open = account.billing(true);
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = open.await {
                    tracing::warn!(%error, "checkout did not open");
                }
            })
            .detach();
    }
}

/// What an account without a plan is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Trial,
    Checkout,
}

/// The status line a plan in trouble shows, next to the plan name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The card was declined. The plan keeps working while it retries.
    PastDue,
    /// Canceled: it works until this time, the period end.
    Ending(i64),
}

/// The plan as the account service reports it. The name is for display only: what the
/// account can use is whatever `remaining` still holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Claims {
    pub plan: String,
    /// The subscription status, as reported.
    pub status: String,
    /// The period's allowance by key, and what is left of it.
    pub limits: std::collections::BTreeMap<String, f64>,
    pub remaining: std::collections::BTreeMap<String, f64>,
    pub period_end: Option<i64>,
    /// Whether the service would start a trial. `None` when an older service doesn't say.
    pub trial_available: Option<bool>,
    /// Set when the plan is a seat on a team's plan.
    pub team_id: Option<String>,
}

impl Claims {
    /// Whether anything is left of one allowance.
    pub fn has(&self, capability: &str) -> bool {
        self.remaining
            .get(capability)
            .is_some_and(|left| *left > 0.)
    }

    /// Whether anything is left of any allowance.
    pub fn has_any(&self) -> bool {
        self.remaining.values().any(|left| *left > 0.)
    }

    pub fn trial(&self) -> bool {
        self.status == TRIALING
    }

    /// Whole days left of a running trial, rounded up.
    pub fn trial_days_left(&self, now: i64) -> Option<i64> {
        let left = self.period_end.filter(|_| self.trial())? - now;
        (left > 0).then_some((left + 86_399) / 86_400)
    }

    /// The trial while the service says it's there, checkout once it says it's used.
    pub fn offer(&self) -> Option<Offer> {
        if self.plan != NO_PLAN {
            return None;
        }
        self.trial_available.map(|available| {
            if available {
                Offer::Trial
            } else {
                Offer::Checkout
            }
        })
    }

    /// A plan this person pays for, so the billing portal has a subscription to show. A team's
    /// billing lives on its team page.
    pub fn paid(&self) -> bool {
        self.plan != NO_PLAN
            && self.team_id.is_none()
            && matches!(self.status.as_str(), "active" | "past_due" | "canceled")
    }

    pub fn standing(&self) -> Option<Standing> {
        match self.status.as_str() {
            "past_due" => Some(Standing::PastDue),
            "canceled" => self.period_end.map(Standing::Ending),
            _ => None,
        }
    }

    /// An active plan with something left of every allowance.
    #[cfg(test)]
    pub fn stocked() -> Self {
        Self {
            status: "active".into(),
            remaining: [
                (TRANSCRIPTION.to_owned(), 3600.),
                (LANGUAGE.to_owned(), 1000.),
            ]
            .into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: Arc<str>,
    pub email: Option<Arc<str>>,
    pub created_at: Option<Arc<str>>,
}

/// The account as the app last saw it. `claims` is `None` while the plan is loading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub user: Option<User>,
    pub claims: Option<Claims>,
    /// A sign-in is kept on this device. Set even while `user` can't load because the server
    /// is out of reach; only signing out or a refused sign-in clears it.
    pub stored_sign_in: bool,
}

impl Global for Account {}

/// Set in staging and stable builds that sign in through the platform: the app needs an
/// account before it opens, whatever AI it uses.
pub struct Required;

impl Global for Required {}

/// The builds people download. A build from source, with no channel, runs signed out.
pub fn official(channel: Option<takeaway_desktop_identity::Channel>) -> bool {
    use takeaway_desktop_identity::Channel;
    matches!(channel, Some(Channel::Staging | Channel::Stable))
}

pub fn required(cx: &App) -> bool {
    cx.has_global::<Required>()
}

/// The app shows only the sign-in step: an official build with no sign-in kept. A kept sign-in
/// the server can't be reached to check still opens the app.
pub fn gated(cx: &App) -> bool {
    required(cx) && !current(cx).stored_sign_in
}

impl Account {
    pub fn signed_in(&self) -> bool {
        self.user.is_some()
    }

    /// Whether the signed-in account has anything left of `capability`.
    pub fn has(&self, capability: &str) -> bool {
        self.signed_in()
            && self
                .claims
                .as_ref()
                .is_some_and(|claims| claims.has(capability))
    }

    /// Whether the signed-in account has any hosted allowance left.
    pub fn has_any(&self) -> bool {
        self.signed_in() && self.claims.as_ref().is_some_and(Claims::has_any)
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

pub fn current(cx: &App) -> Account {
    cx.try_global::<Account>().cloned().unwrap_or_default()
}

/// Whether the account can use the hosted service for `capability` right now.
pub fn has(capability: &str, cx: &App) -> bool {
    cx.try_global::<Account>()
        .is_some_and(|account| account.has(capability))
}

/// Whether the account can use any part of the hosted service right now.
pub fn has_any(cx: &App) -> bool {
    cx.try_global::<Account>().is_some_and(Account::has_any)
}

/// Replaces the app-wide account; views observing `Account` re-render.
pub fn set(account: Account, cx: &mut App) {
    if cx.try_global::<Account>() != Some(&account) {
        if let Some(user) = &account.user {
            let claims = account.claims.clone().unwrap_or_default();
            crate::telemetry::identify(
                &user.id,
                &claims.plan,
                claims.period_end.filter(|_| claims.trial()),
                user.created_at.as_deref(),
            );
        } else {
            crate::telemetry::clear_identity();
        }
        cx.set_global(account);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_limit_refusal_reads_as_a_sentence() {
        use super::{DAILY_AI_LIMIT, PLAN_LIMIT, limit_message};
        let body = r#"unexpected response status 402 Payment Required: {"error":"limit_reached","reason":"limit","plan":"light"}"#;
        assert_eq!(limit_message(body).as_deref(), Some(PLAN_LIMIT));
        // Hours have no daily cap, so a daily refusal is always the AI one.
        assert_eq!(
            limit_message(&body.replace("\"limit\",", "\"daily_limit\",")).as_deref(),
            Some(DAILY_AI_LIMIT)
        );
        assert_eq!(limit_message("timed out"), None);
        assert_eq!(limit_message(PLAN_LIMIT), None);
        assert_eq!(
            limit_message(&format!("{body:?}")).as_deref(),
            Some(PLAN_LIMIT)
        );
        let chat = r#"Provider returned HTTP 402. {"error":"limit_reached","reason":"no_plan"}"#;
        assert_eq!(limit_message(chat).as_deref(), Some(PLAN_LIMIT));
    }

    #[test]
    fn a_hosted_pause_or_outage_reads_as_a_sentence() {
        use super::{UNAVAILABLE, limit_message};
        for paused in [
            r#"UnexpectedStatus { status: 503, body: "hosted transcription is paused until tomorrow, or use your own key" }"#,
            "Provider returned HTTP 503. hosted AI is paused until tomorrow, or use your own key",
        ] {
            let shown = limit_message(paused).unwrap();
            assert!(
                shown.starts_with("Takeaway is temporarily paused until "),
                "{shown}"
            );
            assert!(!shown.contains("plan") && !shown.contains('$'), "{shown}");
            assert_eq!(limit_message(&shown), None);
        }
        let everyone = r#"Provider returned HTTP 503. {"error":"app_paused","resetsAt":"2026-12-14T00:00:00.000Z"}"#;
        let shown = limit_message(everyone).unwrap();
        assert!(
            shown.starts_with("Takeaway is paused for everyone until "),
            "{shown}"
        );
        assert!(shown.ends_with(". It isn't anything you did."), "{shown}");
        assert_eq!(
            limit_message(&format!(
                "UnexpectedStatus {{ status: 503, body: {:?} }}",
                everyone
            )),
            Some(shown)
        );
        let down =
            r#"UnexpectedStatus { status: 503, body: "transcription is unavailable, try again" }"#;
        assert_eq!(limit_message(down).as_deref(), Some(UNAVAILABLE));
        assert_eq!(
            limit_message(
                "unexpected response status 503 Service Unavailable: the model is busy, try again shortly"
            )
            .as_deref(),
            Some(UNAVAILABLE)
        );
    }

    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn left(key: &str, amount: f64) -> Claims {
        Claims {
            remaining: [(key.to_owned(), amount)].into(),
            ..Claims::default()
        }
    }

    #[test]
    fn access_follows_what_is_left_of_each_allowance() {
        let claims = left(TRANSCRIPTION, 60.);
        assert!(claims.has(TRANSCRIPTION) && claims.has_any());
        assert!(!claims.has(LANGUAGE));
        let spent = left(TRANSCRIPTION, 0.);
        assert!(!spent.has(TRANSCRIPTION) && !spent.has_any());
    }

    #[test]
    fn a_trial_counts_whole_days_until_the_period_ends() {
        let trial = |end: i64| Claims {
            status: "trialing".into(),
            period_end: Some(end),
            ..Claims::default()
        };
        assert_eq!(trial(NOW + 5 * DAY - 60).trial_days_left(NOW), Some(5));
        assert_eq!(trial(NOW - 1).trial_days_left(NOW), None);
        let active = Claims {
            status: "active".into(),
            period_end: Some(NOW + DAY),
            ..Claims::default()
        };
        assert_eq!(active.trial_days_left(NOW), None);
    }

    #[test]
    fn the_trial_is_offered_only_while_the_service_says_so() {
        let none = |trial_available| Claims {
            plan: NO_PLAN.into(),
            status: "none".into(),
            trial_available,
            ..Claims::default()
        };
        assert_eq!(none(Some(true)).offer(), Some(Offer::Trial));
        assert_eq!(none(Some(false)).offer(), Some(Offer::Checkout));
        assert_eq!(none(None).offer(), None);
        let on_a_plan = Claims {
            plan: "trial".into(),
            trial_available: Some(true),
            ..Claims::default()
        };
        assert_eq!(on_a_plan.offer(), None);
    }

    #[test]
    fn only_past_due_and_canceled_plans_get_a_status_line() {
        let status = |status: &str| Claims {
            status: status.into(),
            period_end: Some(NOW),
            ..Claims::default()
        };
        assert_eq!(status("past_due").standing(), Some(Standing::PastDue));
        assert_eq!(status("canceled").standing(), Some(Standing::Ending(NOW)));
        for quiet in ["active", "trialing", "none"] {
            assert_eq!(status(quiet).standing(), None);
        }
    }

    #[test]
    fn only_a_plan_paid_for_alone_has_a_billing_portal() {
        let plan = |plan: &str, status: &str, team_id: Option<&str>| Claims {
            plan: plan.into(),
            status: status.into(),
            team_id: team_id.map(Into::into),
            ..Claims::default()
        };
        assert!(plan("light", "active", None).paid());
        assert!(plan("medium", "past_due", None).paid());
        assert!(!plan("trial", "trialing", None).paid());
        assert!(!plan(NO_PLAN, "none", None).paid());
        assert!(!plan("teams", "active", Some("team-1")).paid());
    }

    #[test]
    fn only_downloaded_builds_need_an_account() {
        use takeaway_desktop_identity::Channel;
        assert!(official(Some(Channel::Staging)) && official(Some(Channel::Stable)));
        assert!(!official(Some(Channel::Dev)) && !official(Some(Channel::Nightly)));
        assert!(!official(None));
    }

    #[test]
    fn signed_out_or_loading_accounts_have_no_hosted_access() {
        let mut account = Account {
            user: Some(User {
                id: "u".into(),
                email: None,
                created_at: None,
            }),
            claims: Some(left(LANGUAGE, 1.)),
            stored_sign_in: true,
        };
        assert!(account.has(LANGUAGE) && account.has_any());
        account.user = None;
        assert!(!account.has(LANGUAGE) && !account.has_any());
        assert!(!Account::default().has_any());
    }
}
