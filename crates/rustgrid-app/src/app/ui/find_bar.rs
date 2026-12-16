//! The table grid's 查找/替换 strip, styled like the filter builder: a full-width header-coloured
//! strip, one rounded card per row (a 66px leading rail plus the controls) and a compact footer.
//!
//! gpui-kit's own `SearchPanel` is `pub(super)` inside its input module and is bound to an
//! `InputBaseState` editor, so a data grid cannot embed it. This module keeps the app's own compact
//! find widget in the same chrome as the WHERE and sort panels. Replace it with the kit's public
//! search widget once it exposes one; the upstream request is
//! <https://github.com/longbridge/gpui-kit/issues/4740>.
//!
//! TODO(gpui-kit#4740): delete this module and use the kit component when it becomes public.

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, IntoElement, SharedString, Window, div, prelude::*,
    px, rgb, svg,
};
use gpui_kit::base::Selectable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Disableable, Sizable};

use super::TextInput;
use crate::theme::Theme;

/// The full-width panel background, border and footer chrome shared with the filter builder.
pub(crate) fn find_bar_list() -> Div {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_1()
        .px_3()
        .py_1()
        .flex_none()
}

/// The find card: one compact rounded panel holding the search row and, in replace mode, the
/// replace row, like VS Code's find widget. It sizes to its content instead of spanning the pane.
pub(crate) fn find_bar_panel(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_none()
        .p_2()
        .rounded(px(8.0))
        .bg(rgb(theme.dialog_bg))
        .border_1()
        .border_color(rgb(theme.border))
        .shadow(super::soft_shadow())
}

/// The width of the search and replace fields. Both share it so their rows line up, and it stays
/// compact (VS Code-like) instead of stretching across the whole strip.
const FIND_FIELD_WIDTH: f32 = 320.0;

/// The VS Code-style search box: one rounded field with the option toggles inside its right edge.
/// The replace row reuses it without toggles, which keeps both fields identical in width.
pub(crate) fn find_bar_search_box(
    theme: Theme,
    input: Entity<TextInput>,
    toggles: Vec<AnyElement>,
) -> Div {
    let right_pad = if toggles.is_empty() { 8.0 } else { 2.0 };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_0p5()
        .w(px(FIND_FIELD_WIDTH))
        .flex_none()
        .h(px(24.0))
        .rounded(px(6.0))
        .bg(rgb(theme.input_bg))
        .border_1()
        .border_color(rgb(theme.border))
        .pl(px(8.0))
        .pr(px(right_pad))
        .child(div().flex_1().min_w(px(0.0)).h_full().child(input))
        .children(toggles)
}

/// An option toggle *inside* the search box: ghost button, no border, active fill only.
pub(crate) fn find_bar_box_toggle(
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
        .w(px(20.0))
        .h(px(20.0))
        .p_0()
        .rounded(px(4.0))
        .when(active, |button| {
            button
                .bg(rgb(theme.tree_selected_bg))
                .selected(true)
                .toggled(true)
        })
        .tooltip(tooltip)
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .w(px(13.0))
                .h(px(13.0))
                .flex_none()
                .text_color(rgb(tint)),
        )
}

/// A flat icon action in the find card (previous, next, replace, close), like VS Code's widget
/// buttons: no border or fill until hovered.
#[allow(clippy::too_many_arguments)]
pub(crate) fn find_bar_action(
    id: impl Into<SharedString>,
    icon: &'static str,
    enabled: bool,
    tooltip: String,
    action: Option<&dyn gpui::Action>,
    context: Option<&'static str>,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let tint = if enabled {
        theme.text
    } else {
        theme.text_muted
    };
    let button = Button::new(id.into())
        .ghost()
        .xsmall()
        .w(px(22.0))
        .h(px(22.0))
        .p_0()
        .rounded(px(4.0))
        .when(!enabled, |button| button.disabled(true))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .w(px(14.0))
                .h(px(14.0))
                .flex_none()
                .text_color(rgb(tint)),
        );
    match action {
        Some(action) => button.tooltip_with_action(tooltip, action, context),
        None => button.tooltip(tooltip),
    }
}

/// A flat icon toggle beside the find field (the replace-mode switch): the active state is the
/// only thing that paints a fill, matching VS Code's find widget toggles.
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
        .rounded(px(4.0))
        .when(active, |button| {
            button
                .bg(rgb(theme.tree_selected_bg))
                .selected(true)
                .toggled(true)
        })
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

/// The `1 of 12` counter beside the find field.
pub(crate) fn find_bar_count(theme: Theme, text: String) -> impl IntoElement {
    div()
        .min_w(px(48.0))
        .text_size(px(12.0))
        .text_color(rgb(theme.text_muted))
        .child(text)
}
