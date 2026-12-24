use std::{ops::Range, rc::Rc};

use gpui::{
    Action, AnyElement, App, AppContext, Context, CursorStyle, DismissEvent, DragMoveEvent, Empty,
    Entity, EventEmitter, Font, Global, HighlightStyle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement, Pixels, Render, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled, StyledText, Subscription, TextRun, WeakEntity, Window,
    deferred, div, prelude::FluentBuilder, px, rems,
};
use gpui_base::TestSupportExt as _;
use gpui_base::input::CompletionHighlighter;
use lsp_types::{CompletionItem, CompletionItemKind, Documentation};
use unicode_width::UnicodeWidthStr;

const MAX_MENU_HEIGHT: Pixels = px(240.);
const POPOVER_GAP: Pixels = px(4.);
const COMPLETION_MENU_MIN_WIDTH: Pixels = px(120.);
const RESIZE_HANDLE_WIDTH: f32 = 6.;

/// Width chosen by dragging the completion popup's edge. `None` means the popup sizes itself to
/// its widest row. Stored on the app so every completion menu and editor reuses the same width.
#[derive(Clone, Copy, Default)]
struct CompletionMenuWidth(Option<Pixels>);

impl Global for CompletionMenuWidth {}

#[derive(Clone, Copy)]
struct CompletionMenuResizeStart {
    pointer_x: Pixels,
    width: Pixels,
}

struct CompletionMenuResizeDrag;

struct CompletionMenuResizeGhost;

impl Render for CompletionMenuResizeGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Drop ranges a custom highlighter cannot safely paint, then order the rest.
///
/// A range past the label, or one that begins or ends inside a character,
/// would split a glyph. Empty ranges paint nothing, so they go too. What
/// remains is sorted and merged: GPUI builds text runs assuming highlights
/// are ordered and do not overlap, and an overlap makes the run longer than
/// the label.
fn retained_highlight_ranges(
    label: &str,
    ranges: impl IntoIterator<Item = Range<usize>>,
) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = ranges
        .into_iter()
        .filter(|range| {
            range.start < range.end
                && range.end <= label.len()
                && label.is_char_boundary(range.start)
                && label.is_char_boundary(range.end)
        })
        .collect();
    ranges.sort_by_key(|range| range.start);

    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.start <= last.end {
                last.end = last.end.max(range.end);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

use crate::beyond_window::{ExtendBeyondWindow as _, beyond_window_area};
use crate::{
    ActiveTheme, Icon, IndexPath, Selectable, Sizable as _, ThemeStyled as _, actions, h_flex,
    input::{
        self, EditorState,
        popovers::{CaretAnchoredPopup, editor_popover},
    },
    label::Label,
    list::{List, ListDelegate, ListEvent, ListState},
    menu::MenuItemElement,
    tooltip::{ManagedTooltipExt as _, Tooltip},
};

struct ContextMenuDelegate {
    query: SharedString,
    menu: Entity<CompletionMenu>,
    items: Vec<Rc<CompletionItem>>,
    selected_ix: usize,
    highlight: Rc<CompletionHighlighter>,
}

impl ContextMenuDelegate {
    fn set_items(&mut self, items: Vec<CompletionItem>) {
        self.items = items.into_iter().map(Rc::new).collect();
        self.selected_ix = 0;
    }

    fn selected_item(&self) -> Option<&Rc<CompletionItem>> {
        self.items.get(self.selected_ix)
    }
}

#[derive(IntoElement)]
struct CompletionMenuItem {
    ix: usize,
    item: Rc<CompletionItem>,
    children: Vec<AnyElement>,
    selected: bool,
    query: SharedString,
    highlight: Rc<CompletionHighlighter>,
}

impl CompletionMenuItem {
    fn new(
        ix: usize,
        item: Rc<CompletionItem>,
        query: SharedString,
        highlight: Rc<CompletionHighlighter>,
    ) -> Self {
        Self {
            ix,
            item,
            children: vec![],
            selected: false,
            query,
            highlight,
        }
    }
}
impl Selectable for CompletionMenuItem {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl ParentElement for CompletionMenuItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}
impl RenderOnce for CompletionMenuItem {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let item = self.item;

        let deprecated = item.deprecated.unwrap_or(false);
        let highlights = retained_highlight_ranges(
            &item.label,
            (self.highlight)(self.query.as_ref(), item.as_ref()),
        )
        .into_iter()
        .map(|range| {
            (
                range,
                HighlightStyle {
                    color: Some(cx.theme().blue),
                    ..Default::default()
                },
            )
        })
        .collect::<Vec<_>>();

        // RustGrid completion rows: a quiet kind icon, the name, and a compact detail line in a
        // smaller muted font. Long details are truncated in the data; a hover tooltip shows the
        // full text carried in `documentation`.
        let detail = item.detail.clone();
        let tooltip = item.documentation.as_ref().map(|documentation| {
            let text = match documentation {
                Documentation::String(text) => text.clone(),
                Documentation::MarkupContent(markup) => markup.value.clone(),
            };
            SharedString::from(text)
        });
        let mut content = h_flex().w_full().gap_1p5().items_center();
        if let Some(path) = completion_kind_icon(item.kind) {
            content = content.child(
                Icon::default()
                    .path(path)
                    .with_size(px(13.))
                    .text_color(cx.theme().muted_foreground),
            );
        }
        content = content.child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(StyledText::new(item.label.clone()).with_highlights(highlights)),
        );
        if let Some(detail) = detail {
            content = content.child(div().flex_1()).child(
                Label::new(detail)
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(rems(11. / 16.))
                    .text_color(cx.theme().muted_foreground)
                    .when(deprecated, |this| this.line_through())
                    .whitespace_nowrap()
                    .text_ellipsis(),
            );
        }
        let content = div()
            .id(("completion-tooltip", self.ix))
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .child(content);
        let content = match tooltip {
            // Managed tooltips render in the root's own above-popup layer. GPUI's native
            // `.tooltip` paints in the main window, underneath the completion menu's
            // beyond-window popup surface, so it would never be visible over this menu.
            Some(text) => content.managed_tooltip(move |window, cx| {
                Tooltip::new(text.clone()).build(window, cx)
            }),
            None => content,
        };

        MenuItemElement::new(self.ix)
            .aria_label(item.label.clone())
            .selected(self.selected)
            .text_sm()
            .py_0()
            .px_2()
            .h(rems(24. / 16.))
            .mb_0p5()
            .rounded(cx.theme().radius)
            .when(deprecated, |this| this.line_through())
            .child(content)
            .children(self.children)
    }
}

