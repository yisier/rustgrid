//! The single-line text input used across the app.
//!
//! It is a thin wrapper over gpui-kit's shadcn [`Input`]: the visual chrome, caret, selection,
//! IME composition, undo/redo and clipboard handling all come from the component library. The
//! wrapper keeps the app's original public API (`TextInputOptions`, `on_change`, `on_submit`,
//! `on_cancel`, `on_tab`, `set_text`, ...) so call sites stay unchanged.
//!
//! gpui-kit's `InputState` must be constructed with a `Window`, but the app builds its inputs
//! while the view is constructed (no window yet). The inner state is therefore created lazily on
//! the first render, and any pending reads/writes are flushed there.

use std::rc::Rc;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, KeyDownEvent, SharedString, Subscription, Window,
    div, prelude::*, px, rgb,
};
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState, Position};
use gpui_kit::component::{FocusableExt, Sizable, Size};

use crate::theme::Theme;

/// Base text size for the app's text inputs. gpui-kit's `Size::Small` typography is larger than
/// the app's chrome (which inherits 12.5px), so every input is pinned to this unless a caller
/// overrides it via [`TextInputOptions::text_size`].
pub(crate) const DEFAULT_TEXT_SIZE: f32 = 12.5;

/// Called with the current text after every edit.
pub(crate) type TextChangeCallback = Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;
/// Called when the user presses Enter.
pub(crate) type TextVoidCallback = Rc<dyn Fn(&mut Window, &mut App) + 'static>;
/// Called when the user presses Tab (`true` for Shift+Tab).
///
/// A `tab` keystroke is matched by the `Root` context's `focus_next` binding (gpui-base's root binds
/// it), and a keystroke a key binding claims is dispatched as an action instead of reaching this
/// element's `on_key_down` — so a grid that wants Tab for its own cells claims it with a key binding
/// of its own (the data grid's `GridCell` context, the designer's `TableDesigner`) and does not rely
/// on this callback.
pub(crate) type TextTabCallback = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;
/// Called when the user presses Up or Down (`true` for Down). Let a search field drive the
/// keyboard highlight of the popup it filters.
pub(crate) type TextArrowCallback = Rc<dyn Fn(bool, &mut Window, &mut App) + 'static>;

/// Construction options for [`TextInput`].
#[derive(Default)]
pub(crate) struct TextInputOptions {
    /// Renders the value as a password, with a trailing eye button that toggles the plaintext so a
    /// typed secret can be checked (or copied) without retyping it.
    pub masked: bool,
    pub placeholder: SharedString,
    /// Rejects characters the input should not accept (e.g. digits-only fields). `None` accepts
    /// everything, including composed CJK input.
    pub accepts: Option<Rc<dyn Fn(char) -> bool + 'static>>,
    /// An optional leading icon (the search box uses this).
    pub icon: Option<&'static str>,
    /// Tint for `icon`; muted when unset.
    pub icon_color: Option<u32>,
    /// Shows a clear (`✕`) button while the field has text.
    pub clearable: bool,
    /// Renders the field frameless: no background or border, and no inner padding. Used by the
    /// in-place cell editors, which must blend into the grid/design cell instead of looking like a
    /// native input box floating over it.
    pub bare: bool,
    /// A viewer field: still focusable and selectable (the caret, mouse selection, Ctrl+C and
    /// context menu work), but every edit is rejected. The grid opens one for a cell on a
    /// read-only result so part of its value can be selected and copied.
    pub readonly: bool,
    /// Overrides [`DEFAULT_TEXT_SIZE`] (e.g. the 12px table-designer cells).
    pub text_size: Option<f32>,
    /// Overrides the kit control size (default `Size::Small`, i.e. 24px). Compact popup fields
    /// pass `Size::XSmall` (20px) to match the dropdowns.
    pub size: Option<Size>,
}

