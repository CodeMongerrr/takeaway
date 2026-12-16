//! The trial dialogs: trial started (or the small trial's offer to grow), a reminder to choose a
//! plan as the end comes close, no hosted trial, and trial used up. Each shows once per account,
//! kept in `app_settings`.

use std::collections::BTreeSet;

use desktop_runtime::{RuntimeHandle, ServiceError};
use gpui::{Context, FontWeight, Render, SharedString, Window, div, prelude::*, px};
use serde_json::json;

use crate::ui::theme::{Theme, radius, theme};

use super::account::{self, Account, NoTrial};
use crate::ui::a11y::Accessible;

const SEEN_KEY: &str = "gpui_trial_dialogs_seen";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dialog {
    Started {
        days: i64,
    },
    /// A personal email's five-hour trial started, with the way to thirty.
    Small,
    Reminder {
        days: i64,
    },
    /// Platform refused a hosted trial at start.
    NoTrial(NoTrial),
    /// The trial's time or hours are gone, on any tier.
    Ended,
}

/// A button on the trial-tier screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    AddWorkEmail,
    KeepGoing,
    SeePlans,
    OnDevice,
    OwnKey,
}

impl Choice {
    fn id(self) -> &'static str {
        match self {
            Self::AddWorkEmail => "trial-add-work-email",
            Self::KeepGoing => "trial-keep-going",
            Self::SeePlans => "trial-see-plans",
            Self::OnDevice => "trial-on-device",
            Self::OwnKey => "trial-own-key",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::AddWorkEmail => "Add work or school email",
            Self::KeepGoing => "Keep going",
            Self::SeePlans => "See plans",
            Self::OnDevice => "Use on-device",
            Self::OwnKey => "Use your own key",
        }
    }
}

const NO_TRIAL_LINE: &str = "Your account works. Use on-device or your own key, or pick a plan.";

/// The title, the line under it and the buttons of the screens a trial's tier decides.
pub fn tier_screen(dialog: &Dialog) -> Option<(&'static str, &'static str, &'static [Choice])> {
    use Choice::*;
    Some(match dialog {
        Dialog::Small => (
            "You're in",
            "Five free hours are ready. Add a work or school email and get thirty.",
            &[AddWorkEmail, KeepGoing],
        ),
        Dialog::NoTrial(NoTrial::Disposable) => (
            "This email can't start a hosted trial",
            NO_TRIAL_LINE,
            &[OnDevice, OwnKey, SeePlans],
        ),
        Dialog::NoTrial(NoTrial::Used) => (
            "This Mac or email already had a free trial",
            NO_TRIAL_LINE,
            &[OnDevice, OwnKey, SeePlans],
        ),
        Dialog::Ended => (
            "Your free hours are used up",
            "Add a work or school email for more. Or pick a plan.",
            &[AddWorkEmail, SeePlans, OnDevice, OwnKey],
        ),
        Dialog::Started { .. } | Dialog::Reminder { .. } => return None,
    })
}

/// Signed in with the plan loaded.
fn personal(account: &Account) -> bool {
    account.user.is_some() && account.claims.is_some()
}