/// The kind icon for a completion row. The paths are resolved through the host's asset source; a
/// missing icon simply leaves the row without a leading glyph.
fn completion_kind_icon(kind: Option<CompletionItemKind>) -> Option<&'static str> {
    match kind? {
        CompletionItemKind::FIELD => Some("icons/completion_field.svg"),
        CompletionItemKind::KEYWORD => Some("icons/code.svg"),
        CompletionItemKind::CLASS => Some("icons/table.svg"),
        CompletionItemKind::FUNCTION => Some("icons/function.svg"),
        CompletionItemKind::VARIABLE => Some("icons/at-sign.svg"),
        _ => None,
    }
}

/// Natural width of the widest completion row, using the real shaped widths of the label and
/// detail at their rendered font sizes, so the popup fits its content instead of taking the
/// configured maximum for every list.
fn completion_menu_auto_width(items: &[CompletionItem], window: &Window, cx: &App) -> Pixels {
    const CANDIDATES: usize = 12;
    if items.is_empty() {
        return COMPLETION_MENU_MIN_WIDTH;
    }

    let mut candidates: Vec<(usize, &CompletionItem)> = Vec::with_capacity(CANDIDATES + 1);
    for item in items {
        let has_icon = completion_kind_icon(item.kind).is_some();
        let label_cols = UnicodeWidthStr::width(item.label.as_str());
        let detail_cols = item.detail.as_deref().map_or(0, UnicodeWidthStr::width);
        // Approximate the rendered pixel width to shortlist candidates; the widest rows shape
        // their real text below.
        let score = label_cols * 14 + detail_cols * 11 + usize::from(has_icon) * 13;
        let position = candidates.partition_point(|(candidate, _)| *candidate >= score);
        if position < CANDIDATES {
            candidates.insert(position, (score, item));
            candidates.truncate(CANDIDATES);
        }
    }

    let rem = window.rem_size();
    let gap = rems(0.375).to_pixels(rem);
    let popover_padding = rems(0.5).to_pixels(rem);
    let row_padding = rems(1.0).to_pixels(rem);
    let label_font_size = rems(0.875).to_pixels(rem);
    let detail_font_size = rems(11. / 16.).to_pixels(rem);
    let font = Font {
        family: cx.theme().font_family.clone(),
        ..Default::default()
    };
    let color = cx.theme().foreground;
    let fixed = popover_padding + row_padding + px(RESIZE_HANDLE_WIDTH);

    let mut widest = px(0.);
    for (_, item) in candidates {
        let mut width = fixed;
        let has_icon = completion_kind_icon(item.kind).is_some();
        if has_icon {
            width += px(13.) + gap;
        }
        width += shape_text_width(&item.label, label_font_size, &font, color, window);
        if let Some(detail) = item.detail.as_deref() {
            // The flex spacer between label and detail contributes the gap on both of its sides.
            width += gap + shape_text_width(detail, detail_font_size, &font, color, window) + gap;
        }
        widest = widest.max(width);
    }

    // Layout rounds widths to device pixels; round up and leave a device pixel so the widest row
    // does not ellipsize at its own natural width.
    let scale = window.scale_factor();
    let mut device_width = (f32::from(widest) * scale).ceil() + 1.;
    if px(device_width / scale) < widest {
        device_width += 1.;
    }
    px(device_width / scale)
}

