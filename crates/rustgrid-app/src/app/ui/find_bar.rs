//! The VS Code-style floating find widget used by the table grid.
//!
//! gpui-kit already has a search panel, but it is `pub(super)` inside its input module and is
//! bound to an `InputBaseState` editor, so a data grid cannot embed it. These helpers keep the
//! same visual language — one rounded field with the Aa / whole-word toggles inside it, a match
//! counter, previous/next arrows and a close button — and the widget floats over the grid's body
//! instead of taking a row out of its layout.
//!
//! Replace these helpers with the kit's public search widget once it exposes one; the upstream
//! request is <https://github.com/longbridge/gpui-kit/issues/4740>.

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, IntoElement, MouseButton, SharedString, Window, div,
    prelude::*, px, rgb, svg,
};
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Sizable};

use super::TextInput;
use crate::theme::Theme;

/// The floating shell: a rounded popup face with the app's dialog shadow. The caller positions it
/// inside the grid's `relative()` body and supplies the rows.
pub(crate) fn find_bar_panel(theme: Theme) -> Div {
    super::popup_panel(theme)
        .bg(rgb(theme.dialog_face))
        .rounded(px(8.0))
        .p_1()
        .gap_1()
        .w(px(440.0))
        // A click inside the widget must not reach the grid body's selection handlers.
        .on_mouse_down(MouseButton::Left, |_event, _window, cx| {
            cx.stop_propagation()
        })
        .on_mouse_down(MouseButton::Right, |_event, _window, cx| {
            cx.stop_propagation()
        })
}

/// One rounded field: the bare text input on the left and the option toggles inside its right
/// edge, the way VS Code's find box works.
pub(crate) fn find_bar_field(
    theme: Theme,
    input: Entity<TextInput>,
    toggles: Vec<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_0p5()
        .h(px(28.0))
        .flex_1()
        .min_w(px(0.0))
        .rounded(px(6.0))
        .bg(rgb(theme.input_bg))
        .border_1()
        .border_color(rgb(theme.border))
        .pl(px(8.0))
        .pr(px(2.0))
        .child(div().flex_1().min_w(px(0.0)).h(px(22.0)).child(input))
        .children(toggles)
}

/// A compact option toggle inside a find field (Aa, whole word, replace mode). A selected toggle
/// takes the app's normal text colour and the kit's selected fill; the others stay muted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn find_bar_toggle(
    id: impl Into<SharedString>,
    icon: &'static str,
    active: bool,
    tooltip: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let tint = if active { theme.text } else { theme.text_muted };
    Button::new(id.into())
        .ghost()
        .xsmall()
        .w(px(22.0))
        .h(px(22.0))
        .p_0()
        .rounded_sm()
        .selected(active)
        .toggled(active)
        .tooltip(tooltip)
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .w(px(14.0))
                .h(px(14.0))
                .flex_none()
                .text_color(rgb(tint)),
        )
}

/// A compact icon action next to the find field (previous, next, close). Disabled actions stay
/// visible but muted, exactly like VS Code's arrows when there is no match.
#[allow(clippy::too_many_arguments)]
pub(crate) fn find_bar_action(
    id: impl Into<SharedString>,
    icon: &'static str,
    enabled: bool,
    tooltip: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let tint = if enabled {
        theme.text
    } else {
        theme.text_muted
    };
    Button::new(id.into())
        .ghost()
        .xsmall()
        .w(px(22.0))
        .h(px(22.0))
        .p_0()
        .rounded_sm()
        .tooltip(tooltip)
        .when(!enabled, |button| button.disabled(true))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .w(px(14.0))
                .h(px(14.0))
                .flex_none()
                .text_color(rgb(tint)),
        )
}

/// The `1 of 12` counter beside the find field.
pub(crate) fn find_bar_count(theme: Theme, text: String) -> impl IntoElement {
    div()
        .min_w(px(64.0))
        .text_size(px(12.0))
        .text_color(rgb(theme.text_muted))
        .child(text)
}