/// The dialog to show now and the key that marks it seen.
pub fn next(account: &Account, now: i64, seen: &BTreeSet<String>) -> Option<(Dialog, String)> {
    if !personal(account) {
        return None;
    }
    let user = &account.user.as_ref()?.id;
    let claims = account.claims.as_ref()?;
    let unseen = |key: String| (!seen.contains(&key)).then_some(key);
    if let Some(why) = claims.no_trial() {
        let key = unseen(format!("trial_refused_seen:{user}"))?;
        return Some((Dialog::NoTrial(why), key));
    }
    let ended = || unseen(format!("trial_ended_seen:{user}")).map(|key| (Dialog::Ended, key));
    if let Some(days) = claims.trial_days_left(now) {
        // A small trial is over once its hours are, days and AI left or not.
        if claims.small_trial() && !claims.has(account::TRANSCRIPTION) {
            return ended();
        }
        if let Some(key) = unseen(format!("trial_started_seen:{user}")) {
            let dialog = if claims.small_trial() {
                Dialog::Small
            } else {
                Dialog::Started { days }
            };
            return Some((dialog, key));
        }
        let threshold = if days <= 3 {
            3
        } else if days <= 7 {
            7
        } else {
            return None;
        };
        let end = claims.period_end.unwrap_or_default() * 1000;
        let key = unseen(format!(
            "trial_payment_reminder_seen:{user}:{end}:{threshold}"
        ))?;
        return Some((Dialog::Reminder { days }, key));
    }
    if claims.trial_used_up() {
        return ended();
    }
    None
}

/// Whether an open dialog no longer fits the plan: a trial dialog once the trial is over, e.g.
/// after buying, and a used-up or no-trial dialog once a plan, a team seat or fresh hours arrive.
fn outlived(open: &Dialog, claims: Option<&account::Claims>, now: i64) -> bool {
    let in_trial = claims.is_some_and(|claims| claims.trial_days_left(now).is_some());
    match open {
        Dialog::Started { .. } | Dialog::Small | Dialog::Reminder { .. } => !in_trial,
        Dialog::Ended | Dialog::NoTrial(_) => claims.is_some_and(|claims| {
            claims.paid() || claims.team_id.is_some() || claims.has(account::TRANSCRIPTION)
        }),
    }
}

pub struct TrialDialogs {
    runtime: RuntimeHandle,
    seen: Option<BTreeSet<String>>,
    open: Option<Dialog>,
    _account: gpui::Subscription,
}

impl TrialDialogs {
    pub fn new(runtime: RuntimeHandle, cx: &mut Context<Self>) -> Self {
        let account = cx.observe_global::<Account>(|this, cx| this.evaluate(cx));
        let this = Self {
            runtime: runtime.clone(),
            seen: None,
            open: None,
            _account: account,
        };
        cx.spawn(async move |this, cx| {
            // Before the runtime is ready, reads fail as busy and every dialog would show again.
            if !crate::runtime_bridge::ready(&runtime).await {
                return;
            }
            let stored = super::local::data::setting_value(&runtime, SEEN_KEY.into()).await;
            let seen = stored
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<BTreeSet<String>>(value).ok())
                .unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.seen = Some(seen);
                this.evaluate(cx);
            });
        })
        .detach();
        this
    }

    fn evaluate(&mut self, cx: &mut Context<Self>) {
        let Some(seen) = &mut self.seen else {
            return;
        };
        if let Some(open) = &self.open {
            if !outlived(open, account::current(cx).claims.as_ref(), account::now()) {
                return;
            }
            // The next dialog, if any, takes its place.
            self.open = None;
            cx.notify();
        }
        let Some((dialog, key)) = next(&account::current(cx), account::now(), seen) else {
            return;
        };
        seen.insert(key);
        let stored = json!(seen).to_string();
        match &dialog {
            Dialog::Reminder { days } => {
                crate::telemetry::track(
                    "trial_payment_reminder_shown",
                    &[
                        ("days_remaining", json!(days)),
                        ("reminder_threshold", json!(if *days <= 3 { 3 } else { 7 })),
                    ],
                );
            }
            Dialog::Ended => {
                crate::telemetry::track(
                    "paywall_viewed",
                    &[
                        ("entry_point", json!("trial_ended_dialog")),
                        ("feature", json!("hosted_plan")),
                    ],
                );
            }
            Dialog::Started { .. } | Dialog::Small | Dialog::NoTrial(_) => {}
        }
        self.open = Some(dialog);
        let write = self.runtime.submit(move |services| async move {
            services
                .executor
                .execute(
                    "INSERT INTO app_settings (id, value_json, updated_at) VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) ON CONFLICT(id) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at".into(),
                    vec![json!(SEEN_KEY), json!(stored)],
                )
                .await
                .map(|_| ())
                .map_err(|error| ServiceError::Failed(error.to_string().into()))
        });
        cx.background_executor()
            .spawn(async move {
                if let Ok(reply) = write
                    && let Err(error) = reply.receive().await
                {
                    tracing::warn!(%error, "trial dialog state was not saved");
                }
            })
            .detach();
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        cx.notify();
        self.evaluate(cx);
    }

    /// Opens checkout in the browser. A trial has no subscription for the portal to show.
    fn choose_plan(&mut self, cx: &mut Context<Self>) {
        account::open_checkout(cx);
        self.close(cx);
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        match choice {
            Choice::AddWorkEmail => account::grow_trial(cx),
            Choice::SeePlans => {
                if self.open == Some(Dialog::Ended) {
                    crate::telemetry::track("upgrade_clicked", &[("source", json!("trial_ended"))]);
                }
                account::open_checkout(cx)
            }
            Choice::OnDevice => cx.emit(super::OpenWorkspaceSection("transcription")),
            Choice::OwnKey => cx.emit(super::OpenWorkspaceSection("intelligence")),
            Choice::KeepGoing => {}
        }
        self.close(cx);
    }

    /// Onboarding already says what the trial is, so its dialog is dropped there.
    pub fn skip_started(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.open,
            Some(Dialog::Started { .. } | Dialog::Small | Dialog::NoTrial(_))
        ) {
            self.close(cx);
        }
    }
}

