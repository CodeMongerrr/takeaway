//! The header's Record, Pause/Resume and Stop buttons, and how its tabs fit a narrow window.

use gpui::{Context, IntoElement, SharedString, Styled, div, prelude::*, px};

use super::{NoteTab, NoteView, SessionMode, icon, record_mark};
use crate::ui::a11y::Accessible;
use crate::ui::theme::{Theme, radius};

/// Only a summary's own title may shorten; the fixed tab words are never cut.
pub(super) fn fit_tab<E: Styled>(view: E, tab: &NoteTab) -> E {
    if matches!(tab, NoteTab::Summary(_)) {
        view.min_w_0()
    } else {
        view.flex_shrink_0()
    }
}

impl NoteView {
    /// The word a tab shows: a short one in a narrow header. Screen readers keep the full name.
    pub(super) fn tab_label(
        &self,
        tab: &NoteTab,
        full: SharedString,
        cx: &gpui::App,
    ) -> SharedString {
        let short = match tab {
            NoteTab::CleanCopy => "Clean",
            NoteTab::Transcript => "Transcript",
            NoteTab::Memos => "Notes",
            NoteTab::Summary(_) => return full,
        };
        if self.compact_header {
            crate::i18n::t_shared(short, cx)
        } else {
            full
        }
    }

    pub(super) fn more_button(&self, colors: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let more = crate::i18n::t_resolved("More", cx);
        div()
            .id("note-more")
            .debug_selector(|| "note-more".into())
            .a11y_button(more.text)
            .a11y_language(more.locale)
            .aria_expanded(self.menu)
            .size(px(28.))
            .rounded(radius::CONTROL)
            .flex()
            .items_center()
            .justify_center()
            .text_color(colors.muted_foreground)
            .hover(|view| view.bg(colors.accent).text_color(colors.foreground))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                if this.menu {
                    this.close_menu(window, cx);
                } else {
                    this.return_focus = window.focused(cx);
                    this.menu_note_content = this.current_note_has_content(cx);
                    this.menu = true;
                    this.menu_index = None;
                    this.always_on_top = crate::platform::window_level::window_level(cx)
                        .always_on_top(window)
                        .ok();
                    this.menu_focus.focus(window, cx);
                    cx.notify();
                }
            }))
            .group("note-more")
            .child(
                icon(
                    "editor/MoreHorizontalIcon.svg",
                    16.,
                    colors.muted_foreground,
                )
                .group_hover("note-more", |style| style.text_color(colors.foreground)),
            )
    }

    /// Pause while recording; swaps to the primary Resume button while paused.
    pub(super) fn pause_button(&self, colors: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let paused = self.live_paused(cx);
        let pending = self.pause_pending;
        let control = crate::i18n::t_resolved(if paused { "Resume" } else { "Pause" }, cx);
        let icon_path = if paused {
            "meeting/PlayIcon.svg"
        } else {
            "meeting/PauseIcon.svg"
        };
        let icon_color = if paused {
            colors.primary_foreground
        } else {
            colors.foreground
        };
        div()
            .id("pause-note")
            .debug_selector(|| "pause-note".into())
            .when(!self.compact_header, |view| view.ml_1())
            .h(px(28.))
            .pl(px(8.))
            .pr(px(12.))
            // A narrow header keeps both controls in sight as icons; screen readers hear the name.
            .when(self.compact_header, |view| {
                view.w(px(28.)).px_0().justify_center()
            })
            .rounded(radius::CONTROL)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .border_1()
            .border_color(if paused {
                colors.primary
            } else {
                colors.border
            })
            .text_sm()
            .line_height(px(20.))
            .font_weight(crate::ui::theme::MEDIUM)
            .a11y_button(control.text)
            .a11y_language(control.locale)
            .a11y_disabled(pending)
            .when(paused, |view| {
                view.bg(colors.primary)
                    .text_color(colors.primary_foreground)
                    .hover(move |style| style.bg(colors.primary.opacity(0.9)))
            })
            .when(!paused, |view| {
                view.bg(colors.card)
                    .text_color(colors.foreground)
                    .hover(|style| style.bg(colors.accent))
            })
            .when(!pending, |view| {
                view.cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_recording_pause(cx)))
            })
            .child(icon(icon_path, 12., icon_color))
            .when(!self.compact_header, |view| view.child(control.text))
    }

    pub(super) fn meeting_button(&self, colors: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let recording = self.mode == SessionMode::Active;
        let starting =
            !recording && self.starting.is_some() && self.starting.as_ref() == self.session_id();
        let control = crate::i18n::t_resolved(
            if recording {
                "Stop"
            } else if starting {
                "Starting…"
            } else {
                "Record"
            },
            cx,
        );
        div()
            .id("record-note")
            .debug_selector(|| "record-note".into())
            .ml_1()
            .when(!self.compact_header, |view| view.mr_1())
            .h(px(28.))
            .pl(px(8.))
            .pr(px(12.))
            // A narrow header keeps both controls in sight as icons; screen readers hear the name.
            .when(self.compact_header, |view| {
                view.w(px(28.)).px_0().justify_center()
            })
            .rounded(radius::CONTROL)
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .border_1()
            .border_color(colors.border)
            .when(recording, |view| view.bg(colors.card))
            .when(starting, |view| view.opacity(0.7))
            .hover(|view| view.bg(colors.accent))
            .text_sm()
            .line_height(px(20.))
            .font_weight(crate::ui::theme::MEDIUM)
            .text_color(colors.foreground)
            .cursor_pointer()
            .a11y_button(control.text)
            .a11y_language(control.locale)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_recording(cx)))
            .map(|view| {
                if recording {
                    view.child(icon("editor/SquareIcon.svg", 12., colors.destructive))
                } else {
                    view.child(record_mark(colors))
                }
            })
            .when(!self.compact_header, |view| view.child(control.text))
            .into_any_element()
    }
}