fn shape_text_width(
    text: &str,
    font_size: Pixels,
    font: &Font,
    color: gpui::Hsla,
    window: &Window,
) -> Pixels {
    if text.is_empty() {
        return px(0.);
    }
    let text = SharedString::from(text.replace('\n', " "));
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, font_size, &[run], None)
        .width()
}

fn completion_menu_resize_width(
    start: CompletionMenuResizeStart,
    pointer_x: Pixels,
    max_width: Pixels,
) -> Pixels {
    let requested = f32::from(start.width) + f32::from(pointer_x - start.pointer_x);
    px(requested.clamp(
        f32::from(COMPLETION_MENU_MIN_WIDTH),
        f32::from(max_width),
    ))
}

impl EventEmitter<DismissEvent> for ContextMenuDelegate {}

impl ListDelegate for ContextMenuDelegate {
    type Item = CompletionMenuItem;

    fn items_count(&self, _: usize, _: &gpui::App) -> usize {
        self.items.len()
    }

    fn render_item(
        &mut self,
        ix: crate::IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let item = self.items.get(ix.row)?;
        Some(CompletionMenuItem::new(
            ix.row,
            item.clone(),
            self.query.clone(),
            self.highlight.clone(),
        ))
    }

    fn set_selected_index(
        &mut self,
        ix: Option<crate::IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected_ix = ix.map(|i| i.row).unwrap_or(0);
        cx.notify();
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(item) = self.selected_item() else {
            return;
        };

        self.menu.update(cx, |this, cx| {
            this.select_item(&item, window, cx);
        });
    }
}

/// A context menu for code completions and code actions.
pub struct CompletionMenu {
    offset: usize,
    editor: WeakEntity<EditorState>,
    list: Entity<ListState<ContextMenuDelegate>>,
    open: bool,

    /// The offset of the first character that triggered the completion.
    pub(crate) trigger_start_offset: Option<usize>,
    query: SharedString,
    /// Natural content width measured when `show` received the current items.
    auto_width: Pixels,
    resize_start: Option<CompletionMenuResizeStart>,
    _subscriptions: Vec<Subscription>,
}

