//! Settings › Connections. A service is listed here only once sending to it works.

use desktop_runtime::Result;
use futures::future::BoxFuture;
use gpui::{
    App, Context, Div, Entity, Render, SharedString, Stateful, Subscription, Window, div,
    prelude::*, px,
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::{
    connections::{self, Connected, Service},
    developers_view::Developers,
};
use crate::application_services::PlatformAccount;
use crate::i18n;
use crate::ui::a11y::Accessible;
use crate::{
    application::toasts,
    product::controls,
    ui::{
        input::{InputEvent, TextInput},
        theme::{Theme, radius, theme},
    },
};

/// Set in builds whose server has a Slack app. Without it, a pasted link is the one way in.
const ADD_TO_SLACK: bool = option_env!("TAKEAWAY_ADD_TO_SLACK").is_some();
const ZAPIER_HOW_TO: &str =
    "https://help.zapier.com/hc/en-us/articles/8496288690317-Trigger-Zap-workflows-from-webhooks";
const SERVICES: [Service; 2] = [Service::Slack, Service::Zapier];

pub struct ConnectionsView {
    /// The card whose link field is showing.
    adding: Option<Service>,
    /// One field for each of `SERVICES`.
    links: [Entity<TextInput>; 2],
    /// The last Save was refused: said under the field.
    refused: Option<String>,
    /// "Add to Slack" is waiting on the browser; dropping this stops it.
    waiting: Option<oneshot::Sender<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ConnectionsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let links = SERVICES.map(|service| {
            let placeholder = match service {
                Service::Slack => i18n::t("Paste your Slack channel link", cx),
                Service::Zapier => i18n::t("Paste your Zapier hook link", cx),
            };
            cx.new(|cx| TextInput::new(placeholder, cx).secret().inline())
        });
        let mut subscriptions = vec![cx.observe_global::<Connected>(|_, cx| cx.notify())];
        for link in &links {
            subscriptions.push(cx.subscribe(link, |this, _, event, cx| match event {
                InputEvent::Submitted => this.save(cx),
                InputEvent::Changed => {
                    this.refused = None;
                    cx.notify();
                }
                _ => {}
            }));
        }
        connections::refresh(cx);
        Self {
            adding: None,
            links,
            refused: None,
            waiting: None,
            _subscriptions: subscriptions,
        }
    }

    fn run(&mut self, work: BoxFuture<'static, Result<()>>, cx: &mut Context<Self>) {
        let Some(developers) = cx.try_global::<Developers>() else {
            return;
        };
        let runtime = developers.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime.service(move |_| work) {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.close_field(cx),
                    // The service's own words, which never carry the link.
                    Err(error) if this.adding.is_some() => this.refused = Some(error.to_string()),
                    Err(error) => toasts::error(error.to_string(), cx),
                }
                connections::refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn close_field(&mut self, cx: &mut Context<Self>) {
        self.adding = None;
        self.refused = None;
        for link in &self.links {
            link.update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.adding else {
            return;
        };
        let link = Zeroizing::new(self.links[service as usize].read(cx).buffer.text.clone());
        self.run(Box::pin(connections::connect(service, link)), cx);
    }

    fn add_to_slack(&mut self, cx: &mut Context<Self>) {
        let Some(account) = cx.try_global::<PlatformAccount>() else {
            return;
        };
        let (cancel, cancelled) = oneshot::channel();
        let work = account.add_to_slack(cancelled);
        self.waiting = Some(cancel);
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.waiting = None;
                if let Err(error) = result {
                    toasts::error(error.to_string(), cx);
                }
                connections::refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn button(
        &self,
        id: String,
        label: &'static str,
        colors: &Theme,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        controls::outline_button(
            SharedString::from(id),
            i18n::t(label, cx),
            true,
            colors,
            Some(Box::new(
                cx.listener(move |this, _, _, cx| action(this, cx)),
            )),
        )
    }

    fn card(&self, service: Service, colors: &Theme, cx: &mut Context<Self>) -> Div {
        let (name, how_to) = match service {
            Service::Slack => (
                "Slack",
                "https://docs.slack.dev/messaging/sending-messages-using-incoming-webhooks",
            ),
            Service::Zapier => ("Zapier", ZAPIER_HOW_TO),
        };
        let channel = match service {
            Service::Slack => Connected::channel(cx).map(str::to_owned),
            Service::Zapier => None,
        };
        let connected = Connected::has(service, cx);
        let waiting = service == Service::Slack && self.waiting.is_some();
        let adding = !connected && self.adding == Some(service);
        let can_add = offers_add(service, ADD_TO_SLACK, cx.has_global::<PlatformAccount>());
        let status = match (channel.as_deref(), service) {
            (Some(""), _) => i18n::t("Connected to your channel link", cx).to_owned(),
            (Some(channel), _) => format!("{} {channel}", i18n::t("Posting to", cx)),
            (None, Service::Zapier) if connected => {
                i18n::t("Connected to your hook link", cx).to_owned()
            }
            _ if waiting => i18n::t("Finish in your browser", cx).to_owned(),
            _ => i18n::t("Not connected", cx).to_owned(),
        };
        let paste = move |this: &mut Self, cx: &mut Context<Self>| {
            this.close_field(cx);
            this.adding = Some(service);
        };
        let id = |action: &str| format!("{name}-{action}");
        let actions = if connected {
            vec![self.button(
                id("disconnect"),
                "Disconnect",
                colors,
                move |this, cx| this.run(Box::pin(connections::disconnect(service)), cx),
                cx,
            )]
        } else if waiting {
            vec![self.button(
                id("stop"),
                "Cancel",
                colors,
                |this, cx| {
                    this.waiting = None;
                    cx.notify();
                },
                cx,
            )]
        } else if adding {
            vec![
                self.button(id("cancel"), "Cancel", colors, Self::close_field, cx),
                self.button(id("save"), "Save", colors, Self::save, cx),
            ]
        } else if can_add {
            vec![
                self.button(id("add"), "Add to Slack", colors, Self::add_to_slack, cx)
                    .bg(colors.primary)
                    .border_color(colors.primary)
                    .text_color(colors.primary_foreground)
                    .hover(|style| style.bg(colors.primary_hover)),
            ]
        } else {
            vec![self.button(id("connect"), "Connect", colors, paste, cx)]
        };
        div()
            .max_w(px(408.))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(radius::LG)
            .border_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .min_w_0()
                            .child(controls::section_title(name))
                            .child(controls::description(status, colors)),
                    )
                    .child(div().flex().flex_shrink_0().gap_2().children(actions)),
            )
            .when(adding, |card| card.child(self.field(service, how_to, colors, cx)))
            .when(can_add && !connected && !waiting && !adding, |card| {
                card.child(
                    div().flex().justify_end().child(
                        quiet("slack-paste", "Paste a link instead", colors, cx)
                            .on_click(cx.listener(move |this, _, _, cx| paste(this, cx))),
                    ),
                )
            })
            .when(channel.is_some_and(|name| !name.is_empty()), |card| {
                card.child(controls::description(
                    i18n::t(
                        "Disconnect forgets it on this Mac. To turn the link off, remove Takeaway in Slack.",
                        cx,
                    ),
                    colors,
                ))
            })
    }

    fn field(
        &self,
        service: Service,
        how_to: &'static str,
        colors: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .h(px(32.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(radius::CONTROL)
                    .border_1()
                    .border_color(if self.refused.is_some() {
                        colors.destructive
                    } else {
                        colors.input
                    })
                    .text_sm()
                    .overflow_hidden()
                    .child(div().w_full().child(self.links[service as usize].clone())),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.destructive)
                            .children(self.refused.clone()),
                    )
                    .child(
                        quiet("connection-how", "How to get the link", colors, cx)
                            .on_click(move |_, _, cx| cx.open_url(how_to)),
                    ),
            )
    }
}

/// "Add to Slack" needs a build with the switch and somewhere to sign in. Without either, the
/// card shows only the way to paste a link: never a button that can't work.
fn offers_add(service: Service, switched_on: bool, account: bool) -> bool {
    service == Service::Slack && switched_on && account
}

fn quiet(id: &'static str, label: &'static str, colors: &Theme, cx: &App) -> Stateful<Div> {
    let label = i18n::t(label, cx);
    div()
        .id(id)
        .a11y_button(label)
        .text_xs()
        .underline()
        .cursor_pointer()
        .text_color(colors.muted_foreground)
        .child(label)
}

impl Render for ConnectionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(controls::page_title(i18n::t("Connections", cx)))
            .child(controls::description(
                i18n::t(
                    "Send notes and next steps straight from your Mac. Nothing is sent until you press Send.",
                    cx,
                ),
                &colors,
            ))
            .children(SERVICES.map(|service| self.card(service, &colors, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_to_slack_is_never_a_dead_button() {
        assert!(offers_add(Service::Slack, true, true));
        assert!(!offers_add(Service::Slack, false, true));
        assert!(!offers_add(Service::Slack, true, false));
        assert!(!offers_add(Service::Zapier, true, true));
    }
}