impl gpui::EventEmitter<super::OpenWorkspaceSection> for TrialDialogs {}

fn button(
    id: &'static str,
    label: crate::i18n::LocalizedText,
    primary: bool,
    colors: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id)
        .a11y_button(label.text)
        .a11y_language(label.locale)
        .h(px(32.))
        .px_4()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::CONTROL)
        .text_xs()
        .font_weight(crate::ui::theme::MEDIUM)
        .cursor_pointer()
        .child(label.text);
    if primary {
        let hover = colors.primary_hover;
        base.bg(colors.primary)
            .text_color(colors.primary_foreground)
            .hover(move |style| style.bg(hover))
    } else {
        let hover = colors.background.opacity(0.8);
        base.border_1()
            .border_color(colors.border.opacity(0.7))
            .bg(colors.background.opacity(0.5))
            .hover(move |style| style.bg(hover))
    }
}

/// The trial dialog's icon: the brand mark on a quiet tile, dimmed once the trial ended.
fn icon(started: bool, colors: &Theme) -> impl IntoElement {
    div()
        .size(px(56.))
        .rounded(radius::XL)
        .flex()
        .items_center()
        .justify_center()
        .bg(colors.muted)
        .border_1()
        .border_color(colors.border)
        .child(
            gpui::svg()
                .path("product/TakeawayMark.svg")
                .size(px(28.))
                .text_color(if started {
                    colors.primary
                } else {
                    colors.muted_foreground
                }),
        )
}

