//! Native settings building blocks: page title, setting row, switch, button,
//! and select.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, IntoElement,
    KeyDownEvent, MouseDownEvent, Pixels, RenderOnce, SharedString, Stateful, Window, canvas,
    deferred, div, point, prelude::*, px, svg,
};

use crate::ui::a11y::Accessible;
use crate::ui::theme::{Theme, radius};

/// Width of the fixed control column in a setting row.
pub const CONTROL_WIDTH: f32 = 192.;

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub fn page_title(title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div()
        .id(SharedString::from(format!("page-title:{title}")))
        .a11y_heading(title.clone(), 1)
        .font_family(crate::ui::theme::SERIF)
        .text_size(px(30.))
        .line_height(px(34.))
        .font_weight(crate::ui::theme::SERIF_WEIGHT)
        .child(title)
}

pub fn section_title(title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div()
        .id(SharedString::from(format!("section-title:{title}")))
        .a11y_heading(title.clone(), 2)
        .text_size(px(18.))
        .line_height(px(28.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

pub fn description(text: impl Into<SharedString>, colors: &Theme) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(SharedString::from(format!("description:{text}")))
        .a11y_text(text.clone())
        .text_xs()
        .line_height(px(16.))
        .text_color(colors.muted_foreground)
        .child(text)
}

/// A setting row: a title, with its description behind an (i) beside it, on the left and the
/// control on the right. `fixed` keeps the control column at `CONTROL_WIDTH`; otherwise it fits
/// the control. A screen reader meets it as a group named by the title and hears the
/// description too.
pub fn setting_row(
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    fixed: bool,
    control: impl IntoElement,
    colors: &Theme,
) -> Stateful<Div> {
    let title = title.into();
    div()
        .id(SharedString::from(format!("setting:{title}")))
        .a11y_group(gpui::Role::Group, title.clone())
        .when_some(detail.clone(), |view, detail| view.aria_description(detail))
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .line_height(px(20.))
                        .font_weight(crate::ui::theme::MEDIUM)
                        .child(title.clone()),
                )
                .when_some(detail, |view, detail| {
                    view.child(info_described(
                        format!("setting-info:{title}"),
                        detail,
                        colors,
                    ))
                }),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .when(fixed, |view| view.w(px(CONTROL_WIDTH)).min_w_0())
                .when(!fixed, |view| view.flex_shrink_0())
                .child(control),
        )
}

/// An (i) that shows `text` while the pointer rests on it, and while it has keyboard focus. It is
/// a tab stop. A screen reader finds it as a button named with the whole text, so what sits
/// behind it is not lost to anyone who cannot hover.
pub fn info(id: impl Into<ElementId>, text: SharedString, colors: &Theme) -> Info {
    Info {
        id: id.into(),
        text,
        described: false,
        colors: *colors,
    }
}

/// An (i) beside a title whose row already reads `text` aloud as its description: the (i) is
/// still a tab stop with the same tip, but a screen reader only hears "More information" from it,
/// so the text is not said twice.
pub fn info_described(id: impl Into<ElementId>, text: SharedString, colors: &Theme) -> Info {
    Info {
        described: true,
        ..info(id, text, colors)
    }
}

/// What an (i) keeps between frames: its focus, and whether Escape has hidden its tip for as
/// long as it keeps that focus.
struct InfoState {
    focus: FocusHandle,
    hidden: bool,
}

#[derive(IntoElement)]
pub struct Info {
    id: ElementId,
    text: SharedString,
    described: bool,
    colors: Theme,
}

