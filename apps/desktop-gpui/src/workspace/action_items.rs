//! Action items inbox: follow-ups mirrored from notes and summaries into `action_items`,
//! grouped across meetings with edit, status, assignee and a path back to the source note.

use desktop_runtime::{CancellationToken, RuntimeHandle, ServiceError, SessionId};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, Render, SharedString, Subscription, Window, div,
    prelude::*, px, svg,
};
use serde_json::{Value, json};

use crate::editor::tasks::InboxEdit;
use crate::meeting::model::failure;
use crate::product::controls;
use crate::ui::a11y::Accessible;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::theme::{Theme, radius, theme};

pub enum ActionItemsEvent {
    OpenSession(SessionId),
}

impl EventEmitter<ActionItemsEvent> for ActionItemsView {}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    id: String,
    session_id: String,
    title: String,
    text: String,
    status: String,
    assignee_human_id: String,
    assignee_name: String,
    meeting_title: String,
}

impl Item {
    fn from_row(row: &Value) -> Option<Self> {
        let text = |key: &str| row[key].as_str().unwrap_or_default().trim().to_owned();
        let id = text("id");
        if id.is_empty() {
            return None;
        }
        let title = text("meeting_title");
        Some(Self {
            id,
            session_id: text("resolved_session"),
            title: text("title"),
            text: text("text"),
            status: text("status"),
            assignee_human_id: text("assignee_human_id"),
            assignee_name: text("assignee_name"),
            meeting_title: title,
        })
    }

    fn done(&self) -> bool {
        matches!(self.status.as_str(), "done" | "completed")
    }
}

#[derive(Clone, Debug, PartialEq)]
struct AssigneeOption {
    id: String,
    name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Open,
    Done,
    All,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Done => "Done",
            Self::All => "All",
        }
    }

    fn accepts(self, item: &Item) -> bool {
        match self {
            Self::Open => !item.done(),
            Self::Done => item.done(),
            Self::All => true,
        }
    }
}

const ITEMS_SQL: &str = "SELECT a.id, a.session_id, a.source_type, a.source_id, a.text, a.status, a.assignee_human_id, COALESCE(h.name, '') AS assignee_name, a.due_at, a.updated_at, COALESCE(s.title, '') AS meeting_title, COALESCE(s.title, '') AS title, COALESCE(s.started_at, s.created_at, '') AS meeting_at, s.id AS resolved_session FROM action_items a LEFT JOIN session_documents sd ON a.source_type = 'enhanced_note' AND sd.id = a.source_id AND sd.deleted_at IS NULL JOIN sessions s ON s.id = COALESCE(CASE WHEN a.source_type = 'session_raw_note' THEN a.source_id END, CASE WHEN a.source_type = 'enhanced_note' THEN sd.session_id END, NULLIF(a.session_id, ''), NULLIF(a.source_id, '')) AND s.deleted_at IS NULL LEFT JOIN humans h ON h.id = a.assignee_human_id AND h.deleted_at IS NULL WHERE a.deleted_at IS NULL AND (s.locked = 0 OR s.id IN (SELECT value FROM json_each(?1))) ORDER BY CASE WHEN a.status IN ('done', 'completed') THEN 1 ELSE 0 END, a.updated_at DESC, a.id LIMIT 500";

const ASSIGNEES_SQL: &str = "SELECT DISTINCT h.id AS id, h.name AS name FROM humans h JOIN session_participants p ON p.human_id = h.id AND p.session_id = ?1 AND p.deleted_at IS NULL AND p.source <> 'excluded' WHERE h.deleted_at IS NULL AND TRIM(h.name) <> '' ORDER BY h.name COLLATE NOCASE LIMIT 50";

pub struct ActionItemsView {
    runtime: RuntimeHandle,
    items: Vec<Item>,
    filter: Filter,
    selected: Option<String>,
    draft: Entity<TextInput>,
    draft_for: Option<String>,
    assignees: Vec<AssigneeOption>,
    assignees_for: Option<String>,
    loading: bool,
    saving: bool,
    error: String,
    cancel: CancellationToken,
    _subscription: Subscription,
}