impl Render for TrialDialogs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.open.clone() else {
            return div().into_any_element();
        };
        let colors = theme(window);
        let (started, (title, title_locale), description) = match &dialog {
            Dialog::Started { days } => {
                let heading = crate::i18n::t_resolved("Your trial just started", cx);
                let desc = format!(
                    "{}. {}",
                    until_line(*days, cx),
                    crate::i18n::t(
                        "Choose a plan before your trial ends to keep transcripts and notes.",
                        cx
                    )
                );
                (true, (heading.text.to_owned(), heading.locale), desc)
            }
            Dialog::Reminder { days } => {
                let title = if *days == 1 {
                    let heading = crate::i18n::t_resolved("Your trial ends in 1 day", cx);
                    (heading.text.to_owned(), heading.locale)
                } else {
                    let days_str = days.to_string();
                    crate::i18n::tf_resolved(
                        "Your trial ends in {daysRemaining} days",
                        &[("daysRemaining", &days_str)],
                        cx,
                    )
                };
                let desc = crate::i18n::t(
                    "Choose a plan before your trial ends to keep transcripts and notes.",
                    cx,
                )
                .to_owned();
                (true, title, desc)
            }
            screen => {
                let (title, line, _) = tier_screen(screen).unwrap_or_default();
                let heading = crate::i18n::t_resolved(title, cx);
                (
                    *screen == Dialog::Small,
                    (heading.text.to_owned(), heading.locale),
                    crate::i18n::t(line, cx).to_owned(),
                )
            }
        };
        let footer = match dialog {
            Dialog::Started { .. } => div().child(
                button(
                    "trial-got-it",
                    crate::i18n::t_resolved("Got it", cx),
                    true,
                    &colors,
                )
                .w_full()
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            ),
            Dialog::Reminder { days } => {
                let threshold = if days <= 3 { 3 } else { 7 };
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_2()
                    .child(
                        button(
                            "trial-not-now",
                            crate::i18n::t_resolved("Not now", cx),
                            false,
                            &colors,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        button(
                            "trial-choose-plan",
                            crate::i18n::t_resolved("Choose a plan", cx),
                            true,
                            &colors,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            crate::telemetry::track(
                                "trial_payment_method_clicked",
                                &[
                                    ("days_remaining", json!(days)),
                                    ("reminder_threshold", json!(threshold)),
                                ],
                            );
                            this.choose_plan(cx)
                        })),
                    )
            }
            screen => {
                let (_, _, choices) = tier_screen(&screen).unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(choices.iter().enumerate().map(|(index, &choice)| {
                        button(
                            choice.id(),
                            crate::i18n::t_resolved(choice.label(), cx),
                            index == 0,
                            &colors,
                        )
                        .w_full()
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(choice, cx)))
                    }))
                    .when(screen == Dialog::Small, |footer| {
                        footer.child(
                            div()
                                .pt_1()
                                .text_center()
                                .text_xs()
                                .text_color(colors.muted_foreground)
                                .child(crate::i18n::t(
                                    "On-device and your own key are always free.",
                                    cx,
                                )),
                        )
                    })
            }
        };
        let size = window.viewport_size();
        gpui::deferred(
            gpui::anchored()
                .position(gpui::point(px(0.), px(0.)))
                .child(
                    div()
                        .id("trial-dialog-backdrop")
                        // Deferred layers don't inherit the window's font.
                        .font_family(crate::ui::theme::system_font(cx))
                        .w(size.width)
                        .h(size.height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::black().opacity(0.4))
                        .occlude()
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                        .child(
                            div()
                                .id("trial-dialog")
                                .a11y_dialog_language(title.clone(), title_locale)
                                .aria_description(description.clone())
                                .w(px(320.))
                                .p_5()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .rounded(radius::XL)
                                .border_1()
                                .border_color(colors.border.opacity(0.45))
                                .bg(colors.card)
                                .text_color(colors.foreground)
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap_2()
                                        .text_center()
                                        .text_size(px(13.))
                                        .child(icon(started, &colors))
                                        .child(
                                            div()
                                                .line_height(px(20.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(SharedString::from(title)),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .line_height(px(17.7))
                                                .child(SharedString::from(description)),
                                        ),
                                )
                                .child(footer),
                        ),
                ),
        )
        .with_priority(2)
        .into_any_element()
    }
}

/// A running trial in one line: its end date and the days left, or that it ends today. The
/// date comes from the account's period end; `days` (rounded up) stands in while that loads.
pub fn until_line(days: i64, cx: &gpui::App) -> String {
    let now = account::now();
    let end = account::current(cx)
        .claims
        .and_then(|claims| claims.period_end)
        .filter(|end| *end > now)
        .unwrap_or(now + days * 86_400);
    until_line_for(crate::i18n::current_locale(cx), end, now)
}