impl RenderOnce for Info {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Info {
            id,
            text,
            described,
            colors,
        } = self;
        let state = window.use_keyed_state(id.clone(), cx, |_, cx| InfoState {
            focus: cx.focus_handle().tab_stop(true),
            hidden: false,
        });
        let (focus, hidden) = {
            let state = state.read(cx);
            (state.focus.clone(), state.hidden)
        };
        let focused = focus.is_focused(window);
        // Escape holds only while focus stays: tabbing away and back shows the tip again.
        if !focused && hidden {
            state.update(cx, |state, _| state.hidden = false);
        }
        let tip_open = focused && !hidden;
        // The ring is for the keyboard; a click that focuses the (i) just shows its tip.
        let ring = focused && window.last_input_was_keyboard();
        let tip = InfoTip {
            text: text.clone(),
            colors,
        };
        let name = if described {
            SharedString::from(crate::i18n::t("More information", cx))
        } else {
            text
        };
        let on_key = {
            let state = state.clone();
            move |event: &KeyDownEvent, _: &mut Window, cx: &mut App| {
                let key = event.keystroke.key.as_str();
                // Escape hides the tip; Return or Space brings it back.
                let hide = match key {
                    "escape" => true,
                    "enter" | "space" => false,
                    _ => return,
                };
                state.update(cx, |state, cx| {
                    if state.hidden != hide {
                        state.hidden = hide;
                        cx.notify();
                        cx.stop_propagation();
                    }
                });
            }
        };
        // A press on the (i) shows its tip again after Escape; a press anywhere else closes it,
        // since a click on empty page does not move focus away.
        let on_press = {
            let state = state.clone();
            move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    if state.hidden {
                        state.hidden = false;
                        cx.notify();
                    }
                });
            }
        };
        let on_press_out = {
            let state = state.clone();
            let focus = focus.clone();
            move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                if focus.is_focused(window) {
                    state.update(cx, |state, cx| {
                        if !state.hidden {
                            state.hidden = true;
                            cx.notify();
                        }
                    });
                }
            }
        };
        div()
            .id(id)
            .relative()
            .flex_none()
            .cursor_default()
            .a11y_button(name)
            .track_focus(&focus)
            .on_key_down(on_key)
            .on_mouse_down(gpui::MouseButton::Left, on_press)
            .on_mouse_down_out(on_press_out)
            .opacity(if focused { 1. } else { 0.7 })
            .hover(|style| style.opacity(1.))
            .child(icon("InfoIcon.svg", 14., colors.muted_foreground))
            // The focus ring is drawn over the icon's surroundings, so the (i) is the same size
            // with or without it.
            .when(ring, |view| {
                view.child(
                    div()
                        .absolute()
                        .inset(px(-3.))
                        .rounded(radius::SM)
                        .border_2()
                        .border_color(colors.ring)
                        .debug_selector(|| "info-ring".into()),
                )
            })
            .when(tip_open, |view| {
                view.child(
                    div().absolute().top_full().left_0().child(
                        deferred(
                            gpui::anchored()
                                .anchor(gpui::Anchor::TopLeft)
                                .snap_to_window_with_margin(px(8.))
                                .child(div().pt(px(6.)).child(cx.new(|_| tip.clone()))),
                        )
                        .with_priority(1),
                    ),
                )
            })
            // While the tip is open from the keyboard, the pointer's own tip would be a second.
            .when(!tip_open, |view| {
                view.tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
            })
    }
}

#[derive(Clone)]
struct InfoTip {
    text: SharedString,
    colors: Theme,
}

impl Render for InfoTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(280.))
            .px_3()
            .py_2()
            .rounded(radius::CONTROL)
            .border_1()
            .border_color(self.colors.border)
            .bg(self.colors.popover)
            .shadow_md()
            .text_xs()
            .line_height(px(16.))
            .text_color(self.colors.popover_foreground)
            .child(self.text.clone())
            .debug_selector(|| "info-tip".into())
    }
}

/// The indented group for dependent settings.
pub fn nested(colors: &Theme) -> Div {
    div()
        .ml_3()
        .pl_4()
        .border_l_2()
        .border_color(colors.border)
        .flex()
        .flex_col()
        .gap_4()
}