/// A queued mutation that must run on the next render, where a `Window` is available.
enum Pending {
    SetText(String, bool),
    SetPlaceholder(SharedString),
    SelectAll,
}

pub(crate) struct TextInput {
    theme: Theme,
    masked: bool,
    placeholder: SharedString,
    accepts: Option<Rc<dyn Fn(char) -> bool + 'static>>,
    icon: Option<&'static str>,
    icon_color: Option<u32>,
    clearable: bool,
    bare: bool,
    readonly: bool,
    text_size: Option<f32>,
    size: Option<Size>,
    /// The entity's own focus handle. Callers focus this one; the render pass forwards focus to
    /// the inner gpui-kit state.
    focus: FocusHandle,
    /// The gpui-kit input state, created on the first render.
    state: Option<Entity<InputState>>,
    subscriptions: Vec<Subscription>,
    pending: Vec<Pending>,
    /// Text handed to the inner input at creation time.
    initial_text: String,
    /// A focus request made before the inner state existed (see [`Self::focus_state`]).
    focus_pending: bool,
    /// A change reported by the inner input, waiting for the next render to reach the callback.
    pending_change: Option<String>,
    /// The value of the last programmatic `set_text`, so the change it may report is not echoed
    /// back to `on_change` as if the user had typed it. The kit's `set_value` does not emit a
    /// change event, so this normally stays pending until a real (different) edit clears it.
    programmatic_value: Option<String>,
    /// An Enter press reported by the inner input, waiting for the next render.
    pending_submit: bool,
    /// A focus loss reported by the inner input, waiting for the next render.
    pending_blur: bool,
    on_change: Option<TextChangeCallback>,
    on_submit: Option<TextVoidCallback>,
    on_cancel: Option<TextVoidCallback>,
    on_tab: Option<TextTabCallback>,
    /// Called when the field loses focus (the inner gpui-kit input's `Blur` event). Used by the
    /// in-place tree rename to commit on click-away.
    on_blur: Option<TextVoidCallback>,
    /// Called on Up/Down, for list popups the field filters.
    on_arrow: Option<TextArrowCallback>,
}