impl CompletionMenu {
    /// Creates a new `CompletionMenu` with the given offset and completion items.
    ///
    /// NOTE: This element should not call from EditorState::new, unless that will stack overflow.
    pub(crate) fn new(
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let view = cx.entity();
            let menu = ContextMenuDelegate {
                query: SharedString::default(),
                menu: view,
                items: vec![],
                selected_ix: 0,
                highlight: Rc::new(gpui_base::input::highlight_prefix),
            };

            let list = cx.new(|cx| ListState::new(menu, window, cx));

            let _subscriptions =
                vec![
                    cx.subscribe(&list, |this: &mut Self, _, ev: &ListEvent, cx| {
                        match ev {
                            ListEvent::Confirm(_) => {
                                this.dismiss(cx);
                            }
                            _ => {}
                        }
                        cx.notify();
                    }),
                ];

            Self {
                offset: 0,
                editor: editor.downgrade(),
                list,
                open: false,
                trigger_start_offset: None,
                query: SharedString::default(),
                auto_width: px(0.),
                resize_start: None,
                _subscriptions,
            }
        })
    }

    fn select_item(&mut self, item: &CompletionItem, window: &mut Window, cx: &mut Context<Self>) {
        let item = item.clone();
        let range = self.trigger_start_offset.unwrap_or(self.offset)..self.offset;

        let editor = self.editor.clone();

        cx.spawn_in(window, async move |_, cx| {
            editor.update_in(cx, |editor, window, cx| {
                editor.insert_completion(&item, range, window, cx);
            })
        })
        .detach();

        self.dismiss(cx);
    }

    pub(crate) fn handle_action(
        &mut self,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.open {
            return false;
        }

        cx.propagate();
        if input::Enter::is_primary(&*action) {
            self.on_action_enter(window, cx);
        } else if action.partial_eq(&input::Escape) {
            self.on_action_escape(window, cx);
        } else if action.partial_eq(&input::MoveUp) {
            self.on_action_up(window, cx);
        } else if action.partial_eq(&input::MoveDown) {
            self.on_action_down(window, cx);
        } else {
            return false;
        }

        true
    }

    fn on_action_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.list.read(cx).delegate().selected_item().cloned() else {
            return;
        };
        self.select_item(&item, window, cx);
    }

    fn on_action_escape(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(cx);
    }

    fn on_action_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |this, cx| {
            this.on_action_select_prev(&actions::SelectUp, window, cx)
        });
    }

    fn on_action_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |this, cx| {
            this.on_action_select_next(&actions::SelectDown, window, cx)
        });
    }

    /// Synchronize a hidden editor menu without dismissing a newer response.
    pub(crate) fn hide(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.trigger_start_offset = None;
        self.resize_start = None;
        cx.notify();
    }

    /// Dismiss the menu in response to a user action.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.hide(cx);
        let editor = self.editor.clone();
        cx.spawn(async move |_, cx| {
            let _ = editor.update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
        })
        .detach();
    }

    /// Sets the trigger start offset if it is not already set.
    pub(crate) fn update_query(&mut self, start_offset: usize, query: impl Into<SharedString>) {
        if self.trigger_start_offset.is_none() {
            self.trigger_start_offset = Some(start_offset);
        }
        self.query = query.into();
    }

    pub(crate) fn show(
        &mut self,
        offset: usize,
        items: impl Into<Vec<CompletionItem>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = items.into();
        let auto_width = completion_menu_auto_width(&items, window, cx);
        self.offset = offset;
        self.open = true;
        self.auto_width = auto_width;
        self.resize_start = None;
        self.list.update(cx, |this, cx| {
            let longest_ix = items
                .iter()
                .enumerate()
                .max_by_key(|(_, item)| {
                    // Measure display columns, not UTF-8 bytes: CJK comments take three bytes per
                    // glyph but are narrower than three Latin glyphs, so a byte-length pick can
                    // choose a row narrower than another one and clip it.
                    UnicodeWidthStr::width(item.label.as_str())
                        + item
                            .detail
                            .as_deref()
                            .map_or(0, UnicodeWidthStr::width)
                })
                .map(|(ix, _)| ix)
                .unwrap_or(0);

            this.delegate_mut().query = self.query.clone();
            this.delegate_mut().set_items(items);
            this.set_selected_index(Some(IndexPath::new(0)), window, cx);
            this.set_item_to_measure_index(IndexPath::new(longest_ix), window, cx);
        });

        cx.notify();
    }

    /// Replace the label highlighter and repaint an open menu.
    pub(crate) fn set_highlight(
        &mut self,
        highlight: Rc<CompletionHighlighter>,
        cx: &mut Context<Self>,
    ) {
        self.list.update(cx, |list, cx| {
            if Rc::ptr_eq(&list.delegate().highlight, &highlight) {
                return;
            }
            list.delegate_mut().highlight = highlight;
            cx.notify();
        });
    }
}