pub fn switch(
    id: impl Into<ElementId>,
    checked: bool,
    enabled: bool,
    colors: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    // Callers name the switch with its row's title.
    div()
        .id(id)
        .role(gpui::Role::Switch)
        .aria_toggled(crate::ui::a11y::toggled(checked))
        .a11y_disabled(!enabled)
        .w(px(44.))
        .h(px(24.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .rounded(radius::ROUND)
        .border_2()
        .border_color(if checked {
            colors.primary
        } else {
            colors.input
        })
        .bg(if checked {
            colors.primary
        } else {
            colors.muted
        })
        .when(checked, |view| view.pl(px(20.)))
        // A white knob in both themes, like a Mac switch; Night's black text colour on the
        // light-blue track read as a hole.
        .child(div().size(px(20.)).rounded(radius::CONTROL).bg(if checked {
            gpui::white()
        } else {
            colors.input
        }))
        .when(!enabled, |view| view.opacity(0.5))
        .when(enabled, |view| view.cursor_pointer().on_click(on_click))
}

pub fn outline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    colors: &Theme,
    on_click: Option<Handler>,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .a11y_button(label.clone())
        .a11y_disabled(!enabled)
        .h(px(36.))
        .px_4()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(radius::CONTROL)
        .border_1()
        .border_color(colors.input)
        .bg(colors.background)
        .text_sm()
        .font_weight(crate::ui::theme::MEDIUM)
        .child(label)
        .when(!enabled, |view| view.opacity(0.5))
        .when_some(on_click.filter(|_| enabled), |view, on_click| {
            view.cursor_pointer()
                .hover(|style| style.bg(colors.accent))
                .on_click(on_click)
        })
}

pub fn icon(path: &'static str, size: f32, color: gpui::Hsla) -> gpui::Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

/// The select trigger: the current label, or a muted
/// placeholder, with the caret.
pub fn select_trigger(
    id: impl Into<ElementId>,
    label: Option<SharedString>,
    placeholder: &'static str,
    enabled: bool,
    colors: &Theme,
) -> Stateful<Div> {
    let empty = label.is_none();
    // The trigger is a combobox showing its value; callers name it and set
    // `aria_expanded`.
    div()
        .id(id)
        .role(gpui::Role::ComboBox)
        .aria_value(label.clone().unwrap_or_else(|| placeholder.into()))
        .a11y_disabled(!enabled)
        .w_full()
        .h(px(36.))
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded(radius::CONTROL)
        .border_1()
        .border_color(colors.input)
        .bg(colors.card)
        .text_sm()
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(empty, |view| view.text_color(colors.muted_foreground))
                .child(label.unwrap_or_else(|| placeholder.into())),
        )
        .child(icon(
            "ArrowDown01Icon.svg",
            16.,
            colors.foreground.opacity(0.5),
        ))
        .when(!enabled, |view| view.opacity(0.5))
        .when(enabled, |view| view.cursor_pointer())
}

/// What a dropdown keeps between frames: its trigger's width, measured while drawn, and the
/// focus it takes while open.
struct DropdownState {
    trigger: Pixels,
    focus: FocusHandle,
    /// The focus from before the menu opened, given back when it closes; `Some` while open.
    restore: Option<Option<FocusHandle>>,
}

/// Floats `menu` under the element it is attached to, which must be a `relative` wrapper
/// around the trigger, above all other content and at least as wide as the trigger. A click
/// outside closes it
/// without reaching the page, and it takes focus while open so Escape closes it too; focus
/// goes back when it closes. Render it with `None` while closed so the trigger stays measured.
pub fn dropdown<T: 'static>(
    id: impl Into<ElementId>,
    menu: Option<impl IntoElement>,
    align_end: bool,
    close: impl Fn(&mut T) + 'static,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    dropdown_focusing(id, menu, align_end, None, close, window, cx)
}

/// [`dropdown`] that focuses `initial`, such as the menu's search field, when it opens. Pass it
/// here instead of focusing it from the trigger's click handler, so the focus to give back on
/// close is read before it moves.
pub fn dropdown_focusing<T: 'static>(
    id: impl Into<ElementId>,
    menu: Option<impl IntoElement>,
    align_end: bool,
    initial: Option<FocusHandle>,
    close: impl Fn(&mut T) + 'static,
    window: &mut Window,
    cx: &mut Context<T>,
) -> AnyElement {
    let state = window.use_keyed_state(id, cx, |_, cx| DropdownState {
        trigger: px(0.),
        focus: cx.focus_handle(),
        restore: None,
    });
    let open = menu.is_some();
    let previous = window.focused(cx);
    let (focus, trigger, opening, closing) = state.update(cx, |state, _| {
        let opening = open && state.restore.is_none();
        if opening {
            state.restore = Some(previous);
        }
        let closing = if open { None } else { state.restore.take() };
        (state.focus.clone(), state.trigger, opening, closing)
    });
    if opening {
        // Once this frame is drawn, unless focus already landed inside the menu.
        let target = initial.unwrap_or_else(|| focus.clone());
        let focus = focus.clone();
        window.defer(cx, move |window, cx| {
            if !focus.contains_focused(window, cx) {
                target.focus(window, cx);
            }
        });
    }
    if let Some(previous) = closing.filter(|_| focus.contains_focused(window, cx)) {
        window.defer(cx, move |window, cx| match previous {
            Some(previous) => previous.focus(window, cx),
            None => window.blur(cx),
        });
    }
    let measure = canvas(
        move |bounds, _, cx| {
            state.update(cx, |state, cx| {
                if state.trigger != bounds.size.width {
                    state.trigger = bounds.size.width;
                    if open {
                        cx.notify();
                    }
                }
            })
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let close = Rc::new(close);
    let menu = menu.map(|menu| {
        let backdrop = {
            let close = close.clone();
            backdrop(move |this| close(this), window, cx)
        };
        let on_key = cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                close(this);
                cx.stop_propagation();
                cx.notify();
            }
        });
        div()
            .absolute()
            .top_full()
            .when(!align_end, |view| view.left_0())
            .when(align_end, |view| view.right_0())
            .child(backdrop)
            .child(
                deferred(
                    gpui::anchored()
                        .anchor(if align_end {
                            gpui::Anchor::TopRight
                        } else {
                            gpui::Anchor::TopLeft
                        })
                        .snap_to_window_with_margin(px(8.))
                        .child(crate::ui::motion::fade(
                            "dropdown-fade",
                            div()
                                .id("dropdown")
                                .track_focus(&focus)
                                .min_w(trigger)
                                .on_key_down(on_key)
                                .child(menu),
                        )),
                )
                .with_priority(1),
            )
    });
    div()
        .absolute()
        .inset_0()
        .child(measure)
        .children(menu)
        .into_any_element()
}