impl TextInput {
    pub(crate) fn new(
        theme: Theme,
        text: impl Into<String>,
        options: TextInputOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            theme,
            masked: options.masked,
            placeholder: options.placeholder,
            accepts: options.accepts,
            icon: options.icon,
            icon_color: options.icon_color,
            clearable: options.clearable,
            bare: options.bare,
            readonly: options.readonly,
            text_size: options.text_size,
            size: options.size,
            focus: cx.focus_handle(),
            state: None,
            subscriptions: Vec::new(),
            pending: Vec::new(),
            initial_text: text.into(),
            focus_pending: false,
            pending_change: None,
            programmatic_value: None,
            pending_submit: false,
            pending_blur: false,
            on_change: None,
            on_submit: None,
            on_cancel: None,
            on_tab: None,
            on_blur: None,
            on_arrow: None,
        }
    }

    /// Replaces the field's text. Applied on the next render, where a `Window` is available.
    pub(crate) fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.pending.push(Pending::SetText(text.into(), true));
        // A programmatic rewrite supersedes an edit the host has not been told about yet (the row
        // form's Escape sets the page value back before the last keystroke's change callback has
        // run); dispatching that stale change afterwards would re-stage the value we just dropped.
        self.pending_change = None;
        cx.notify();
    }

    /// Take an edit the inner input accepted but this wrapper has not flushed to its host yet.
    /// The row form uses it to stage the last keystroke on the row it was typed on before the
    /// form starts showing another row.
    pub(crate) fn take_pending_change(&mut self) -> Option<String> {
        self.pending_change.take()
    }

    /// The text currently shown in the field, including an edit the wrapper has not flushed back
    /// to its host yet. Hosts that read their model in the same gesture as another control (the
    /// grid filter's 应用) use this so the visible text is always what gets applied.
    pub(crate) fn current_text(&self, cx: &App) -> Option<String> {
        self.state
            .as_ref()
            .map(|state| state.read(cx).value().to_string())
    }

    /// Replaces the field's placeholder. Applied on the next render, where a `Window` is available.
    pub(crate) fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.pending
            .push(Pending::SetPlaceholder(placeholder.into()));
        cx.notify();
    }

    /// Selects the whole value on the next render, so typing replaces it. The table designer's type
    /// cell opens this way: the current type is shown but a keystroke starts a new one.
    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.pending.push(Pending::SelectAll);
        cx.notify();
    }

    /// Retained for API compatibility; the kit owns the field padding.
    pub(crate) fn set_padding_left(&mut self, _padding: f32, _cx: &mut Context<Self>) {}

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        cx.notify();
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Whether the field has keyboard focus right now. A click focuses the kit input inside the
    /// wrapper, so ask the inner state once it exists (the wrapper's own handle only sees the
    /// focus requests the host made).
    pub(crate) fn is_focused(&self, window: &Window, cx: &App) -> bool {
        let handle = self
            .state
            .as_ref()
            .map(|state| state.read(cx).focus_handle(cx))
            .unwrap_or_else(|| self.focus.clone());
        handle.is_focused(window)
    }

    /// Focus the field, forwarding to the inner gpui-kit input when its lazily-created state
    /// already exists. Otherwise the request waits for the first render, where the state is
    /// created: focusing the wrapper's own handle is not enough, because the wrapper has no
    /// input handler, so keystrokes would be lost.
    pub(crate) fn focus_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.state.clone() {
            state.update(cx, |state, cx| state.focus(window, cx));
        } else {
            self.focus_pending = true;
            cx.notify();
        }
    }

    pub(crate) fn on_change(mut self, callback: TextChangeCallback) -> Self {
        self.on_change = Some(callback);
        self
    }

    pub(crate) fn on_submit(mut self, callback: TextVoidCallback) -> Self {
        self.on_submit = Some(callback);
        self
    }

    pub(crate) fn on_cancel(mut self, callback: TextVoidCallback) -> Self {
        self.on_cancel = Some(callback);
        self
    }

    pub(crate) fn on_tab(mut self, callback: TextTabCallback) -> Self {
        self.on_tab = Some(callback);
        self
    }

    /// Called when the field loses focus (commit-on-click-away).
    pub(crate) fn on_blur(mut self, callback: TextVoidCallback) -> Self {
        self.on_blur = Some(callback);
        self
    }

    /// Called on Up/Down. The field keeps its own caret behaviour; the callback runs after it.
    pub(crate) fn on_arrow(mut self, callback: TextArrowCallback) -> Self {
        self.on_arrow = Some(callback);
        self
    }

    /// Creates the inner gpui-kit state on the first render and wires its events.
    fn ensure_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_some() {
            return;
        }

        let placeholder = self.placeholder.clone();
        let masked = self.masked;
        let initial = self.initial_text.clone();
        let accepts = self.accepts.clone();
        let state = cx.new(|cx| {
            let mut builder = InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(masked)
                .default_value(initial);
            if let Some(accepts) = accepts {
                builder = builder.validate(move |text, _cx| text.chars().all(|c| accepts(c)));
            }
            builder
        });

        self.subscriptions
            .push(
                cx.subscribe(&state, |this, state, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        let value = state.read(cx).value().to_string();
                        if this.programmatic_value.as_deref() == Some(value.as_str()) {
                            // The echo of a programmatic set (the kit usually suppresses it): drop
                            // it so it is not reported as a user edit.
                            this.programmatic_value = None;
                        } else {
                            // A real edit: report it, and forget the programmatic value so a
                            // later edit back to that same text is not mistaken for its echo.
                            this.programmatic_value = None;
                            this.pending_change = Some(value);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        this.pending_submit = true;
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.pending_blur = true;
                        cx.notify();
                    }
                    _ => {}
                }),
            );

        // Forward focus from our own handle to the inner state.
        self.subscriptions
            .push(cx.on_focus(&self.focus, window, |this, window, cx| {
                if let Some(state) = this.state.clone() {
                    state.update(cx, |state, cx| state.focus(window, cx));
                }
            }));

        self.state = Some(state);
        // Callers often focus the wrapper right after creating it, before its lazy inner state
        // exists (in-place cell editors, form fields, prompts). `on_focus` above only fires when
        // focus *changes*, so either forward the already-held focus or take the focus request
        // that arrived while the state was missing — otherwise the field is never typable.
        // Put the caret at the end (rather than the default start) so the field opens ready to
        // keep typing, like a plain input.
        let focused = self.focus.is_focused(window);
        if focused || self.focus_pending {
            self.focus_pending = false;
            let state = self.state.clone().expect("text input state");
            let end = self.initial_text.chars().count() as u32;
            state.update(cx, |state, cx| {
                state.focus(window, cx);
                state.set_cursor_position(Position::new(0, end), window, cx);
            });
        }
    }

    /// Applies queued mutations and dispatches queued callbacks, all of which need a `Window`.
    fn flush(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.state.clone() else {
            return;
        };

        for action in std::mem::take(&mut self.pending) {
            match action {
                Pending::SetText(text, suppress) => {
                    if suppress {
                        self.programmatic_value = Some(text.clone());
                    }
                    state.update(cx, |state, cx| {
                        state.set_value(text.clone(), window, cx);
                    });
                }
                Pending::SetPlaceholder(placeholder) => {
                    state.update(cx, |state, cx| {
                        state.set_placeholder(placeholder.clone(), window, cx);
                    });
                }
                Pending::SelectAll => {
                    state.update(cx, |state, cx| state.select_all(window, cx));
                }
            }
        }

        if let Some(text) = self.pending_change.take()
            && let Some(callback) = self.on_change.clone()
        {
            callback(&text, window, cx);
        }

        if self.pending_submit {
            self.pending_submit = false;
            if let Some(callback) = self.on_submit.clone() {
                // Run after this render pass. A submit handler may read this very field back from
                // its model (the grid filter's Apply reads every value field, the pager's Enter
                // reads its page box), and an entity cannot be read while its own `render` borrow
                // is held. Deferring also lets a host that rewrites the field (the pager syncing
                // its page number) update it safely.
                window.defer(cx, move |window, cx| callback(window, cx));
            }
        }

        if self.pending_blur {
            self.pending_blur = false;
            if let Some(callback) = self.on_blur.clone() {
                callback(window, cx);
            }
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The element's listener runs inside this entity's own update, so a callback that reads or
        // rewrites the field (the pager's Escape restores the page number, its Up/Down steps the
        // page size) would be a re-entrant borrow and panic. Dispatch after the update instead,
        // exactly like `flush` does for submit.
        match event.keystroke.key.as_str() {
            "escape" => {
                if let Some(callback) = self.on_cancel.clone() {
                    window.defer(cx, move |window, cx| callback(window, cx));
                }
            }
            "tab" => {
                if let Some(callback) = self.on_tab.clone() {
                    let shift = event.keystroke.modifiers.shift;
                    window.defer(cx, move |window, cx| callback(shift, window, cx));
                }
            }
            "up" | "down" => {
                if let Some(callback) = self.on_arrow.clone() {
                    let down = event.keystroke.key == "down";
                    window.defer(cx, move |window, cx| callback(down, window, cx));
                }
            }
            _ => {}
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_state(window, cx);
        self.flush(window, cx);
        let _ = self.theme;
        let state = self.state.clone().expect("text input state");

        let mut input = Input::new(&state)
            .h_full()
            .with_size(self.size.unwrap_or(Size::Small))
            .bordered(!self.bare)
            .appearance(!self.bare)
            .focus_ring(false)
            .cleanable(self.clearable)
            .readonly(self.readonly)
            .text_size(px(self.text_size.unwrap_or(DEFAULT_TEXT_SIZE)));
        if self.masked {
            // The kit's own eye button flips the input state's masked presentation, so the value is
            // hidden again as soon as the user toggles it back or the field is reopened.
            input = input.mask_toggle();
        }
        if self.bare {
            // Blend into the cell: no inset, so the caret and text line up with the cell text.
            input = input.px(px(0.0)).py(px(0.0));
        }
        if let Some(icon) = self.icon {
            input = input.prefix(
                Icon::default()
                    .path(icon)
                    .text_color(rgb(self.icon_color.unwrap_or(self.theme.text_muted))),
            );
        }

        div()
            .size_full()
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Bounds, Point, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, size,
    };
    use std::cell::Cell;

    /// A field whose Up/Down presses are recorded, standing in for a list popup's search box.
    struct ArrowHarness {
        field: Entity<TextInput>,
    }

    impl Render for ArrowHarness {
        fn render(
            &mut self,
            _window: &mut Window,
            _cx: &mut Context<'_, Self>,
        ) -> impl IntoElement {
            div().size_full().p_2().child(self.field.clone())
        }
    }

    /// The kit input's own Ctrl+Z (bound in its `Input` key context) must reach the field, so a
    /// focused form cell undoes typing like the grid's in-place cell editor does.
    #[gpui_kit::test]
    fn ctrl_z_undoes_typing(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (handle, view) = cx.update(|cx| {
            let field = cx
                .new(|cx| TextInput::new(Theme::light(), "hello", TextInputOptions::default(), cx));
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| field.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("x");
        let after_typing = cx.update(|_window, cx| {
            view.read(cx)
                .field
                .read(cx)
                .current_text(cx)
                .unwrap_or_default()
        });
        cx.simulate_keystrokes("ctrl-z");
        let after_undo = cx.update(|_window, cx| {
            view.read(cx)
                .field
                .read(cx)
                .current_text(cx)
                .unwrap_or_default()
        });
        assert_eq!(after_typing, "xhello");
        assert_eq!(after_undo, "hello");
    }

    /// The type cell opens its field with the current value selected, so typing starts a new type
    /// instead of appending to the old one.
    #[gpui_kit::test]
    fn select_all_makes_the_next_keystroke_replace_the_value(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (handle, view) = cx.update(|cx| {
            let field = cx
                .new(|cx| TextInput::new(Theme::light(), "hello", TextInputOptions::default(), cx));
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| {
                field.focus_state(window, cx);
                field.select_all(cx);
            });
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("x");
        let after_typing = cx.update(|_window, cx| {
            view.read(cx)
                .field
                .read(cx)
                .current_text(cx)
                .unwrap_or_default()
        });
        assert_eq!(after_typing, "x");
    }

    /// The grid opens a read-only cell viewer so a substring of a result value can be selected
    /// and copied. A read-only input stays focusable and selectable but must never accept text.
    #[gpui_kit::test]
    fn a_readonly_field_keeps_its_text(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (handle, view) = cx.update(|cx| {
            let options = TextInputOptions {
                readonly: true,
                ..Default::default()
            };
            let field = cx.new(|cx| TextInput::new(Theme::light(), "TPCC261022402", options, cx));
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| field.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("x");
        cx.simulate_keystrokes("backspace");
        let text = cx.update(|_window, cx| {
            view.read(cx)
                .field
                .read(cx)
                .current_text(cx)
                .unwrap_or_default()
        });
        assert_eq!(text, "TPCC261022402");
    }

    /// A submit handler may read its own field. The grid's filter value boxes do exactly that when
    /// Enter applies the filter, and reading the entity while its `render` held the mutable borrow
    /// panicked and closed the app (issue #40). Submit is dispatched after the render pass, so the
    /// read is safe.
    #[gpui_kit::test]
    fn submit_can_read_its_own_field(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        cx.update(gpui_kit::init);
        let recorded: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let sink = recorded.clone();
        let slot: Rc<RefCell<Option<Entity<TextInput>>>> = Rc::new(RefCell::new(None));
        let slot_for_callback = slot.clone();
        let (handle, view) = cx.update(|cx| {
            let field = cx.new(|cx| {
                TextInput::new(Theme::light(), "abc", TextInputOptions::default(), cx).on_submit(
                    Rc::new(move |_window, cx| {
                        let field = slot_for_callback.borrow().clone().expect("field exists");
                        *sink.borrow_mut() = field.read(cx).current_text(cx);
                    }),
                )
            });
            *slot.borrow_mut() = Some(field.clone());
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| field.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        // The submit callback runs as a deferred effect, then may read the field again.
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(
            recorded.borrow().as_deref(),
            Some("abc"),
            "the submit callback should read the field without a re-entrant borrow"
        );
    }

    /// Escape may rewrite the field from its own `on_cancel` (the pager restores the current page
    /// number that way). The key listener runs inside the wrapper's own update, so the callback
    /// must be deferred or the nested update panics.
    #[gpui_kit::test]
    fn cancel_can_rewrite_its_own_field(cx: &mut TestAppContext) {
        use std::cell::RefCell;

        cx.update(gpui_kit::init);
        let slot: Rc<RefCell<Option<Entity<TextInput>>>> = Rc::new(RefCell::new(None));
        let slot_for_callback = slot.clone();
        let (handle, view) = cx.update(|cx| {
            let field = cx.new(|cx| {
                TextInput::new(Theme::light(), "typed", TextInputOptions::default(), cx).on_cancel(
                    Rc::new(move |_window, cx| {
                        let field = slot_for_callback.borrow().clone().expect("field exists");
                        field.update(cx, |field, cx| field.set_text("reset", cx));
                    }),
                )
            });
            *slot.borrow_mut() = Some(field.clone());
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| field.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let text = cx.update(|_window, cx| {
            view.read(cx)
                .field
                .read(cx)
                .current_text(cx)
                .unwrap_or_default()
        });
        assert_eq!(
            text, "reset",
            "the cancel callback should rewrite the field"
        );
    }

    /// Up/Down must reach the wrapper's `on_arrow`: the kit's single-line input handles the arrows
    /// itself, and the callback is what lets the type drop-down move its highlight with them.
    #[gpui_kit::test]
    fn arrow_keys_reach_the_on_arrow_callback(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let pressed: Rc<Cell<Vec<bool>>> = Rc::new(Cell::new(Vec::new()));
        let sink = pressed.clone();
        let (handle, view) = cx.update(|cx| {
            let field = cx.new(|cx| {
                TextInput::new(Theme::light(), "sql", TextInputOptions::default(), cx).on_arrow(
                    Rc::new(move |down, _window, _cx| {
                        let mut seen = sink.take();
                        seen.push(down);
                        sink.set(seen);
                    }),
                )
            });
            let view = cx.new(|_cx| ArrowHarness {
                field: field.clone(),
            });
            let (handle, _window) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Point::default(),
                        size: size(px(400.), px(200.)),
                    })),
                    ..Default::default()
                },
                cx,
                |_, _| view.clone(),
            )
            .expect("open test window");
            (handle, view)
        });
        let mut cx = VisualTestContext::from_window(handle, cx);
        // The inner gpui-kit state only exists after the first draw, and focus must go to it (the
        // wrapper forwards focus), which is what `focus_state` does.
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let field = view.read(cx).field.clone();
            field.update(cx, |field, cx| field.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("down up");
        assert_eq!(
            pressed.take(),
            vec![true, false],
            "Down then Up should reach the callback as (down, up)"
        );
    }
}