/// "Trial ends Dec 28", or that it ends today. Billing and the sidebar give this once, under
/// the hours left, instead of counting days.
pub fn ends_line_for(locale: &str, end: i64, now: i64) -> String {
    use chrono::TimeZone;
    let day = |at: i64| chrono::Local.timestamp_opt(at, 0).single();
    match (day(end), day(now)) {
        (Some(end), Some(now)) if end.date_naive() == now.date_naive() => {
            crate::i18n::t_for(locale, "Trial ends today").into_owned()
        }
        (end, _) => crate::i18n::tf_for(
            locale,
            "Trial ends {endsOn}",
            &[(
                "endsOn",
                &end.map(|at| at.format("%b %-d").to_string())
                    .unwrap_or_default(),
            )],
        ),
    }
}

fn until_line_for(locale: &str, end: i64, now: i64) -> String {
    use chrono::TimeZone;
    let date = |at: i64| {
        chrono::Local
            .timestamp_opt(at, 0)
            .single()
            .map(|at| at.date_naive())
    };
    if date(end) == date(now) {
        return crate::i18n::t_for(locale, "Free trial ends today").into_owned();
    }
    let ends_on = chrono::Local
        .timestamp_opt(end, 0)
        .single()
        .map(|at| at.format("%b %-d").to_string())
        .unwrap_or_default();
    let days = ((end - now + 86_399) / 86_400).to_string();
    let msgid = if days == "1" {
        "Free trial until {endsOn}, 1 day left"
    } else {
        "Free trial until {endsOn}, {days} days left"
    };
    crate::i18n::tf_for(locale, msgid, &[("endsOn", &ends_on), ("days", &days)])
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::product::account::{Claims, User};

    fn account(claims: Claims) -> Account {
        Account {
            user: Some(User {
                id: "user".into(),
                email: None,
                created_at: None,
            }),
            claims: Some(claims),
            stored_sign_in: true,
        }
    }

    #[test]
    fn trial_dialogs_show_once_in_order() {
        let now = 1_000_000;
        let trialing = |days: i64| Claims {
            status: "trialing".into(),
            period_end: Some(now + days * 86_400 - 60),
            ..Claims::default()
        };
        let mut seen = BTreeSet::new();
        let (dialog, key) = next(&account(trialing(14)), now, &seen).unwrap();
        assert_eq!(dialog, Dialog::Started { days: 14 });
        seen.insert(key);
        assert_eq!(next(&account(trialing(14)), now, &seen), None);
        let (dialog, key) = next(&account(trialing(5)), now, &seen).unwrap();
        assert_eq!(dialog, Dialog::Reminder { days: 5 });
        seen.insert(key);
        assert_eq!(next(&account(trialing(5)), now, &seen), None);
        assert!(matches!(
            next(&account(trialing(2)), now, &seen),
            Some((Dialog::Reminder { days: 2 }, _))
        ));
        let ended = Claims {
            status: "trialing".into(),
            period_end: Some(now - 60),
            ..Claims::default()
        };
        assert!(matches!(
            next(&account(ended), now, &seen),
            Some((Dialog::Ended, _))
        ));
    }

    #[test]
    fn each_trial_tier_gets_its_screen_and_buttons() {
        use crate::product::account::{LANGUAGE, NO_PLAN, TRANSCRIPTION, TrialTier};
        let now = 1_000_000;
        let tier = |tier: &str, why: Option<&str>| {
            Some(TrialTier {
                tier: tier.into(),
                grow_url: Some("https://account.example/account/work-email?app=takeaway".into()),
                why: why.map(Into::into),
            })
        };
        let trialing = |tier, hours: f64| Claims {
            plan: "trial".into(),
            status: "trialing".into(),
            period_end: Some(now + 14 * 86_400 - 60),
            remaining: [
                (TRANSCRIPTION.to_owned(), hours),
                (LANGUAGE.to_owned(), 1000.),
            ]
            .into(),
            tier,
            ..Claims::default()
        };
        let refused = |why| Claims {
            plan: NO_PLAN.into(),
            status: "none".into(),
            trial_available: Some(false),
            tier: tier("none", Some(why)),
            ..Claims::default()
        };
        let none = BTreeSet::new();
        let shown = |claims: Claims| next(&account(claims), now, &none).map(|(dialog, _)| dialog);
        assert_eq!(
            shown(trialing(tier("small", None), 18000.)),
            Some(Dialog::Small)
        );
        assert_eq!(
            shown(trialing(tier("full", None), 108000.)),
            Some(Dialog::Started { days: 14 })
        );
        assert_eq!(
            shown(refused("disposable")),
            Some(Dialog::NoTrial(NoTrial::Disposable))
        );
        assert_eq!(shown(refused("used")), Some(Dialog::NoTrial(NoTrial::Used)));
        // The small trial's hours are gone with days and AI left.
        assert_eq!(
            shown(trialing(tier("small", None), 0.)),
            Some(Dialog::Ended)
        );
        // A trial that ran out: no tier, no plan, no new trial.
        let ran_out = Claims {
            plan: NO_PLAN.into(),
            trial_available: Some(false),
            ..Claims::default()
        };
        assert_eq!(shown(ran_out), Some(Dialog::Ended));

        use Choice::*;
        let screen = |dialog: Dialog| tier_screen(&dialog).unwrap();
        assert_eq!(
            screen(Dialog::Small),
            (
                "You're in",
                "Five free hours are ready. Add a work or school email and get thirty.",
                &[AddWorkEmail, KeepGoing][..]
            )
        );
        let line = "Your account works. Use on-device or your own key, or pick a plan.";
        assert_eq!(
            screen(Dialog::NoTrial(NoTrial::Disposable)),
            (
                "This email can't start a hosted trial",
                line,
                &[OnDevice, OwnKey, SeePlans][..]
            )
        );
        assert_eq!(
            screen(Dialog::NoTrial(NoTrial::Used)),
            (
                "This Mac or email already had a free trial",
                line,
                &[OnDevice, OwnKey, SeePlans][..]
            )
        );
        assert_eq!(
            screen(Dialog::Ended),
            (
                "Your free hours are used up",
                "Add a work or school email for more. Or pick a plan.",
                &[AddWorkEmail, SeePlans, OnDevice, OwnKey][..]
            )
        );
        assert_eq!(
            [AddWorkEmail, KeepGoing, SeePlans, OnDevice, OwnKey].map(Choice::label),
            [
                "Add work or school email",
                "Keep going",
                "See plans",
                "Use on-device",
                "Use your own key"
            ]
        );
        for dialog in [
            Dialog::Small,
            Dialog::NoTrial(NoTrial::Used),
            Dialog::NoTrial(NoTrial::Disposable),
            Dialog::Ended,
        ] {
            let (title, line, _) = screen(dialog);
            for words in [title, line] {
                assert!(!words.contains(':'), "{words}");
                for banned in ["unlimited", "no account", "without an account", "daily"] {
                    assert!(!words.to_lowercase().contains(banned), "{words}");
                }
            }
        }
    }

    /// Created before the runtime was ready, the dialogs read their seen state as busy and showed
    /// an already seen dialog again: in a channel run the runtime waits for the channel's locks.
    #[gpui::test]
    fn a_seen_dialog_stays_seen_when_created_before_the_runtime_is_ready(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::time::Duration;

        use desktop_runtime::{Profile, Startup};
        use futures::executor::block_on;

        cx.executor().allow_parking();
        let directory = tempfile::tempdir().unwrap();
        let profile = || Profile {
            database: directory.path().join("app.db"),
        };
        let (previous, ready) = RuntimeHandle::start(profile()).unwrap();
        block_on(ready.receive()).unwrap();
        let seen = json!(["trial_started_seen:user"]).to_string();
        let saved = previous
            .submit(move |services| async move {
                services
                    .executor
                    .execute(
                        "INSERT INTO app_settings (id, value_json) VALUES (?1, ?2)".into(),
                        vec![json!(SEEN_KEY), json!(seen)],
                    )
                    .await
                    .map(|_| ())
                    .map_err(|error| ServiceError::Failed(error.to_string().into()))
            })
            .unwrap();
        block_on(saved.receive()).unwrap();
        // The previous process still holds the profile, so this runtime is starting.
        let startup = Startup {
            lock_wait: Duration::from_secs(30),
            ..Startup::default()
        };
        let (runtime, ready) = RuntimeHandle::start_with(profile(), startup).unwrap();
        let trialing = Claims {
            status: "trialing".into(),
            // Five days left: the 7-day reminder is due, the started dialog was seen.
            period_end: Some(account::now() + 5 * 86_400),
            ..Claims::default()
        };
        cx.update(|cx| cx.set_global(account(trialing)));
        let dialogs = cx.new(|cx| TrialDialogs::new(runtime.clone(), cx));
        cx.run_until_parked();

        block_on(previous.shutdown()).unwrap();
        block_on(ready.receive()).unwrap();
        for _ in 0..2000 {
            cx.run_until_parked();
            if dialogs.read_with(cx, |dialogs, _| dialogs.open.is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            dialogs.read_with(cx, |dialogs, _| dialogs.open.clone()),
            Some(Dialog::Reminder { days: 5 })
        );
        drop(dialogs);
        block_on(runtime.shutdown()).unwrap();
    }

    #[test]
    fn a_used_up_dialog_closes_once_there_are_hours_again() {
        let now = 1_000_000;
        let hours = [(account::TRANSCRIPTION.to_owned(), 3_600.)].into();
        let used_up = Claims {
            plan: "trial".into(),
            status: "trialing".into(),
            period_end: Some(now + 86_400),
            ..Claims::default()
        };
        let trial = Claims {
            remaining: hours,
            ..used_up.clone()
        };
        let paid = Claims {
            plan: "light".into(),
            status: "active".into(),
            ..Claims::default()
        };
        assert!(!outlived(&Dialog::Ended, Some(&used_up), now));
        assert!(outlived(&Dialog::Ended, Some(&trial), now));
        assert!(outlived(&Dialog::Ended, Some(&paid), now));
        let seat = Claims {
            plan: "teams".into(),
            status: "active".into(),
            team_id: Some("team".into()),
            ..Claims::default()
        };
        assert!(outlived(&Dialog::NoTrial(NoTrial::Used), Some(&seat), now));
        assert!(!outlived(&Dialog::Ended, None, now));
        assert!(!outlived(&Dialog::Small, Some(&trial), now));
        assert!(outlived(&Dialog::Small, Some(&paid), now));
    }

    #[test]
    fn until_line_counts_down_to_today() {
        use chrono::TimeZone;
        let noon = chrono::Local
            .with_ymd_and_hms(2026, 12, 13, 12, 0, 0)
            .unwrap()
            .timestamp();
        let day = 86_400;
        assert_eq!(
            until_line_for("en", noon + 11 * day, noon),
            "Free trial until Dec 24, 11 days left"
        );
        assert_eq!(
            until_line_for("en", noon + day, noon),
            "Free trial until Dec 14, 1 day left"
        );
        assert_eq!(
            until_line_for("en", noon + 3600, noon),
            "Free trial ends today"
        );
        assert_eq!(
            ends_line_for("en", noon + 15 * day, noon),
            "Trial ends Dec 28"
        );
        assert_eq!(ends_line_for("en", noon + 3600, noon), "Trial ends today");
    }
}