/// A transparent layer over the window, under a menu drawn after it, that calls `close` on a
/// press anywhere outside the menu and keeps the press from reaching the page.
pub fn backdrop<T: 'static>(
    close: impl Fn(&mut T) + 'static,
    window: &Window,
    cx: &mut Context<T>,
) -> gpui::Deferred {
    let viewport = window.viewport_size();
    deferred(
        gpui::anchored().position(point(px(0.), px(0.))).child(
            div()
                .id("menu-backdrop")
                .w(viewport.width)
                .h(viewport.height)
                .occlude()
                .on_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    close(this);
                    cx.stop_propagation();
                    cx.notify();
                })),
        ),
    )
    .with_priority(1)
}

/// The menu panel: as wide as its widest item, and at least as wide as the trigger once
/// [`dropdown`] places it.
pub fn menu_panel(colors: &Theme) -> Stateful<Div> {
    div()
        .id("menu-panel")
        .role(gpui::Role::ListBox)
        .mt_1()
        .p_1()
        .flex()
        .flex_col()
        .rounded(radius::LG)
        .border_1()
        .border_color(colors.border)
        .bg(colors.popover)
        .text_color(colors.popover_foreground)
        .occlude()
}

/// A select row, with the selected row's check drawn inside the right padding
/// so it never moves the row's content.
pub fn select_item(
    id: impl Into<ElementId>,
    label: SharedString,
    selected: bool,
    colors: &Theme,
) -> Stateful<Div> {
    let hover = colors.accent;
    div()
        .id(id)
        .a11y_option(label, selected)
        .relative()
        .w_full()
        .py(px(6.))
        .pl_3()
        .pr_8()
        .flex()
        .items_center()
        .gap_2()
        .rounded(radius::CONTROL)
        .text_sm()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .when(selected, |view| {
            view.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_3()
                    .flex()
                    .items_center()
                    .child(icon("product/CheckIcon.svg", 16., colors.foreground)),
            )
        })
}

/// A [`select_item`] showing `label`, with `detail` at its right edge.
pub fn menu_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    colors: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    select_item(id, option_name(&label, &detail), selected, colors)
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when_some(detail, |view, detail| {
            view.child(
                div()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(detail),
            )
        })
}

/// A searchable select's row, with the check after the detail on the selected row only, so
/// no row reserves its space.
pub fn command_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    selected: bool,
    colors: &Theme,
) -> Stateful<Div> {
    let hover = colors.accent;
    let label = label.into();
    div()
        .id(id)
        .a11y_option(option_name(&label, &detail), selected)
        .w_full()
        .py(px(6.))
        .px_3()
        .flex()
        .items_center()
        .gap_2()
        .rounded(radius::CONTROL)
        .text_sm()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when_some(detail, |view, detail| {
            view.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(colors.muted_foreground)
                    .child(detail),
            )
        })
        .when(selected, |view| {
            view.child(icon("product/CheckIcon.svg", 16., colors.foreground))
        })
}