impl Render for CompletionMenu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return Empty.into_any_element();
        }

        if self.list.read(cx).delegate().items.is_empty() {
            self.open = false;
            return Empty.into_any_element();
        }

        let Some(editor) = self.editor.upgrade() else {
            return Empty.into_any_element();
        };
        // The anchor is resolved in the popup's deferred prepaint from the
        // input's current-frame geometry; the content below is built there.
        let configured_max = editor.read(cx).lsp().completion_menu.max_width;
        let auto_width = self.auto_width;
        let resizing = self.resize_start.is_some();
        let list = self.list.clone();
        let menu = cx.weak_entity();

        deferred(CaretAnchoredPopup::new(
            self.editor.clone(),
            move |anchor, window, cx| {
                // `anchor` is in window coordinates, from the current frame.
                let right = beyond_window_area(window)
                    .map_or(window.bounds().size.width, |area| area.right());
                let available_width = (right - anchor.x).max(COMPLETION_MENU_MIN_WIDTH);
                let manual_width = cx
                    .try_global::<CompletionMenuWidth>()
                    .and_then(|preference| preference.0);
                let width = match manual_width {
                    Some(width) => width
                        .max(COMPLETION_MENU_MIN_WIDTH)
                        .min(available_width),
                    None => auto_width
                        .min(configured_max)
                        .max(COMPLETION_MENU_MIN_WIDTH)
                        .min(available_width),
                };

                let accent = cx.theme().accent;
                let line_color = if resizing {
                    cx.theme().primary
                } else {
                    cx.theme().border
                };
                let menu_for_down = menu.clone();
                let menu_for_drag = menu.clone();
                let menu_for_up = menu.clone();
                let menu_for_up_out = menu.clone();
                let resize_handle = div()
                    .id("completion-menu-resize")
                    .debug_selector(|| "completion-menu-resize".into())
                    .role(Role::Splitter)
                    .test_support()
                    .flex_none()
                    .w(px(RESIZE_HANDLE_WIDTH))
                    .self_stretch()
                    .flex()
                    .justify_center()
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(move |this| this.bg(accent))
                    .when(resizing, move |this| this.bg(accent))
                    .on_mouse_down(MouseButton::Left, move |event, _window, cx| {
                        let Some(menu) = menu_for_down.upgrade() else {
                            return;
                        };
                        let reset = event.click_count >= 2;
                        let start = CompletionMenuResizeStart {
                            pointer_x: event.position.x,
                            width,
                        };
                        menu.update(cx, |menu, cx| {
                            if reset {
                                cx.set_global(CompletionMenuWidth(None));
                                menu.resize_start = None;
                            } else {
                                menu.resize_start = Some(start);
                            }
                            cx.notify();
                        });
                    })
                    .on_drag(CompletionMenuResizeDrag, |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| CompletionMenuResizeGhost)
                    })
                    .on_drag_move(
                        move |event: &DragMoveEvent<CompletionMenuResizeDrag>, _window, cx| {
                            let Some(menu) = menu_for_drag.upgrade() else {
                                return;
                            };
                            let pointer_x = event.event.position.x;
                            menu.update(cx, |menu, cx| {
                                let Some(start) = menu.resize_start else {
                                    return;
                                };
                                let width = completion_menu_resize_width(
                                    start,
                                    pointer_x,
                                    available_width,
                                );
                                let current = cx
                                    .try_global::<CompletionMenuWidth>()
                                    .and_then(|preference| preference.0);
                                if current != Some(width) {
                                    cx.set_global(CompletionMenuWidth(Some(width)));
                                    cx.notify();
                                }
                            });
                        },
                    )
                    .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                        let Some(menu) = menu_for_up.upgrade() else {
                            return;
                        };
                        menu.update(cx, |menu, cx| {
                            if menu.resize_start.take().is_some() {
                                cx.notify();
                            }
                        });
                    })
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        let Some(menu) = menu_for_up_out.upgrade() else {
                            return;
                        };
                        menu.update(cx, |menu, cx| {
                            if menu.resize_start.take().is_some() {
                                cx.notify();
                            }
                        });
                    })
                    .child(div().w(px(1.)).h_full().bg(line_color));

                div()
                    .flex()
                    .flex_row()
                    .gap(POPOVER_GAP)
                    .items_start()
                    .child(
                        editor_popover("completion-menu", cx)
                            .popover_style(cx)
                            .text_sm()
                            // Each virtual row includes the menu's inter-item gap.
                            .pb_0p5()
                            .test_support()
                            .relative()
                            .w(width)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .w_full()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .child(List::new(&list).max_h(MAX_MENU_HEIGHT)),
                                    )
                                    .child(resize_handle),
                            ),
                    )
                    .on_mouse_down_out({
                        let menu = menu.clone();
                        move |_, _, cx: &mut App| {
                            if let Some(menu) = menu.upgrade() {
                                menu.update(cx, |menu, cx| menu.dismiss(cx));
                            }
                        }
                    })
                    .into_any_element()
            },
        ))
        .with_priority(gpui_base::POPUP_PRIORITY)
        .extend_beyond_window()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_ranges_are_ordered_and_do_not_overlap() {
        assert_eq!(
            retained_highlight_ranges("flag", [2..3, 0..1]),
            vec![0..1, 2..3]
        );
        assert_eq!(retained_highlight_ranges("flag", [0..3, 2..4]), vec![0..4]);
        assert_eq!(
            retained_highlight_ranges("flag", [0..1, 1..2, 5..9, 2..3]),
            vec![0..3]
        );
        assert_eq!(retained_highlight_ranges("你", [0..1, 0..3]), vec![0..3]);
    }

    #[test]
    fn field_and_keyword_kinds_use_distinct_icons() {
        let field = completion_kind_icon(Some(CompletionItemKind::FIELD));
        let keyword = completion_kind_icon(Some(CompletionItemKind::KEYWORD));
        assert_eq!(field, Some("icons/completion_field.svg"));
        assert_eq!(keyword, Some("icons/code.svg"));
        assert_ne!(field, keyword);
    }

    #[gpui::test]
    fn hiding_an_old_menu_does_not_dismiss_a_new_completion_response(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(crate::init);
        let window = cx.add_empty_window();
        let (editor, menu) = window.update(|window, cx| {
            let editor = cx.new(|cx| EditorState::new(window, cx).default_value("co"));
            let menu = CompletionMenu::new(editor.clone(), window, cx);
            let old_items = vec![CompletionItem {
                label: "const".into(),
                ..Default::default()
            }];
            editor.update(cx, |editor, cx| {
                editor.present_completion_items(0, "c", old_items.clone(), cx);
            });
            menu.update(cx, |menu, cx| {
                menu.update_query(0, "c");
                menu.show(1, old_items, window, cx);
                // The overlay observes the old request being hidden while a
                // replacement request is pending. Its deferred dismissal must
                // not act on the replacement response that arrives next.
                menu.hide(cx);
            });
            editor.update(cx, |editor, cx| {
                editor.present_completion_items(
                    0,
                    "co",
                    vec![CompletionItem {
                        label: "const".into(),
                        ..Default::default()
                    }],
                    cx,
                );
            });
            (editor, menu)
        });

        cx.run_until_parked();

        cx.read(|cx| {
            let completion = editor.read(cx).completion_menu_state();
            assert!(completion.open, "an old menu dismissed the new response");
            assert_eq!(completion.query, "co");
            assert_eq!(completion.items.len(), 1);
            assert_eq!(completion.items[0].label, "const");
        });
        drop(menu);
    }
}