impl ActionItemsView {
    pub fn new(runtime: RuntimeHandle, cx: &mut Context<Self>) -> Self {
        let draft =
            cx.new(|cx| TextInput::new(crate::i18n::t("Edit action item", cx), cx).inline());
        let subscription = cx.subscribe(&draft, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Submitted => this.save_text(cx),
            _ => cx.notify(),
        });
        Self {
            runtime,
            items: Vec::new(),
            filter: Filter::Open,
            selected: None,
            draft,
            draft_for: None,
            assignees: Vec::new(),
            assignees_for: None,
            loading: false,
            saving: false,
            error: String::new(),
            cancel: CancellationToken::new(),
            _subscription: subscription,
        }
    }

    pub fn activate(&mut self, cx: &mut Context<Self>) {
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        self.load(cx);
    }

    pub fn suspend(&mut self) {
        self.cancel.cancel();
        self.loading = false;
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let cancel = self.cancel.clone();
        self.loading = true;
        self.error.clear();
        let reply = self.runtime.read(cancel.clone(), |services| async move {
            let rows = services
                .executor
                .execute(ITEMS_SQL.into(), vec![crate::meeting::access::param()])
                .await
                .map_err(failure)?;
            Ok(rows
                .iter()
                .filter_map(Item::from_row)
                .collect::<Vec<Item>>())
        });
        cx.spawn(async move |this, cx| {
            let result = match reply {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                if cancel.is_cancelled() {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(items) => {
                        this.items = items;
                        this.sync_selection(cx);
                    }
                    Err(error) => this.error = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        match self.items.iter().find(|item| item.id == selected).cloned() {
            Some(item) => {
                if self.draft_for.as_deref() != Some(item.id.as_str()) {
                    self.draft_for = Some(item.id.clone());
                    self.draft
                        .update(cx, |input, cx| input.set_text(item.text.clone(), cx));
                    self.load_assignees(item.session_id.clone(), cx);
                }
            }
            None => {
                self.selected = None;
                self.draft_for = None;
                self.assignees.clear();
                self.assignees_for = None;
            }
        }
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        self.selected = Some(id.clone());
        self.draft_for = Some(id);
        self.draft
            .update(cx, |input, cx| input.set_text(item.text.clone(), cx));
        self.load_assignees(item.session_id, cx);
        cx.notify();
    }

    fn load_assignees(&mut self, session_id: String, cx: &mut Context<Self>) {
        if self.assignees_for.as_deref() == Some(session_id.as_str()) {
            return;
        }
        self.assignees_for = Some(session_id.clone());
        self.assignees.clear();
        let reply = self
            .runtime
            .read(CancellationToken::new(), move |services| async move {
                let rows = services
                    .executor
                    .execute(ASSIGNEES_SQL.into(), vec![json!(session_id)])
                    .await
                    .map_err(failure)?;
                Ok(rows
                    .iter()
                    .filter_map(|row| {
                        let id = row["id"].as_str()?.trim();
                        let name = row["name"].as_str()?.trim();
                        (!id.is_empty() && !name.is_empty()).then(|| AssigneeOption {
                            id: id.to_owned(),
                            name: name.to_owned(),
                        })
                    })
                    .collect::<Vec<AssigneeOption>>())
            });
        cx.spawn(async move |this, cx| {
            let result = match reply {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                if let Ok(mut options) = result {
                    if let Some(item) = this
                        .selected
                        .as_ref()
                        .and_then(|id| this.items.iter().find(|item| &item.id == id))
                        && !item.assignee_human_id.is_empty()
                        && !options
                            .iter()
                            .any(|option| option.id == item.assignee_human_id)
                    {
                        options.push(AssigneeOption {
                            id: item.assignee_human_id.clone(),
                            name: if item.assignee_name.is_empty() {
                                "Assigned".to_owned()
                            } else {
                                item.assignee_name.clone()
                            },
                        });
                    }
                    this.assignees = options;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_edit(&mut self, id: String, edit: InboxEdit, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.error.clear();
        cx.notify();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = crate::editor::tasks::apply_inbox_edit(&runtime, id, edit).await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => this.load(cx),
                    Err(error) => {
                        this.error = if matches!(error, ServiceError::Conflict) {
                            "The source note changed while you were editing. Try again or edit it from the note.".into()
                        } else {
                            error.to_string()
                        };
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn save_text(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let text = self.draft.read(cx).buffer.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(item) = self.items.iter().find(|item| item.id == id) else {
            return;
        };
        if item.text == text {
            return;
        }
        self.apply_edit(id, InboxEdit::Text(text), cx);
    }

    fn toggle_done(&mut self, id: String, done: bool, cx: &mut Context<Self>) {
        self.apply_edit(id, InboxEdit::Done(done), cx);
    }

    fn assign(&mut self, id: String, assignee: String, cx: &mut Context<Self>) {
        self.apply_edit(id, InboxEdit::Assignee(assignee), cx);
    }

    fn action_button(
        id: SharedString,
        label: impl Into<SharedString>,
        primary: bool,
        enabled: bool,
        colors: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let label = label.into();
        div()
            .id(id)
            .a11y_button(label.clone())
            .a11y_disabled(!enabled)
            .h(px(28.))
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius::CONTROL)
            .text_xs()
            .line_height(px(16.))
            .font_weight(crate::ui::theme::MEDIUM)
            .when(enabled, |button| button.cursor_pointer())
            .when(!enabled, |button| button.opacity(0.55))
            .when(primary, |button| {
                button
                    .bg(colors.primary)
                    .text_color(colors.primary_foreground)
                    .when(enabled, |button| {
                        button.hover(|style| style.bg(colors.primary.opacity(0.9)))
                    })
            })
            .when(!primary, |button| {
                button
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.background)
                    .text_color(colors.foreground)
                    .when(enabled, |button| {
                        button.hover(|style| style.bg(colors.accent))
                    })
            })
            .child(label)
    }

    fn header(&self, colors: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let title = controls::page_title(crate::i18n::t("Action items", cx));
        let subtitle = crate::i18n::t_resolved(
            "Follow-ups from your notes and summaries. Edit, assign, or check one off; open the meeting to see its source.",
            cx,
        );
        let filter_button = |filter: Filter, cx: &mut Context<Self>| {
            let label = crate::i18n::t_resolved(filter.label(), cx);
            let selected = self.filter == filter;
            div()
                .id(SharedString::from(format!(
                    "action-items-filter-{}",
                    filter.label().to_lowercase()
                )))
                .a11y_pressed(label.text, selected)
                .a11y_language(label.locale)
                .h(px(28.))
                .px_3()
                .rounded(radius::CONTROL)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_xs()
                .line_height(px(16.))
                .font_weight(crate::ui::theme::MEDIUM)
                .when(selected, |button| {
                    button
                        .bg(colors.primary.opacity(0.12))
                        .text_color(colors.foreground)
                })
                .when(!selected, |button| {
                    button
                        .text_color(colors.muted_foreground)
                        .hover(|style| style.bg(colors.accent))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.filter = filter;
                    cx.notify();
                }))
                .child(label.text)
        };
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .child(
                div().flex().flex_col().gap_1().child(title).child(
                    div()
                        .id("action-items-subtitle")
                        .a11y_text(subtitle.text)
                        .a11y_language(subtitle.locale)
                        .text_sm()
                        .line_height(px(20.))
                        .text_color(colors.muted_foreground)
                        .child(subtitle.text),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .child(filter_button(Filter::Open, cx))
                    .child(filter_button(Filter::Done, cx))
                    .child(filter_button(Filter::All, cx)),
            )
    }

    fn row(&self, item: &Item, colors: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.as_deref() == Some(item.id.as_str());
        let done = item.done();
        let label = crate::i18n::t_resolved(
            if done {
                "Mark as not done"
            } else {
                "Mark as done"
            },
            cx,
        );
        let meeting = if item.meeting_title.trim().is_empty() {
            crate::i18n::t("Untitled note", cx).to_owned()
        } else {
            item.meeting_title.clone()
        };
        let assignee = if item.assignee_name.trim().is_empty() {
            crate::i18n::t("Unassigned", cx).to_owned()
        } else {
            item.assignee_name.clone()
        };
        let meta = format!("{meeting} · {assignee}");
        let id = item.id.clone();
        let toggle_id = id.clone();
        div()
            .id(SharedString::from(format!("action-item-row-{id}")))
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .rounded(radius::LG)
            .border_1()
            .border_color(if selected {
                colors.primary.opacity(0.5)
            } else {
                colors.border
            })
            .bg(if selected {
                colors.card
            } else {
                colors.background
            })
            .child(
                div()
                    .id(SharedString::from(format!("action-item-toggle-{id}")))
                    .a11y_button(label.text)
                    .a11y_language(label.locale)
                    .size(px(20.))
                    .flex_none()
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if done { colors.primary } else { colors.input })
                    .when(done, |box_| box_.bg(colors.primary))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_done(toggle_id.clone(), !done, cx)
                    }))
                    .when(done, |box_| {
                        box_.child(
                            svg()
                                .path("product/CheckIcon.svg")
                                .size(px(12.))
                                .text_color(colors.primary_foreground),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("action-item-open-{id}")))
                    .a11y_button(item.text.clone())
                    .aria_description(meta.clone())
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(20.))
                            .font_weight(crate::ui::theme::MEDIUM)
                            .text_color(if done {
                                colors.muted_foreground
                            } else {
                                colors.foreground
                            })
                            .when(done, |text| text.line_through())
                            .child(if item.text.trim().is_empty() {
                                SharedString::from(crate::i18n::t("Untitled action item", cx))
                            } else {
                                SharedString::from(item.text.clone())
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(16.))
                            .text_color(colors.muted_foreground)
                            .child(SharedString::from(meta)),
                    ),
            )
            .into_any_element()
    }

    fn detail(&self, item: &Item, colors: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let done = item.done();
        let save = crate::i18n::t_resolved("Save", cx);
        let toggle = crate::i18n::t_resolved(if done { "Mark as open" } else { "Mark done" }, cx);
        let open = crate::i18n::t_resolved("Open meeting", cx);
        let assignee_heading = crate::i18n::t_resolved("Assignee", cx);
        let source_heading = crate::i18n::t_resolved("Source", cx);
        let unassigned = crate::i18n::t_resolved("Unassigned", cx);
        let meeting = if item.meeting_title.trim().is_empty() {
            crate::i18n::t("Untitled note", cx).to_owned()
        } else {
            item.meeting_title.clone()
        };
        let id = item.id.clone();
        let selected_assignee = item.assignee_human_id.clone();
        let assignee_row = |option: AssigneeOption, cx: &mut Context<Self>| {
            let selected = selected_assignee == option.id;
            let id = item.id.clone();
            let value = option.id.clone();
            div()
                .id(SharedString::from(format!(
                    "action-item-assignee-{}-{}",
                    item.id, option.id
                )))
                .a11y_pressed(option.name.clone(), selected)
                .px_2()
                .py_1()
                .rounded(radius::CONTROL)
                .border_1()
                .border_color(if selected {
                    colors.primary
                } else {
                    colors.border
                })
                .when(selected, |pill| pill.bg(colors.primary.opacity(0.12)))
                .text_xs()
                .line_height(px(16.))
                .cursor_pointer()
                .hover(|style| style.bg(colors.accent))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.assign(id.clone(), value.clone(), cx)),
                )
                .child(SharedString::from(option.name))
        };
        let session_id = item.session_id.clone();
        div()
            .w(px(300.))
            .flex_none()
            .rounded(radius::LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.card)
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(20.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(crate::i18n::t("Edit follow-up", cx)),
                    )
                    .child(SharedString::from(if done { "Done" } else { "Open" })),
            )
            .child(
                div()
                    .w_full()
                    .min_h(px(64.))
                    .px_3()
                    .py_2()
                    .rounded(radius::CONTROL)
                    .border_1()
                    .border_color(colors.input)
                    .text_sm()
                    .child(self.draft.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Self::action_button(
                            SharedString::from("action-item-save"),
                            save.text,
                            true,
                            !self.saving,
                            colors,
                        )
                        .when(!self.saving, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.save_text(cx)))
                        }),
                    )
                    .child(
                        Self::action_button(
                            SharedString::from("action-item-toggle-status"),
                            toggle.text,
                            false,
                            !self.saving,
                            colors,
                        )
                        .when(!self.saving, |button| {
                            button.on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_done(id.clone(), !done, cx)
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(colors.border)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(16.))
                            .font_weight(crate::ui::theme::MEDIUM)
                            .text_color(colors.muted_foreground)
                            .child(assignee_heading.text),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .child(assignee_row(
                                AssigneeOption {
                                    id: String::new(),
                                    name: unassigned.text.to_string(),
                                },
                                cx,
                            ))
                            .children(
                                self.assignees
                                    .iter()
                                    .cloned()
                                    .map(|option| assignee_row(option, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(colors.border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .line_height(px(16.))
                            .font_weight(crate::ui::theme::MEDIUM)
                            .text_color(colors.muted_foreground)
                            .child(source_heading.text),
                    )
                    .child(
                        div()
                            .text_sm()
                            .line_height(px(20.))
                            .child(SharedString::from(meeting)),
                    )
                    .child(
                        Self::action_button(
                            SharedString::from("action-item-open-meeting"),
                            open.text,
                            false,
                            !session_id.is_empty(),
                            colors,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            if !session_id.is_empty() {
                                cx.emit(ActionItemsEvent::OpenSession(SessionId(
                                    session_id.clone().into(),
                                )));
                            }
                        })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ActionItemsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = theme(window);
        let visible: Vec<Item> = self
            .items
            .iter()
            .filter(|item| self.filter.accepts(item))
            .cloned()
            .collect();
        let selected = self
            .selected
            .as_ref()
            .and_then(|id| self.items.iter().find(|item| &item.id == id))
            .cloned();
        let list = if self.loading && self.items.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(colors.muted_foreground)
                .child(crate::i18n::t("Loading action items…", cx))
                .into_any_element()
        } else if visible.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .flex_col()
                .gap_1()
                .text_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(crate::ui::theme::MEDIUM)
                        .text_color(colors.foreground)
                        .child(crate::i18n::t("No action items yet", cx)),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(px(16.))
                        .text_color(colors.muted_foreground)
                        .child(crate::i18n::t(
                            "Follow-ups from your notes and summaries appear here.",
                            cx,
                        )),
                )
                .into_any_element()
        } else {
            div()
                .id("action-items-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .children(visible.iter().map(|item| self.row(item, &colors, cx)))
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_5()
            .px_6()
            .pt_5()
            .pb_6()
            .when(!self.error.is_empty(), |view| {
                view.child(
                    div()
                        .id("action-items-error")
                        .a11y_status(self.error.clone(), true)
                        .text_xs()
                        .text_color(colors.destructive)
                        .child(SharedString::from(self.error.clone())),
                )
            })
            .child(self.header(&colors, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_5()
                    .items_start()
                    .child(div().flex_1().min_w_0().h_full().flex().child(list))
                    .when_some(selected, |row, item| {
                        row.child(self.detail(&item, &colors, cx))
                    }),
            )
    }
}