fn option_name(label: &SharedString, detail: &Option<SharedString>) -> SharedString {
    match detail {
        Some(detail) => format!("{label}, {detail}").into(),
        None => label.clone(),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;

    struct Picker {
        open: bool,
        /// A field outside the menu that has focus before it opens.
        field: FocusHandle,
        /// The menu's search field, which takes focus when it opens.
        search: FocusHandle,
    }

    impl Render for Picker {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let colors = crate::ui::theme::theme(window);
            div()
                .size_full()
                .child(
                    div()
                        .relative()
                        .w(px(160.))
                        .h(px(36.))
                        .child(div().id("trigger").size_full().on_click(cx.listener(
                            |this, _, _, cx| {
                                this.open = !this.open;
                                cx.notify();
                            },
                        )))
                        .child(dropdown_focusing(
                            "menu",
                            self.open.then(|| {
                                menu_panel(&colors)
                                    .child(div().h(px(20.)).track_focus(&self.search))
                                    .child(menu_item("item", "Item", None, false, &colors))
                            }),
                            false,
                            Some(self.search.clone()),
                            |this: &mut Self| this.open = false,
                            window,
                            cx,
                        )),
                )
                .child(div().h(px(20.)).track_focus(&self.field))
        }
    }

    /// Three (i)s in a row: two that name their text, one beside a row that reads it already.
    struct Infos;

    impl Render for Infos {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let colors = crate::ui::theme::theme(window);
            div()
                .size_full()
                .p(px(40.))
                .flex()
                .items_start()
                .gap(px(60.))
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "info-a".into())
                        .child(info("info-a-id", "First tip".into(), &colors)),
                )
                .child(
                    div()
                        .flex_none()
                        .debug_selector(|| "info-b".into())
                        .child(info("info-b-id", "Second tip".into(), &colors)),
                )
                .child(div().flex_none().child(info_described(
                    "info-c-id",
                    "Row text".into(),
                    &colors,
                )))
        }
    }

    fn drawn(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    fn shown(cx: &mut VisualTestContext, selector: &'static str) -> bool {
        drawn(cx);
        cx.debug_bounds(selector).is_some()
    }

    #[gpui::test]
    fn an_info_is_a_tab_stop_that_shows_its_tip_on_focus_and_hides_it_on_escape(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::ui::theme::UiFonts::init);
        cx.update(|cx| cx.set_global(crate::i18n::LocaleState::new("en")));
        let (_, cx) = cx.add_window_view(|_, _| Infos);
        drawn(cx);
        assert!(!shown(cx, "info-tip"), "no tip before anything is focused");
        let before = cx.debug_bounds("info-a").unwrap();

        // Tab reaches the first (i). The keystroke makes the window's last input the keyboard's;
        // a test app has no key bindings, so the move itself is the window's own.
        cx.simulate_keystrokes("tab");
        cx.update(|window, cx| {
            if window.focused(cx).is_none() {
                window.focus_next(cx);
            }
        });
        assert!(shown(cx, "info-tip"), "the tip shows on focus");
        assert!(shown(cx, "info-ring"), "the keyboard's focus ring is drawn");
        // Nothing moves or resizes: the tip and the ring are overlays.
        assert_eq!(cx.debug_bounds("info-a").unwrap(), before);

        // Escape hides the tip while the (i) keeps focus.
        cx.simulate_keystrokes("escape");
        assert!(!shown(cx, "info-tip"), "Escape hides the tip");
        assert!(
            cx.update(|window, cx| window.focused(cx).is_some()),
            "focus stays on the (i)"
        );
        // Moving on and back shows it again.
        cx.update(|window, cx| window.focus_next(cx));
        assert!(shown(cx, "info-tip"), "the next (i) shows its own tip");
        cx.update(|window, cx| window.focus_prev(cx));
        assert!(
            shown(cx, "info-tip"),
            "back on the first, its tip shows again"
        );
        assert_eq!(cx.debug_bounds("info-a").unwrap(), before);
    }

    #[gpui::test]
    fn a_click_on_an_info_shows_its_tip_without_the_keyboard_ring(cx: &mut TestAppContext) {
        cx.update(crate::ui::theme::UiFonts::init);
        cx.update(|cx| cx.set_global(crate::i18n::LocaleState::new("en")));
        let (_, cx) = cx.add_window_view(|_, _| Infos);
        drawn(cx);
        let bounds = cx.debug_bounds("info-a").unwrap();
        cx.simulate_click(bounds.center(), Modifiers::none());
        assert!(
            shown(cx, "info-tip"),
            "a click focuses it and shows the tip"
        );
        assert!(!shown(cx, "info-ring"), "a pointer's focus draws no ring");
    }

    #[gpui::test]
    fn a_tip_closes_on_a_press_elsewhere_and_comes_back_on_a_press_or_return(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::ui::theme::UiFonts::init);
        cx.update(|cx| cx.set_global(crate::i18n::LocaleState::new("en")));
        let (_, cx) = cx.add_window_view(|_, _| Infos);
        drawn(cx);
        let info = cx.debug_bounds("info-a").unwrap().center();
        let elsewhere = point(px(300.), px(180.));
        // A click opens it; a click on empty page closes it (focus does not move on its own).
        cx.simulate_click(info, Modifiers::none());
        assert!(shown(cx, "info-tip"), "a click shows the tip");
        cx.simulate_click(elsewhere, Modifiers::none());
        assert!(!shown(cx, "info-tip"), "a press elsewhere closes it");
        // The same (i) opens it again.
        cx.simulate_click(info, Modifiers::none());
        assert!(
            shown(cx, "info-tip"),
            "a press on the same (i) shows it again"
        );
        // After Escape, a press on it shows it again.
        cx.simulate_keystrokes("escape");
        assert!(!shown(cx, "info-tip"), "Escape hides the tip");
        cx.simulate_click(info, Modifiers::none());
        assert!(shown(cx, "info-tip"), "a press after Escape shows it");
        // After Escape, Return shows it again, and so does Space.
        for key in ["enter", "space"] {
            cx.simulate_keystrokes("escape");
            assert!(!shown(cx, "info-tip"), "Escape hides the tip");
            cx.simulate_keystrokes(key);
            assert!(shown(cx, "info-tip"), "{key} shows the tip again");
        }
    }

    #[gpui::test]
    fn a_screen_reader_hears_the_text_once(cx: &mut TestAppContext) {
        let window = crate::ui::a11y::TestA11yWindow::open(
            gpui::size(px(500.), px(200.)),
            |cx| {
                crate::ui::theme::UiFonts::init(cx);
                cx.set_global(crate::i18n::LocaleState::new("en"));
            },
            |_, _| Infos,
        );
        let tree = window.draw_tree();
        // The (i) names itself with its whole text.
        assert!(tree.try_find(gpui::Role::Button, "First tip").is_some());
        assert!(tree.try_find(gpui::Role::Button, "Second tip").is_some());
        // Beside a row that already reads its text, it only says what it is.
        assert!(
            tree.try_find(gpui::Role::Button, "More information")
                .is_some()
        );
        assert!(tree.try_find(gpui::Role::Button, "Row text").is_none());
        let _ = cx;
    }

    #[gpui::test]
    fn an_open_dropdown_closes_on_escape_and_on_a_press_outside(cx: &mut TestAppContext) {
        let (picker, cx) = cx.add_window_view(|_, cx| Picker {
            open: false,
            field: cx.focus_handle(),
            search: cx.focus_handle(),
        });
        let open = |cx: &mut VisualTestContext| {
            // Draw, so the open menu takes focus once the frame is done.
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
            picker.read_with(cx, |picker, _| picker.open)
        };
        let focused = |handle: fn(&Picker) -> &FocusHandle, cx: &mut VisualTestContext| {
            let handle = picker.read_with(cx, |picker, _| handle(picker).clone());
            cx.update(|window, _| handle.is_focused(window))
        };
        let field = picker.read_with(cx, |picker, _| picker.field.clone());
        cx.update(|window, cx| field.focus(window, cx));
        cx.simulate_click(point(px(20.), px(18.)), Modifiers::none());
        assert!(open(cx));
        assert!(
            focused(|picker| &picker.search, cx),
            "the search field takes focus"
        );
        cx.simulate_keystrokes("escape");
        assert!(!open(cx), "Escape closes the menu");
        assert!(
            focused(|picker| &picker.field, cx),
            "focus goes back to the field that had it"
        );
        cx.simulate_click(point(px(20.), px(18.)), Modifiers::none());
        assert!(open(cx));
        cx.simulate_mouse_down(
            point(px(400.), px(300.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        assert!(!open(cx), "a press outside closes the menu");
    }
}
