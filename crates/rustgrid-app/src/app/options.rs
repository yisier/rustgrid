//! The Options window (设置): a separate OS window, opened from the titlebar's settings button.
//!
//! It hosts the 常规 page (the language selector, start-up/workspace behaviour and the data
//! directory where connections, queries, backups and the session are stored), the 外观 page (theme,
//! interface fonts and the panel Ctrl + wheel zoom), the 编辑器 page (a live preview, font family,
//! font size, the Ctrl + wheel zoom and the line-number / word-wrap toggles), the 表格 page (grid
//! display, save behaviour and table-designer options), the SQL 执行 page (statement limit and
//! stop-on-error), the 快捷键 page (every keyboard command) and 关于. Every page has its own
//! 恢复默认 button; the footer's 全部恢复默认 resets every page. Every edit is staged and only
//! applied on 确定, so 取消 discards them — and 确定 pushes the 编辑器 settings into the editors
//! that are already open instead of leaving them for the next tab. Like the Export/Import/User
//! windows, `AppView` owns the state and this module renders it; `AppView::sync_dialog` is not
//! involved.

use std::path::{Path, PathBuf};

use super::*;
use gpui_kit::component::switch::Switch;
use rfd::AsyncFileDialog;
use rustgrid_config::{ConfigError, PendingDataDir};

/// The sentinel combo value for "use the built-in default font".
const DEFAULT_FONT_VALUE: &str = "__default_font__";

/// The font-family rows for a dropdown: the default sentinel first, then every family installed
/// on this machine (as the platform reports it, sorted and deduplicated by GPUI). A saved family
/// that is no longer installed is kept as an extra row so the field still shows the configured
/// value instead of appearing blank; the label says it is missing.
fn font_family_options(
    installed: &[String],
    default_label: &str,
    selected: &str,
) -> Vec<ComboOption> {
    let mut options = Vec::with_capacity(installed.len() + 2);
    options.push(ComboOption::new(
        DEFAULT_FONT_VALUE,
        default_label.to_string(),
    ));
    options.extend(
        installed
            .iter()
            .map(|family| ComboOption::new(family.clone(), family.clone())),
    );
    if !selected.is_empty() && !installed.iter().any(|family| family == selected) {
        options.push(ComboOption::new(
            selected.to_string(),
            t!("options.font.not_installed", family = selected).to_string(),
        ));
    }
    options
}

/// The font sizes offered by the editor size dropdown, in px. Also the ladder the query editor's
/// Ctrl + wheel zoom steps along (see `AppView::zoom_editor_font`).
pub(super) const EDITOR_FONT_SIZES: &[u32] = &[10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24];

/// The SQL sample shown in the editor page's live preview.
const EDITOR_PREVIEW_SQL: &str = "SELECT u.id, u.name\nFROM users u\nORDER BY u.id LIMIT 5;";

/// The languages dropdown offers, in display order.
const LANGUAGE_SETTINGS: [LanguageSetting; 6] = [
    LanguageSetting::ZhCn,
    LanguageSetting::ZhTw,
    LanguageSetting::En,
    LanguageSetting::Ja,
    LanguageSetting::Ko,
    LanguageSetting::Ru,
];

fn language_label(setting: LanguageSetting) -> String {
    match setting {
        LanguageSetting::En => "English".to_string(),
        LanguageSetting::ZhCn => "简体中文".to_string(),
        LanguageSetting::ZhTw => "繁體中文".to_string(),
        LanguageSetting::Ja => "日本語".to_string(),
        LanguageSetting::Ko => "한국어".to_string(),
        LanguageSetting::Ru => "Русский".to_string(),
    }
}

/// The selectable languages as combo rows, keyed by locale code.
fn language_options() -> Vec<ComboOption> {
    LANGUAGE_SETTINGS
        .into_iter()
        .map(|setting| ComboOption::new(setting.locale(), language_label(setting)))
        .collect()
}

fn language_from_locale(locale: &str) -> LanguageSetting {
    LANGUAGE_SETTINGS
        .into_iter()
        .find(|setting| setting.locale() == locale)
        .unwrap_or_default()
}

/// The theme dropdown's rows, using the titlebar menu's labels.
fn theme_options() -> Vec<ComboOption> {
    vec![
        ComboOption::new("system", t!("theme.follow_system").to_string()),
        ComboOption::new("light", t!("theme.light_mode").to_string()),
        ComboOption::new("dark", t!("theme.dark_mode").to_string()),
    ]
}

fn theme_value(setting: ThemeSetting) -> &'static str {
    match setting {
        ThemeSetting::System => "system",
        ThemeSetting::Light => "light",
        ThemeSetting::Dark => "dark",
    }
}

fn theme_from_value(value: &str) -> ThemeSetting {
    match value {
        "light" => ThemeSetting::Light,
        "dark" => ThemeSetting::Dark,
        _ => ThemeSetting::System,
    }
}

/// The 关于 page's update sources: the GitHub release page and its CNB mirror. Both serve the same
/// manifest.
fn update_source_options() -> Vec<ComboOption> {
    vec![
        ComboOption::new(UpdateSource::Github.value(), "GitHub"),
        ComboOption::new(UpdateSource::Cnb.value(), "CNB"),
    ]
}

fn font_option_value(family: &str) -> String {
    if family.is_empty() {
        DEFAULT_FONT_VALUE.to_string()
    } else {
        family.to_string()
    }
}

fn font_from_value(value: &str) -> String {
    if value == DEFAULT_FONT_VALUE {
        String::new()
    } else {
        value.to_string()
    }
}

fn editor_size_options() -> Vec<ComboOption> {
    EDITOR_FONT_SIZES
        .iter()
        .map(|size| ComboOption::new(size.to_string(), format!("{size}px")))
        .collect()
}

/// The combo value for a panel font size: the shortest exact spelling (`12`, not `12.0`).
fn panel_size_value(size: f32) -> String {
    if size.fract() == 0.0 {
        format!("{size:.0}")
    } else {
        size.to_string()
    }
}

fn panel_size_options() -> Vec<ComboOption> {
    super::UI_FONT_SIZES
        .iter()
        .map(|size| ComboOption::new(panel_size_value(*size), format!("{size}px")))
        .collect()
}

/// A panel font-family dropdown whose selection stages `set`.
fn panel_font_combo(
    cx: &mut Context<'_, AppView>,
    theme: Theme,
    installed: &[String],
    selected: &str,
    set: impl Fn(&mut AppView, String) + 'static,
) -> Entity<ComboBox> {
    let weak = cx.weak_entity();
    let options = font_family_options(installed, t!("options.font.default").as_ref(), selected);
    let selected = font_option_value(selected);
    cx.new(|cx| {
        ComboBox::new(theme, options, selected, 200.0, cx)
            .full_width()
            .on_select(Rc::new(move |value, _window, cx| {
                let family = font_from_value(value);
                let _ = weak.update(cx, |app, cx| {
                    set(app, family);
                    cx.notify();
                });
            }))
    })
}

/// A panel font-size dropdown whose selection stages `set`.
fn panel_size_combo(
    cx: &mut Context<'_, AppView>,
    theme: Theme,
    selected: f32,
    set: impl Fn(&mut AppView, f32) + 'static,
) -> Entity<ComboBox> {
    let weak = cx.weak_entity();
    let selected = panel_size_value(selected);
    cx.new(|cx| {
        ComboBox::new(theme, panel_size_options(), selected, 120.0, cx)
            .field_width(88.0)
            .on_select(Rc::new(move |value, _window, cx| {
                let size = value
                    .parse()
                    .unwrap_or(rustgrid_config::DEFAULT_NAV_FONT_SIZE);
                let _ = weak.update(cx, |app, cx| {
                    set(app, size);
                    cx.notify();
                });
            }))
    })
}

fn resolve_editor_font(family: &str) -> String {
    if family.is_empty() {
        super::default_editor_font().to_string()
    } else {
        family.to_string()
    }
}

/// A failed data-directory move. It stays typed until it reaches the UI, so the directory
/// conflicts get a translated message instead of the config store's English one.
enum DataDirMoveFailure {
    Conflict(String),
    Nested,
    OutsideHome,
    Other(String),
}

impl From<ConfigError> for DataDirMoveFailure {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::DataDirConflict(path) => Self::Conflict(path),
            ConfigError::DataDirNested => Self::Nested,
            ConfigError::DataDirOutsideHome => Self::OutsideHome,
            other => Self::Other(other.to_string()),
        }
    }
}

impl DataDirMoveFailure {
    fn message(self) -> String {
        match self {
            Self::Conflict(path) => t!("options.data.err_conflict", path = path).to_string(),
            Self::Nested => t!("options.data.err_nested").to_string(),
            Self::OutsideHome => t!("options.data.err_outside_home").to_string(),
            Self::Other(error) => t!("options.data.move_failed", error = error).to_string(),
        }
    }
}

/// The widest the settings column grows on a wide window. The reference layout keeps the
/// controls in one readable column instead of stretching them across the whole pane.
const OPTIONS_CONTENT_WIDTH: f32 = 620.0;

/// A small, muted section heading above a settings card.
pub(super) fn section_label(theme: Theme, label: String) -> impl IntoElement {
    div()
        .flex_none()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.text_muted))
        .child(label)
}

/// The bordered card that groups related setting rows. A row's own bottom divider supplies the
/// separation inside; `overflow_hidden` keeps that divider inside the rounded corners.
pub(super) fn settings_card(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .rounded(px(8.0))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.dialog_face))
        .overflow_hidden()
}

/// One setting row: the title on the left, its control on the right. `divider` draws the hairline
/// to the next row; the last row of a card passes `false`.
///
/// The row deliberately carries no description line: the Options window stays compact and every
/// option's meaning is documented on the website's Settings page (`site/guide/settings.md`).
pub(super) fn setting_row(
    id: &'static str,
    theme: Theme,
    title: String,
    _hint: Option<String>,
    control: AnyElement,
    divider: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_4()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .when(divider, move |row| {
            row.border_b_1().border_color(rgb(theme.border))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(theme.text))
                        .child(title),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .flex_none()
                .child(control),
        )
}

/// A setting row whose control is a switch. The row owns the click (the switch is an inert
/// indicator), so the whole line toggles and the control only reflects the state.
pub(super) fn toggle_row(
    theme: Theme,
    id: &'static str,
    title: String,
    hint: Option<String>,
    checked: bool,
    divider: bool,
) -> Stateful<Div> {
    setting_row(
        id,
        theme,
        title,
        hint,
        Switch::new(SharedString::from(format!("{id}-switch")))
            .checked(checked)
            .with_size(gpui_kit::component::Size::Small)
            .tab_stop(false)
            .into_any_element(),
        divider,
    )
    .cursor_pointer()
}

/// A row's font family and size dropdowns, kept at the same widths on every page.
fn font_controls(font: AnyElement, size: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_none()
        .child(div().w(px(190.0)).flex_none().child(font))
        .child(div().w(px(88.0)).flex_none().child(size))
        .into_any_element()
}

/// The root view of the Options OS window. It re-renders whenever `AppView` changes.
pub(super) struct OptionsWindow {
    app: WeakEntity<AppView>,
    _subscription: Subscription,
}

impl OptionsWindow {
    pub(super) fn new(
        app: WeakEntity<AppView>,
        app_entity: &Entity<AppView>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subscription = cx.observe(app_entity, |_, _, cx| cx.notify());
        Self {
            app,
            _subscription: subscription,
        }
    }
}

impl Render for OptionsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div().into_any_element();
        };
        app.update(cx, |app, cx| app.options_window_contents(window, cx))
    }
}

impl AppView {
    /// Open the Options window, or raise it if it is already open.
    pub(super) fn open_options(&mut self, cx: &mut Context<'_, Self>) {
        if self.options_window.is_some() {
            self.focus_options_window(cx);
            return;
        }
        self.options_language = self.language;
        self.options_theme = self.theme_setting;
        self.options_section = OptionsSection::General;
        self.options_editor_font_family = self.editor_font_family.clone();
        self.options_editor_font_size = self.editor_font_size;
        self.options_nav_font_family = self.nav_font_family.clone();
        self.options_nav_font_size = self.nav_font_size;
        self.options_main_font_family = self.main_font_family.clone();
        self.options_main_font_size = self.main_font_size;
        self.options_grid_font_family = self.grid_font_family.clone();
        self.options_grid_font_size = self.grid_font_size;
        self.options_ui_ctrl_wheel_zoom = self.ui_ctrl_wheel_zoom;
        self.options_editor_line_numbers = self.editor_line_numbers;
        self.options_editor_word_wrap = self.editor_word_wrap;
        self.options_editor_ctrl_wheel_zoom = self.editor_ctrl_wheel_zoom;
        self.options_grid_show_comments = self.grid_show_comments;
        self.options_grid_show_types = self.grid_show_types;
        self.options_grid_show_defaults = self.designer_show_defaults;
        self.options_grid_auto_save = self.grid_auto_save;
        self.options_shortcuts = self.shortcuts.clone();
        self.options_preserve_object_search = self.preserve_object_search;
        self.options_restore_session = self.restore_session;
        self.options_single_click_open = self.single_click_open;
        self.options_tree_group_schemas = self.tree_group_schemas;
        self.options_stop_on_error = self.stop_on_error;
        self.options_update_source = self.update_source;
        self.options_data_dir = self.config.root().display().to_string();
        self.options_data_dir_error = None;
        self.options_data_dir_moving = false;
        self.options_data_dir_close = false;
        self.set_options_max_statements(self.max_statements_per_run.to_string(), cx);
        self.recording_shortcut = None;
        self.ensure_shortcut_search(cx);
        self.ensure_language_combo(cx);
        self.ensure_theme_combo(cx);
        // Re-enumerate on every open: fonts may have been installed since the last time, and a
        // saved family may have disappeared. The synced dropdowns then show the applied values
        // (including after a cancelled edit) and the current set of installed families.
        self.options_font_families = cx.text_system().all_font_names();
        self.ensure_editor_combos(cx);
        self.sync_editor_combos(cx);
        self.ensure_update_source_combo(cx);
        self.sync_update_source_combo(cx);
        self.ensure_data_dir_input(cx);
        self.set_options_data_dir(self.options_data_dir.clone(), cx);
        let weak = cx.weak_entity();
        let app_entity = cx.entity();
        let focus = self.options_focus.clone();
        let title = t!("options.title").to_string();
        cx.defer(move |cx: &mut App| {
            let Some(_app) = weak.upgrade() else {
                return;
            };
            let bounds = Bounds::centered(None, size(px(860.0), px(620.0)), cx);
            let view_weak = weak.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Below this the font controls no longer fit beside their labels.
                    window_min_size: Some(size(px(720.0), px(480.0))),
                    ..ui::window_options(title)
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    crate::win_resize::install(window);
                    // `open_window` does not raise what it opens, so the window can otherwise
                    // appear behind the main window.
                    window.activate_window();
                    let view = cx.new(|cx| OptionsWindow::new(view_weak.clone(), &app_entity, cx));
                    let root = cx.new(|cx| gpui_kit::component::Root::new(view, window, cx));
                    // Focus the window root so ESC reaches its handler before any control is
                    // focused.
                    window.focus(&focus, cx);
                    root
                },
            );
            store_opened_window(weak.clone(), opened, cx, |app, handle| {
                app.options_window = Some(handle);
            });
        });
    }

    /// Raise the already-open Options window.
    fn focus_options_window(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.options_window {
            let _ = handle.update(cx, |_, window, _| {
                window.activate_window();
                window.refresh();
            });
        }
    }

    /// Close the Options window (called from its footer/ESC, where the window is at hand).
    pub(super) fn close_options(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        // A data-directory move cannot be cancelled safely: let it finish first, then close.
        if self.options_data_dir_moving {
            return;
        }
        // A 更新源 pick is only saved by 应用 / 确定. Closing without applying discards it, so the
        // check it started must not keep describing the discarded host: re-check the saved source.
        if self.options_update_source != self.update_source {
            self.options_update_source = self.update_source;
            self.start_update_check(false, true, cx);
        }
        self.options_window = None;
        window.remove_window();
        cx.notify();
    }

    fn ensure_language_combo(&mut self, cx: &mut Context<'_, Self>) {
        if self.language_combo.is_some() {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let combo = cx.new(|cx| {
            ComboBox::new(theme, language_options(), self.language.locale(), 220.0, cx)
                // The language picker is the only setting on this page whose value is a full
                // sentence-like label; give it a slightly taller field than the compact 20px
                // default so the selected name is comfortable to read.
                .field_width(170.0)
                .height(28.0)
                .text_size(12.5)
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.options_language = language_from_locale(value);
                        cx.notify();
                    });
                }))
        });
        self.language_combo = Some(combo);
    }

    /// Build the 常规 page's theme dropdown on the first open, mirroring `ensure_language_combo`.
    /// It stages the same setting the titlebar's theme menu switches, so 取消 leaves both alone.
    fn ensure_theme_combo(&mut self, cx: &mut Context<'_, Self>) {
        if self.theme_combo.is_some() {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let selected = theme_value(self.options_theme);
        let combo = cx.new(|cx| {
            ComboBox::new(theme, theme_options(), selected, 170.0, cx)
                .field_width(170.0)
                .height(28.0)
                .text_size(12.5)
                .searchable(false)
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.options_theme = theme_from_value(value);
                        cx.notify();
                    });
                }))
        });
        self.theme_combo = Some(combo);
    }

    /// Build the 关于 page's 更新源 dropdown on the first Options open, mirroring
    /// `ensure_language_combo`. The choice is staged like every other Options setting and only
    /// persisted on 确定, but picking another source re-checks at once so the status line describes
    /// the host now selected instead of the previous check's.
    fn ensure_update_source_combo(&mut self, cx: &mut Context<'_, Self>) {
        if self.update_source_combo.is_some() {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let selected = self.options_update_source.value();
        let combo = cx.new(|cx| {
            ComboBox::new(theme, update_source_options(), selected, 160.0, cx)
                .field_width(120.0)
                .height(28.0)
                .text_size(12.5)
                // Only GitHub and CNB: a search box over two rows is one click of friction.
                .searchable(false)
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        let source = UpdateSource::from_value(value);
                        if app.options_update_source != source {
                            app.options_update_source = source;
                            // The dropdown sits right above the status; a switch must not leave
                            // the previous source's "up to date" line claiming to be this one's.
                            app.start_update_check(true, true, cx);
                        }
                        cx.notify();
                    });
                }))
        });
        self.update_source_combo = Some(combo);
    }

    /// Point the 更新源 dropdown at the staged value; the entity outlives 取消, so a reopened
    /// Options window must not show the discarded choice.
    pub(super) fn sync_update_source_combo(&mut self, cx: &mut Context<'_, Self>) {
        let Some(combo) = self.update_source_combo.clone() else {
            return;
        };
        let selected = self.options_update_source.value().to_string();
        combo.update(cx, |combo, cx| combo.set_selected(selected, cx));
    }

    /// Build the 快捷键 page's search box on the first open; its text filters the command list by
    /// label, command id or bound keystroke.
    fn ensure_shortcut_search(&mut self, cx: &mut Context<'_, Self>) {
        self.options_shortcut_filter.clear();
        if let Some(search) = self.options_shortcut_search.clone() {
            search.update(cx, |input, cx| input.set_text("", cx));
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let search = cx.new(move |cx| {
            TextInput::new(
                theme,
                "",
                TextInputOptions {
                    placeholder: t!("keymap.search").to_string().into(),
                    icon: Some("icons/search.svg"),
                    clearable: true,
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    app.options_shortcut_filter = text.to_string();
                    cx.notify();
                });
            }))
        });
        self.options_shortcut_search = Some(search);
    }

    /// Build the editor and panel font dropdowns on the first open, mirroring
    /// `ensure_language_combo`.
    fn ensure_editor_combos(&mut self, cx: &mut Context<'_, Self>) {
        let theme = self.theme;
        if self.editor_font_combo.is_none() {
            let weak = cx.weak_entity();
            let selected = font_option_value(&self.options_editor_font_family);
            let options = font_family_options(
                &self.options_font_families,
                t!("options.editor.font_default").as_ref(),
                &self.options_editor_font_family,
            );
            let combo = cx.new(|cx| {
                ComboBox::new(theme, options, selected, 200.0, cx)
                    .full_width()
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| {
                            app.options_editor_font_family = font_from_value(value);
                            cx.notify();
                        });
                    }))
            });
            self.editor_font_combo = Some(combo);
        }
        if self.editor_size_combo.is_none() {
            let weak = cx.weak_entity();
            let selected = self.options_editor_font_size.to_string();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, editor_size_options(), selected, 120.0, cx)
                    .field_width(88.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let size = value.parse().unwrap_or(DEFAULT_EDITOR_FONT_SIZE);
                        let _ = weak.update(cx, |app, cx| {
                            app.options_editor_font_size = size;
                            cx.notify();
                        });
                    }))
            });
            self.editor_size_combo = Some(combo);
        }
        if self.nav_font_combo.is_none() {
            let combo = panel_font_combo(
                cx,
                theme,
                &self.options_font_families,
                &self.options_nav_font_family,
                |app, family| app.options_nav_font_family = family,
            );
            self.nav_font_combo = Some(combo);
        }
        if self.nav_size_combo.is_none() {
            self.nav_size_combo = Some(panel_size_combo(
                cx,
                theme,
                self.options_nav_font_size,
                |app, size| app.options_nav_font_size = size,
            ));
        }
        if self.main_font_combo.is_none() {
            let combo = panel_font_combo(
                cx,
                theme,
                &self.options_font_families,
                &self.options_main_font_family,
                |app, family| app.options_main_font_family = family,
            );
            self.main_font_combo = Some(combo);
        }
        if self.main_size_combo.is_none() {
            self.main_size_combo = Some(panel_size_combo(
                cx,
                theme,
                self.options_main_font_size,
                |app, size| app.options_main_font_size = size,
            ));
        }
        if self.grid_font_combo.is_none() {
            let combo = panel_font_combo(
                cx,
                theme,
                &self.options_font_families,
                &self.options_grid_font_family,
                |app, family| app.options_grid_font_family = family,
            );
            self.grid_font_combo = Some(combo);
        }
        if self.grid_size_combo.is_none() {
            self.grid_size_combo = Some(panel_size_combo(
                cx,
                theme,
                self.options_grid_font_size,
                |app, size| app.options_grid_font_size = size,
            ));
        }
    }

    pub(super) fn sync_language_combo(&mut self, cx: &mut Context<'_, Self>) {
        let Some(combo) = self.language_combo.clone() else {
            return;
        };
        let selected = self.options_language.locale().to_string();
        combo.update(cx, |combo, cx| {
            combo.set_options(language_options(), cx);
            combo.set_selected(selected, cx);
        });
    }

    /// Keep the theme dropdown's labels (the UI language can change while Options is open) and its
    /// staged selection in step with `options_theme`.
    pub(super) fn sync_theme_combo(&mut self, cx: &mut Context<'_, Self>) {
        let Some(combo) = self.theme_combo.clone() else {
            return;
        };
        let selected = theme_value(self.options_theme).to_string();
        combo.update(cx, |combo, cx| {
            combo.set_options(theme_options(), cx);
            combo.set_selected(selected, cx);
        });
    }

    /// Keep the editor dropdowns' rows and selection in step with the staged settings.
    pub(super) fn sync_editor_combos(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(combo) = self.editor_font_combo.clone() {
            let selected = font_option_value(&self.options_editor_font_family);
            let options = font_family_options(
                &self.options_font_families,
                t!("options.editor.font_default").as_ref(),
                &self.options_editor_font_family,
            );
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.editor_size_combo.clone() {
            let selected = self.options_editor_font_size.to_string();
            combo.update(cx, |combo, cx| {
                combo.set_options(editor_size_options(), cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.nav_font_combo.clone() {
            let selected = font_option_value(&self.options_nav_font_family);
            let options = font_family_options(
                &self.options_font_families,
                t!("options.font.default").as_ref(),
                &self.options_nav_font_family,
            );
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.nav_size_combo.clone() {
            let selected = panel_size_value(self.options_nav_font_size);
            combo.update(cx, |combo, cx| {
                combo.set_options(panel_size_options(), cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.main_font_combo.clone() {
            let selected = font_option_value(&self.options_main_font_family);
            let options = font_family_options(
                &self.options_font_families,
                t!("options.font.default").as_ref(),
                &self.options_main_font_family,
            );
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.main_size_combo.clone() {
            let selected = panel_size_value(self.options_main_font_size);
            combo.update(cx, |combo, cx| {
                combo.set_options(panel_size_options(), cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.grid_font_combo.clone() {
            let selected = font_option_value(&self.options_grid_font_family);
            let options = font_family_options(
                &self.options_font_families,
                t!("options.font.default").as_ref(),
                &self.options_grid_font_family,
            );
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if let Some(combo) = self.grid_size_combo.clone() {
            let selected = panel_size_value(self.options_grid_font_size);
            combo.update(cx, |combo, cx| {
                combo.set_options(panel_size_options(), cx);
                combo.set_selected(selected, cx);
            });
        }
    }

    /// Build the 数据 page's path field on the first open.
    fn ensure_data_dir_input(&mut self, cx: &mut Context<'_, Self>) {
        if self.options_data_dir_input.is_some() {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let text = self.options_data_dir.clone();
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                text,
                TextInputOptions {
                    placeholder: t!("options.data.directory").to_string().into(),
                    icon: Some("icons/folder.svg"),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    app.options_data_dir = text.to_string();
                    app.options_data_dir_error = None;
                    cx.notify();
                });
            }))
        });
        self.options_data_dir_input = Some(input);
    }

    /// Stage a data directory (from the field or the folder picker) and clear any old error.
    fn set_options_data_dir(&mut self, value: String, cx: &mut Context<'_, Self>) {
        self.options_data_dir = value.clone();
        self.options_data_dir_error = None;
        if let Some(input) = self.options_data_dir_input.clone() {
            input.update(cx, |input, cx| input.set_text(value, cx));
        }
        cx.notify();
    }

    /// Whether the staged 数据 page directory differs from the active one. An empty field counts
    /// as changed so 应用 / 确定 can report it instead of silently ignoring it.
    fn options_data_dir_changed(&self) -> bool {
        let target = self.options_data_dir.trim();
        target.is_empty() || Path::new(target) != self.config.root()
    }

    /// Open the native folder picker for the 数据 page.
    fn browse_data_dir(&mut self, cx: &mut Context<'_, Self>) {
        if self.options_data_dir_moving {
            return;
        }
        let start = self.options_data_dir.trim().to_string();
        let title = t!("options.data.directory").to_string();
        cx.spawn(async move |this, cx| {
            let mut dialog = AsyncFileDialog::new().set_title(title);
            if !start.is_empty() && Path::new(&start).is_dir() {
                dialog = dialog.set_directory(&start);
            }
            let Some(handle) = dialog.pick_folder().await else {
                return;
            };
            let directory = handle.path().to_string_lossy().into_owned();
            let _ = this.update(cx, move |app, cx| app.set_options_data_dir(directory, cx));
        })
        .detach();
    }

    fn restore_default_data_dir(&mut self, cx: &mut Context<'_, Self>) {
        self.set_options_data_dir(self.config.home().display().to_string(), cx);
    }

    pub(super) fn choose_queries_dir(&mut self, cx: &mut Context<'_, Self>) {
        let weak = cx.weak_entity();
        let config = self.config.clone();
        let runtime = self.runtime.clone();
        let has_queries = !self.query_files.is_empty();
        cx.spawn(async move |_, cx| {
            let Some(folder) = AsyncFileDialog::new()
                .set_title(t!("query.folder.title"))
                .pick_folder()
                .await
            else {
                return;
            };
            let path = folder.path().to_path_buf();
            let old = config.queries_dir();
            let should_copy = if has_queries && old.exists() {
                rfd::AsyncMessageDialog::new()
                    .set_title(t!("query.folder.title"))
                    .set_description(
                        t!(
                            "query.folder.copy_prompt",
                            path = path.display().to_string()
                        )
                        .to_string(),
                    )
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    .await
                    == rfd::MessageDialogResult::Yes
            } else {
                false
            };
            let copied = if should_copy {
                match runtime
                    .spawn_blocking({
                        let config = config.clone();
                        let path = path.clone();
                        move || config.copy_queries_to(&path)
                    })
                    .await
                {
                    Ok(Ok(counts)) => Some(counts),
                    Ok(Err(error)) => {
                        let _ = weak.update(cx, |app, cx| {
                            app.error_dialog = Some(error.to_string());
                            cx.notify();
                        });
                        return;
                    }
                    Err(error) => {
                        let _ = weak.update(cx, |app, cx| {
                            app.error_dialog = Some(error.to_string());
                            cx.notify();
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let _ = weak.update(cx, |app, cx| {
                app.set_queries_dir(Some(path), cx);
                if let Some((copied, skipped)) = copied {
                    app.toast(
                        ToastKind::Success,
                        t!(
                            "query.folder.copy_result",
                            copied = copied,
                            skipped = skipped
                        )
                        .to_string(),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn set_queries_dir(&mut self, path: Option<PathBuf>, cx: &mut Context<'_, Self>) {
        if let Some(path) = path.as_ref()
            && let Err(error) = std::fs::create_dir_all(path)
        {
            self.error_dialog = Some(error.to_string());
            cx.notify();
            return;
        }
        if let Some(path) = path.as_ref() {
            let probe = path.join(format!(".rustgrid-write-check-{}", std::process::id()));
            if let Err(error) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)
            {
                self.error_dialog = Some(error.to_string());
                cx.notify();
                return;
            }
            let _ = std::fs::remove_file(probe);
        }
        self.queries_dir = path;
        self.persist_settings();
        self.refresh_query_files(cx);
        cx.notify();
    }

    /// Apply the footer's 应用 / 确定. A staged data-directory change moves the user data on the
    /// blocking pool first, because the backup tree can be large; the other settings are applied
    /// once the store has been re-rooted.
    fn apply_options_or_move(
        &mut self,
        close: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.options_data_dir_moving {
            return;
        }
        if !self.options_data_dir_changed() {
            if self.apply_options(window, cx) && close {
                self.close_options(window, cx);
            }
            return;
        }
        let target = self.options_data_dir.trim().to_string();
        if target.is_empty() {
            self.options_data_dir_error = Some(t!("options.data.empty").to_string());
            cx.notify();
            return;
        }
        // A backup/restore/dump run writes under the current data directory from its own task;
        // moving that directory underneath it would leave the in-flight file behind.
        if self.backup_run_in_progress() {
            self.options_data_dir_error = Some(t!("options.data.busy").to_string());
            cx.notify();
            return;
        }
        self.options_data_dir_moving = true;
        self.options_data_dir_close = close;
        self.options_data_dir_error = None;
        cx.notify();
        let config = self.config.clone();
        let runtime = self.runtime.clone();
        let old_root = self.config.root().to_path_buf();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || config.copy_data_dir(target))
                .await;
            let result = match result {
                Ok(Ok(pending)) => Ok(pending),
                Ok(Err(error)) => Err(DataDirMoveFailure::from(error)),
                Err(error) => Err(DataDirMoveFailure::Other(error.to_string())),
            };
            let _ = this.update(cx, move |app, cx| {
                app.finish_data_dir_move(result, old_root, cx)
            });
        })
        .detach();
    }

    /// The store has been re-rooted (or the move failed): refresh the paths that were resolved
    /// against the old directory, then apply the remaining staged settings.
    fn finish_data_dir_move(
        &mut self,
        result: Result<PendingDataDir, DataDirMoveFailure>,
        old_root: PathBuf,
        cx: &mut Context<'_, Self>,
    ) {
        self.options_data_dir_moving = false;
        // `finish` reconciles edits made while the copy ran and writes the pointer. It runs here,
        // on the UI thread, so nothing can be edited between the reconcile and the switch.
        let result = match result {
            Ok(pending) => pending.finish().map_err(DataDirMoveFailure::from),
            Err(error) => Err(error),
        };
        let store = match result {
            Ok(store) => store,
            Err(error) => {
                self.options_data_dir_error = Some(error.message());
                self.options_data_dir_close = false;
                cx.notify();
                return;
            }
        };
        self.config = Arc::new(store);
        let new_root = self.config.root().to_path_buf();
        let moved_query_dir = self
            .queries_dir
            .as_ref()
            .and_then(|path| path.strip_prefix(&old_root).ok())
            .map(|relative| new_root.join(relative));
        if let Some(path) = moved_query_dir {
            self.queries_dir = Some(path);
            self.persist_settings();
        }
        self.options_data_dir = new_root.display().to_string();
        self.options_data_dir_error = None;
        if let Some(input) = self.options_data_dir_input.clone() {
            let path = self.options_data_dir.clone();
            input.update(cx, |input, cx| input.set_text(path, cx));
        }
        // Open query tabs keep the absolute `.sql` path they were bound to; move it with the data.
        for tab in &mut self.queries {
            if let Some(path) = tab.saved_path.as_ref()
                && let Ok(relative) = path.strip_prefix(&old_root)
            {
                tab.saved_path = Some(new_root.join(relative));
            }
        }
        self.refresh_query_files(cx);
        // The list selection is keyed by the old absolute `.sql` paths.
        self.query_selection = ListSelection::default();
        self.saved_query_selected = None;
        // The backup list stores absolute paths and the clipboard may point at a moved file.
        self.refresh_backups(cx);
        self.backup_clipboard = None;
        let close = std::mem::take(&mut self.options_data_dir_close);
        cx.notify();
        self.apply_after_data_move(close, cx);
    }

    /// Finish an applied data-directory move with the Options window that is still open.
    fn apply_after_data_move(&mut self, close: bool, cx: &mut Context<'_, Self>) {
        let Some(handle) = self.options_window else {
            return;
        };
        let weak = cx.weak_entity();
        // Read the window from the Options window's own update, outside this AppView update. A
        // nested `weak.update` here would borrow AppView twice (the tree-row pitfall).
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |app, cx| {
                    if app.apply_options(window, cx) && close {
                        app.close_options(window, cx);
                    }
                });
            });
        });
    }

    fn apply_options(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> bool {
        self.editor_font_family = self.options_editor_font_family.clone();
        self.editor_font_size = self.options_editor_font_size;
        self.nav_font_family = self.options_nav_font_family.clone();
        self.nav_font_size = self.options_nav_font_size;
        self.main_font_family = self.options_main_font_family.clone();
        self.main_font_size = self.options_main_font_size;
        self.grid_font_family = self.options_grid_font_family.clone();
        self.grid_font_size = self.options_grid_font_size;
        self.ui_ctrl_wheel_zoom = self.options_ui_ctrl_wheel_zoom;
        self.tree_pane.update(cx, |_, cx| cx.notify());
        for grid in &self.grids {
            grid.update(cx, |_, cx| cx.notify());
        }
        self.editor_line_numbers = self.options_editor_line_numbers;
        self.editor_word_wrap = self.options_editor_word_wrap;
        self.editor_ctrl_wheel_zoom = self.options_editor_ctrl_wheel_zoom;
        self.grid_show_comments = self.options_grid_show_comments;
        self.grid_show_types = self.options_grid_show_types;
        self.designer_show_defaults = self.options_grid_show_defaults;
        for design in &self.designs {
            design.update(cx, |_, cx| cx.notify());
        }
        self.grid_auto_save = self.options_grid_auto_save;
        self.shortcuts = self.options_shortcuts.clone();
        self.preserve_object_search = self.options_preserve_object_search;
        self.restore_session = self.options_restore_session;
        self.single_click_open = self.options_single_click_open;
        if self.options_tree_group_schemas != self.tree_group_schemas {
            self.set_tree_group_schemas(self.options_tree_group_schemas, cx);
        }
        self.stop_on_error = self.options_stop_on_error;
        self.update_source = self.options_update_source;
        // The 编辑器 settings reach the editors that are already open, not only the next one: the
        // font is rendered from the wrapper's options every frame, and 显示行号 / 自动换行 are
        // pushed into each editor's state here.
        self.apply_editor_display_settings(window, cx);
        // An empty or invalid entry keeps the current limit.
        if let Ok(limit) = self.options_max_statements.trim().parse::<u32>() {
            self.max_statements_per_run = limit;
        }
        self.recording_shortcut = None;
        // Re-bind every command: the previously bound keystrokes are shadowed by a `NoAction`
        // so a changed or cleared shortcut stops firing.
        self.bound_keys = keymap::bind_keymap(cx, &self.shortcuts, &self.bound_keys);
        let theme = self.options_theme;
        self.set_theme(theme, cx);
        let language = self.options_language;
        self.set_language(language, cx);
        self.persist_settings();
        cx.notify();
        true
    }

    /// One entry of the left navigation: an icon and the page name in a rounded pill. The active
    /// page keeps a filled pill, exactly like the reference layout; the others only tint on hover.
    fn options_nav_item(
        &self,
        id: &'static str,
        icon: &'static str,
        label: String,
        active: bool,
    ) -> Stateful<Div> {
        let theme = self.theme;
        let text = if active { theme.text } else { theme.text_muted };
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .flex_none()
            .cursor_pointer()
            .text_size(px(12.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(rgb(text))
            .when(active, move |style| style.bg(rgb(theme.button_hover_bg)))
            .when(!active, move |style| {
                style.hover(move |style| style.bg(rgba((theme.text << 8) | 0x0d)))
            })
            .child(
                svg()
                    .path(icon)
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_none()
                    .text_color(rgb(if active { theme.text } else { theme.text_muted })),
            )
            .child(label)
    }

    fn language_combo(&self, _cx: &mut Context<'_, Self>) -> AnyElement {
        match self.language_combo.clone() {
            Some(combo) => combo.into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn editor_font_combo(&self) -> AnyElement {
        match self.editor_font_combo.clone() {
            Some(combo) => combo.into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn editor_size_combo(&self) -> AnyElement {
        match self.editor_size_combo.clone() {
            Some(combo) => combo.into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn combo_element(combo: &Option<Entity<ComboBox>>) -> AnyElement {
        match combo.clone() {
            Some(combo) => combo.into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// The Options window's contents: a titlebar, the left nav, the active page and the footer.
    pub(super) fn options_window_contents(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let radii = ui::window_radii(window, cx);
        // The shortcuts page keeps its search box fixed and scrolls only the command list, so it
        // owns its scrolling; every other page scrolls as one column.
        let pane = if self.options_section == OptionsSection::Shortcuts {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .h_full()
                .bg(rgb(theme.dialog_bg))
                .child(self.options_page(cx))
                .into_any_element()
        } else {
            div()
                .id("options-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .h_full()
                .overflow_y_scroll()
                .bg(rgb(theme.dialog_bg))
                .child(self.options_page(cx))
                .into_any_element()
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.dialog_face))
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .text_color(rgb(theme.text))
            .track_focus(&self.options_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_options(window, cx);
                }
            }))
            .child(ui::window_title_bar(
                t!("options.title").to_string(),
                theme,
                None,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(self.options_nav(cx))
                    .child(pane),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .h(px(52.0))
                    .px(px(20.0))
                    .bg(rgb(theme.header_bg))
                    .rounded_bl(radii.bottom_left)
                    .rounded_br(radii.bottom_right)
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .child(self.options_footer(cx)),
            )
            .children(self.options_copy_menu_element(cx))
            .into_any_element()
    }

    /// The centred settings column: the page title above the section cards. Its width is capped so
    /// the rows stay readable on a maximised window. The pages carry no descriptive paragraphs:
    /// the website's Settings page documents every option.
    fn options_page(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .w_full()
            .mb(px(18.0))
            .child(
                div().flex().flex_col().gap_0p5().child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.text))
                        .child(options_section_label(self.options_section)),
                ),
            )
            .child(self.win_button(
                "options-reset-page",
                t!("options.reset_page").to_string(),
                ButtonKind::Normal,
                cx.listener(|this, _event, _window, cx| {
                    let section = this.options_section;
                    this.reset_options_page(section, cx);
                    cx.notify();
                }),
            ));

        let column = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(OPTIONS_CONTENT_WIDTH))
            .px(px(28.0))
            .py(px(22.0));
        // 快捷键 scrolls its own list under a fixed search box; every other page lets the whole
        // column scroll in the pane.
        if self.options_section == OptionsSection::Shortcuts {
            div()
                .flex()
                .flex_row()
                .justify_center()
                .w_full()
                .h_full()
                .min_h(px(0.0))
                .child(
                    column.h_full().min_h(px(0.0)).child(header).child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .child(self.options_body(cx)),
                    ),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_row()
                .justify_center()
                .w_full()
                .child(column.child(header).child(self.options_body(cx)))
                .into_any_element()
        }
    }

    /// A right-click handler for a setting's row: offers to copy its name, or its path for sharing
    /// ("Options › General › …").
    fn copy_label_menu(
        &self,
        label: String,
        cx: &mut Context<'_, Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
            cx.stop_propagation();
            this.options_copy_menu = Some((event.position, label.clone()));
            cx.notify();
        })
    }

    /// The setting's right-click menu, when open.
    fn options_copy_menu_element(&self, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let (position, label) = self.options_copy_menu.clone()?;
        let path = format!(
            "{} › {} › {label}",
            t!("options.title"),
            options_section_label(self.options_section)
        );
        let copy = |text: String| {
            cx.listener(move |this, _event, _window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.options_copy_menu = None;
                cx.notify();
            })
        };
        let items = div()
            .flex()
            .flex_col()
            .w(px(190.0))
            .p_0p5()
            .child(self.menu_row(
                "options-copy-name",
                t!("options.copy_name").to_string(),
                copy(label),
            ))
            .child(self.menu_row(
                "options-copy-path",
                t!("options.copy_path").to_string(),
                copy(path),
            ));
        Some(
            ui::popup_panel(self.theme)
                .id("options-copy-menu")
                .left(position.x)
                .top(position.y)
                .on_mouse_down_out(cx.listener(|this, _event: &MouseDownEvent, _window, cx| {
                    this.options_copy_menu = None;
                    cx.notify();
                }))
                .child(items)
                .into_any_element(),
        )
    }

    /// Open the Options window straight to 关于 (the native menu's "About" item).
    pub(super) fn open_about(&mut self, cx: &mut Context<'_, Self>) {
        self.open_options(cx);
        self.options_section = OptionsSection::About;
        cx.notify();
    }

    /// Open the Options window on `section` and point out the setting `highlight` (an element id)
    /// for a few seconds.
    pub(super) fn open_options_at(
        &mut self,
        section: OptionsSection,
        highlight: &'static str,
        cx: &mut Context<'_, Self>,
    ) {
        self.open_options(cx);
        self.options_section = section;
        self.options_highlight = Some(highlight);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.options_highlight == Some(highlight) {
                    app.options_highlight = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The left navigation: 常规, 外观, 编辑器, 表格, SQL 执行, 快捷键 and 关于.
    fn options_nav(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .w(px(184.0))
            .flex_none()
            .h_full()
            .gap(px(2.0))
            .px(px(8.0))
            .py(px(12.0))
            .bg(rgb(theme.header_bg))
            .border_r_1()
            .border_color(rgb(theme.border))
            .child(
                self.options_nav_item(
                    "options-general",
                    "icons/settings.svg",
                    t!("options.general").to_string(),
                    self.options_section == OptionsSection::General,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::General;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-appearance",
                    "icons/sun.svg",
                    t!("options.appearance").to_string(),
                    self.options_section == OptionsSection::Appearance,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::Appearance;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-editor",
                    "icons/code.svg",
                    t!("options.editor").to_string(),
                    self.options_section == OptionsSection::Editor,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::Editor;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-grid",
                    "icons/table.svg",
                    t!("options.grid").to_string(),
                    self.options_section == OptionsSection::Grid,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::Grid;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-execution",
                    "icons/run.svg",
                    t!("options.execution").to_string(),
                    self.options_section == OptionsSection::Execution,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::Execution;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-shortcuts",
                    "icons/keyboard.svg",
                    t!("options.shortcuts").to_string(),
                    self.options_section == OptionsSection::Shortcuts,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::Shortcuts;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .child(
                self.options_nav_item(
                    "options-about",
                    "icons/info.svg",
                    t!("options.about").to_string(),
                    self.options_section == OptionsSection::About,
                )
                .on_click(cx.listener(|this, _event, _window, cx| {
                    this.options_section = OptionsSection::About;
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
    }

    fn options_body(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        match self.options_section {
            OptionsSection::General => self.options_general_body(cx).into_any_element(),
            OptionsSection::Appearance => self.options_appearance_body(cx).into_any_element(),
            OptionsSection::Editor => self.options_editor_body(cx).into_any_element(),
            OptionsSection::Grid => self.options_grid_body(cx).into_any_element(),
            OptionsSection::Execution => self.options_execution_body(cx).into_any_element(),
            OptionsSection::Shortcuts => self.options_shortcuts_body(cx).into_any_element(),
            OptionsSection::About => self.options_about_body(cx).into_any_element(),
        }
    }

    /// The 快捷键 page: every keymap command, grouped and filtered by the search box. Clicking a
    /// command's field starts recording and the next keystroke replaces its shortcuts; the row's
    /// reset button restores the built-in ones, its clear button unbinds it, and 恢复默认 resets all.
    fn options_shortcuts_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let os = cx.platform_info().os;
        let filter = self.options_shortcut_filter.trim().to_lowercase();
        let matches = |command: &keymap::Command| {
            filter.is_empty()
                || t!(command.label_key).to_lowercase().contains(&filter)
                || command.id.contains(&filter)
                || keymap::keys_for(command, &self.options_shortcuts)
                    .iter()
                    .any(|key| shortcut_label(key, os).to_lowercase().contains(&filter))
        };

        let mut list = div()
            .id("options-shortcut-list")
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll();
        let mut any = false;
        for group in keymap::CommandGroup::ALL {
            let commands: Vec<(usize, &'static keymap::Command)> = keymap::COMMANDS
                .iter()
                .enumerate()
                .filter(|(_, command)| command.group == group && matches(command))
                .collect();
            if commands.is_empty() {
                continue;
            }
            any = true;
            let last = commands.len() - 1;
            let mut card = settings_card(theme);
            for (position, (index, command)) in commands.into_iter().enumerate() {
                card = card.child(self.shortcut_row(index, command, theme, cx, position != last));
            }
            list = list
                .child(section_label(theme, t!(group.label_key()).to_string()))
                .child(card);
        }
        if !any {
            list = list.child(
                div()
                    .py_2()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("keymap.no_match").to_string()),
            );
        }

        // Only the search box stays put; the command cards scroll together beneath it.
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .h_full()
            .min_h(px(0.0))
            .children(
                self.options_shortcut_search
                    .clone()
                    .map(|search| div().flex_none().w_full().child(search)),
            )
            .child(list)
    }

    /// One 快捷键 row: the command's label (and any conflict), the field that captures its
    /// keystroke, and its reset / clear buttons.
    fn shortcut_row(
        &self,
        index: usize,
        command: &'static keymap::Command,
        theme: Theme,
        cx: &mut Context<'_, Self>,
        divider: bool,
    ) -> AnyElement {
        let id = command.id;
        let recording = self.recording_shortcut == Some(id);
        let focus = self.options_shortcut_focus[index].clone();
        let capture_focus = focus.clone();
        let keys = keymap::keys_for(command, &self.options_shortcuts);
        let overridden = self.options_shortcuts.contains_key(id);
        let conflicts = keymap::conflicts(command, &self.options_shortcuts, cx.platform_info().os);

        let field_text = if recording {
            t!("options.shortcuts.press").to_string()
        } else if keys.is_empty() {
            t!("keymap.unbound").to_string()
        } else {
            keys.iter()
                .map(|key| shortcut_label(key, cx.platform_info().os))
                .collect::<Vec<_>>()
                .join(", ")
        };

        let mut label = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme.text))
                    .truncate()
                    .child(t!(command.label_key).to_string()),
            );
        if !conflicts.is_empty() {
            let names = conflicts
                .iter()
                .map(|other| t!(other.label_key).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            label = label.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.danger))
                    .truncate()
                    .child(t!("keymap.conflict", names = names).to_string()),
            );
        }

        let icon_button = |element_id: String, glyph: &'static str, visible: bool| {
            div()
                .id(SharedString::from(element_id))
                .flex()
                .items_center()
                .justify_center()
                .w(px(22.0))
                .h(px(22.0))
                .flex_none()
                .rounded(px(4.0))
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .when(visible, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |style| {
                            style
                                .bg(rgb(theme.button_hover_bg))
                                .text_color(rgb(theme.text))
                        })
                        .child(glyph)
                })
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .min_h(px(36.0))
            .px(px(14.0))
            .py(px(8.0))
            .when(divider, move |row| {
                row.border_b_1().border_color(rgb(theme.border))
            })
            .hover(move |style| style.bg(rgb(theme.header_bg)))
            .child(label)
            .child(
                div()
                    .id(SharedString::from(format!("options-shortcut-{id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(180.0))
                    .h(px(24.0))
                    .px_2()
                    .flex_none()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(rgb(if recording {
                        theme.brand
                    } else {
                        theme.button_border
                    }))
                    .bg(rgb(theme.button_bg))
                    .text_size(px(11.5))
                    .text_color(rgb(if recording || keys.is_empty() {
                        theme.text_muted
                    } else {
                        theme.text
                    }))
                    .truncate()
                    .cursor_pointer()
                    .hover(move |style| style.border_color(rgb(theme.brand)))
                    .track_focus(&focus)
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.recording_shortcut = Some(id);
                        window.focus(&capture_focus, cx);
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _window, cx| {
                        if this.recording_shortcut != Some(id) {
                            return;
                        }
                        // Escape cancels the capture, and must not reach the window's own
                        // "Escape closes the Options window" handler.
                        if event.keystroke.key == "escape" {
                            this.recording_shortcut = None;
                        } else if let Some(shortcut) = shortcut_from_keystroke(&event.keystroke) {
                            keymap::set_keys(command, vec![shortcut], &mut this.options_shortcuts);
                            this.recording_shortcut = None;
                        }
                        // A bare modifier (or an unusable key) keeps the capture open; either way
                        // the keystroke is ours while the row is recording.
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(field_text),
            )
            .child(
                icon_button(format!("options-shortcut-reset-{id}"), "↺", overridden).on_click(
                    cx.listener(move |this, _event, _window, cx| {
                        this.options_shortcuts.remove(id);
                        this.recording_shortcut = None;
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    format!("options-shortcut-clear-{id}"),
                    "✕",
                    !keys.is_empty(),
                )
                .on_click(cx.listener(move |this, _event, _window, cx| {
                    keymap::set_keys(command, Vec::new(), &mut this.options_shortcuts);
                    this.recording_shortcut = None;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// The 常规 page: interface language, start-up/workspace behaviour and the data directory.
    fn options_general_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let busy = self.options_data_dir_moving;
        let chose_other = self.options_data_dir_changed();
        let at_default = Path::new(self.options_data_dir.trim()) == self.config.home();
        let default_kind = if busy || at_default {
            ButtonKind::Disabled
        } else {
            ButtonKind::Normal
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(section_label(
                theme,
                t!("options.language_label").to_string(),
            ))
            .child(
                settings_card(theme).child(
                    setting_row(
                        "options-language",
                        theme,
                        t!("options.language_label").to_string(),
                        Some(t!("options.language_hint").to_string()),
                        self.language_combo(cx),
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(t!("options.language_label").to_string(), cx),
                    ),
                ),
            )
            .child(section_label(
                theme,
                t!("options.general.startup").to_string(),
            ))
            .child(
                settings_card(theme)
                    .child(
                        toggle_row(
                            theme,
                            "options-restore-session",
                            t!("options.general.restore_session").to_string(),
                            Some(t!("options.general.restore_session_hint").to_string()),
                            self.options_restore_session,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(
                                t!("options.general.restore_session").to_string(),
                                cx,
                            ),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_restore_session = !this.options_restore_session;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-single-click-open",
                            t!("options.general.single_click_open").to_string(),
                            Some(t!("options.general.single_click_open_hint").to_string()),
                            self.options_single_click_open,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(
                                t!("options.general.single_click_open").to_string(),
                                cx,
                            ),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_single_click_open = !this.options_single_click_open;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-tree-group-schemas",
                            t!("options.general.tree_group_schemas").to_string(),
                            Some(t!("options.general.tree_group_schemas_hint").to_string()),
                            self.options_tree_group_schemas,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(
                                t!("options.general.tree_group_schemas").to_string(),
                                cx,
                            ),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_tree_group_schemas = !this.options_tree_group_schemas;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-preserve-object-search",
                            t!("options.general.preserve_object_search").to_string(),
                            Some(t!("options.general.preserve_object_search_hint").to_string()),
                            self.options_preserve_object_search,
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(
                                t!("options.general.preserve_object_search").to_string(),
                                cx,
                            ),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_preserve_object_search =
                                    !this.options_preserve_object_search;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(section_label(
                theme,
                t!("options.data.location").to_string(),
            ))
            .child(section_label(theme, t!("query.folder.title").to_string()))
            .child(
                settings_card(theme).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .w_full()
                        .px(px(14.0))
                        .py(px(11.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(theme.text_muted))
                                .child(self.config.queries_dir().display().to_string()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(self.win_button(
                                    "queries-folder-browse",
                                    t!("query.folder.change").to_string(),
                                    ButtonKind::Normal,
                                    cx.listener(|this, _, _, cx| this.choose_queries_dir(cx)),
                                ))
                                .child(self.win_button(
                                    "queries-folder-open",
                                    t!("query.folder.open").to_string(),
                                    ButtonKind::Normal,
                                    cx.listener(|this, _, _, cx| {
                                        let path = this.config.queries_dir();
                                        let _ = std::fs::create_dir_all(&path);
                                        super::backup::reveal_in_file_manager(&path);
                                        cx.notify();
                                    }),
                                ))
                                .child(self.win_button(
                                    "queries-folder-reset",
                                    t!("query.folder.reset").to_string(),
                                    if self.queries_dir.is_some() {
                                        ButtonKind::Normal
                                    } else {
                                        ButtonKind::Disabled
                                    },
                                    cx.listener(|this, _, _, cx| this.set_queries_dir(None, cx)),
                                )),
                        ),
                ),
            )
            .child(
                settings_card(theme).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .w_full()
                        .px(px(14.0))
                        .py(px(11.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme.text))
                                .child(t!("options.data.directory").to_string()),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(24.0))
                                .children(self.options_data_dir_input.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .w_full()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(120.0))
                                        .text_size(px(11.0))
                                        .text_color(rgb(if self.options_data_dir_error.is_some() {
                                            theme.danger
                                        } else {
                                            theme.text_muted
                                        }))
                                        .when(busy, |hint| {
                                            hint.child(t!("options.data.migrating").to_string())
                                        })
                                        .when(!busy && chose_other, |hint| {
                                            hint.child(t!("options.data.will_move").to_string())
                                        }),
                                )
                                .child(self.win_button(
                                    "options-data-default",
                                    t!("options.data.default").to_string(),
                                    default_kind,
                                    cx.listener(|this, _event, _window, cx| {
                                        this.restore_default_data_dir(cx)
                                    }),
                                ))
                                .child(self.win_button(
                                    "options-data-browse",
                                    t!("options.data.browse").to_string(),
                                    if busy {
                                        ButtonKind::Disabled
                                    } else {
                                        ButtonKind::Default
                                    },
                                    cx.listener(|this, _event, _window, cx| {
                                        this.browse_data_dir(cx)
                                    }),
                                )),
                        )
                        .when_some(self.options_data_dir_error.clone(), |card, error| {
                            card.child(
                                div()
                                    .w_full()
                                    .text_size(px(11.5))
                                    .text_color(rgb(theme.danger))
                                    .child(error),
                            )
                        }),
                ),
            )
    }

    /// The 外观 page: theme, interface fonts and the panel Ctrl + wheel zoom.
    fn options_appearance_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(section_label(
                theme,
                t!("options.appearance.theme").to_string(),
            ))
            .child(
                settings_card(theme).child(
                    setting_row(
                        "options-theme",
                        theme,
                        t!("options.general.theme").to_string(),
                        Some(t!("options.general.theme_hint").to_string()),
                        Self::combo_element(&self.theme_combo),
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(t!("options.general.theme").to_string(), cx),
                    ),
                ),
            )
            .child(section_label(
                theme,
                t!("options.appearance.fonts").to_string(),
            ))
            .child(
                settings_card(theme)
                    .child(
                        setting_row(
                            "options-nav-font",
                            theme,
                            t!("options.general.nav_panel").to_string(),
                            Some(t!("options.general.nav_panel_hint").to_string()),
                            font_controls(
                                Self::combo_element(&self.nav_font_combo),
                                Self::combo_element(&self.nav_size_combo),
                            ),
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.general.nav_panel").to_string(), cx),
                        ),
                    )
                    .child(
                        setting_row(
                            "options-main-font",
                            theme,
                            t!("options.general.main_panel").to_string(),
                            Some(t!("options.general.main_panel_hint").to_string()),
                            font_controls(
                                Self::combo_element(&self.main_font_combo),
                                Self::combo_element(&self.main_size_combo),
                            ),
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.general.main_panel").to_string(), cx),
                        ),
                    ),
            )
            .child(section_label(
                theme,
                t!("options.appearance.mouse").to_string(),
            ))
            .child(
                settings_card(theme).child(
                    toggle_row(
                        theme,
                        "options-ui-ctrl-wheel-zoom",
                        t!("options.shortcuts.ctrl_wheel_zoom").to_string(),
                        Some(t!("options.shortcuts.ctrl_wheel_zoom_hint").to_string()),
                        self.options_ui_ctrl_wheel_zoom,
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(
                            t!("options.shortcuts.ctrl_wheel_zoom").to_string(),
                            cx,
                        ),
                    )
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.options_ui_ctrl_wheel_zoom = !this.options_ui_ctrl_wheel_zoom;
                        cx.notify();
                    })),
                ),
            )
    }

    /// The 表格 page: how the grid presents a table's data, save behaviour and table-designer
    /// options.
    fn options_grid_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(section_label(
                theme,
                t!("options.grid.data_grid").to_string(),
            ))
            .child(
                settings_card(theme)
                    .child(
                        setting_row(
                            "options-grid-font",
                            theme,
                            t!("options.grid.font").to_string(),
                            Some(t!("options.grid.font_hint").to_string()),
                            font_controls(
                                Self::combo_element(&self.grid_font_combo),
                                Self::combo_element(&self.grid_size_combo),
                            ),
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.grid.font").to_string(), cx),
                        ),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-grid-show-comments",
                            t!("options.grid.show_comments").to_string(),
                            Some(t!("options.grid.show_comments_hint").to_string()),
                            self.options_grid_show_comments,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.grid.show_comments").to_string(), cx),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_grid_show_comments = !this.options_grid_show_comments;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-grid-show-types",
                            t!("options.grid.show_types").to_string(),
                            Some(t!("options.grid.show_types_hint").to_string()),
                            self.options_grid_show_types,
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.grid.show_types").to_string(), cx),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_grid_show_types = !this.options_grid_show_types;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(section_label(theme, t!("options.grid.editing").to_string()))
            .child(
                settings_card(theme).child(
                    toggle_row(
                        theme,
                        "options-grid-auto-save",
                        t!("options.grid.auto_save").to_string(),
                        Some(t!("options.grid.auto_save_hint").to_string()),
                        self.options_grid_auto_save,
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(t!("options.grid.auto_save").to_string(), cx),
                    )
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.options_grid_auto_save = !this.options_grid_auto_save;
                        cx.notify();
                    })),
                ),
            )
            .child(section_label(
                theme,
                t!("options.grid.designer").to_string(),
            ))
            .child(
                settings_card(theme).child(
                    toggle_row(
                        theme,
                        "options-grid-show-defaults",
                        t!("options.grid.show_defaults").to_string(),
                        Some(t!("options.grid.show_defaults_hint").to_string()),
                        self.options_grid_show_defaults,
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(t!("options.grid.show_defaults").to_string(), cx),
                    )
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.options_grid_show_defaults = !this.options_grid_show_defaults;
                        cx.notify();
                    })),
                ),
            )
    }

    /// The SQL 执行 page: the statement limit and stop-on-error behaviour.
    fn options_execution_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let max_statements_row = setting_row(
            OPTIONS_MAX_STATEMENTS,
            theme,
            t!("options.general.max_statements").to_string(),
            Some(t!("options.general.max_statements_hint").to_string()),
            div()
                .w(px(80.0))
                .flex_none()
                .children(self.options_max_statements_input.clone())
                .into_any_element(),
            true,
        )
        .on_mouse_down(
            MouseButton::Right,
            self.copy_label_menu(t!("options.general.max_statements").to_string(), cx),
        )
        // Pointed out (from the query's statement-limit notice): an accent frame.
        .when(
            self.options_highlight == Some(OPTIONS_MAX_STATEMENTS),
            |row| {
                row.rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.primary))
                    .bg(rgba(theme.primary << 8 | 0x1f))
            },
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(section_label(
                theme,
                t!("options.execution.script").to_string(),
            ))
            .child(
                settings_card(theme).child(max_statements_row).child(
                    toggle_row(
                        theme,
                        "options-stop-on-error",
                        t!("options.general.stop_on_error").to_string(),
                        Some(t!("options.general.stop_on_error_hint").to_string()),
                        self.options_stop_on_error,
                        false,
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        self.copy_label_menu(t!("options.general.stop_on_error").to_string(), cx),
                    )
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.options_stop_on_error = !this.options_stop_on_error;
                        cx.notify();
                    })),
                ),
            )
    }

    /// Stage the statement limit and show it in its field (built on first use).
    fn set_options_max_statements(&mut self, value: String, cx: &mut Context<'_, Self>) {
        self.options_max_statements = value.clone();
        if let Some(input) = self.options_max_statements_input.clone() {
            input.update(cx, |input, cx| input.set_text(value, cx));
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let input = cx.new(move |cx| {
            TextInput::new(theme, value, TextInputOptions::default(), cx).on_change(Rc::new(
                move |text, _window, cx| {
                    // Keep only the digits, so the field always holds a valid count.
                    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                    let _ = weak.update(cx, |app, cx| {
                        app.options_max_statements = digits;
                        cx.notify();
                    });
                },
            ))
        });
        self.options_max_statements_input = Some(input);
    }

    /// The 编辑器 page: a live preview plus the editor settings.
    fn options_editor_body(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let preview_meta = format!(
            "{} · {}px",
            resolve_editor_font(&self.options_editor_font_family),
            self.options_editor_font_size
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .child(
                settings_card(theme)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .w_full()
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(rgb(theme.header_bg))
                            .border_b_1()
                            .border_color(rgb(theme.border))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(theme.text_muted))
                                    .child(t!("options.editor.preview").to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(theme.text_muted))
                                    .truncate()
                                    .child(preview_meta),
                            ),
                    )
                    .child(self.editor_preview()),
            )
            .child(section_label(
                theme,
                t!("options.editor.display").to_string(),
            ))
            .child(
                settings_card(theme)
                    .child(
                        setting_row(
                            "options-editor-font",
                            theme,
                            t!("options.editor.font").to_string(),
                            Some(t!("options.editor.font_hint").to_string()),
                            font_controls(self.editor_font_combo(), self.editor_size_combo()),
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.editor.font").to_string(), cx),
                        ),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-editor-line-numbers",
                            t!("options.editor.line_numbers").to_string(),
                            Some(t!("options.editor.line_numbers_hint").to_string()),
                            self.options_editor_line_numbers,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.editor.line_numbers").to_string(), cx),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_editor_line_numbers =
                                    !this.options_editor_line_numbers;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-editor-word-wrap",
                            t!("options.editor.word_wrap").to_string(),
                            Some(t!("options.editor.word_wrap_hint").to_string()),
                            self.options_editor_word_wrap,
                            true,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(t!("options.editor.word_wrap").to_string(), cx),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_editor_word_wrap = !this.options_editor_word_wrap;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        toggle_row(
                            theme,
                            "options-editor-ctrl-wheel-zoom",
                            t!("options.editor.ctrl_wheel_zoom").to_string(),
                            Some(t!("options.editor.ctrl_wheel_zoom_hint").to_string()),
                            self.options_editor_ctrl_wheel_zoom,
                            false,
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            self.copy_label_menu(
                                t!("options.editor.ctrl_wheel_zoom").to_string(),
                                cx,
                            ),
                        )
                        .on_click(cx.listener(
                            |this, _event, _window, cx| {
                                this.options_editor_ctrl_wheel_zoom =
                                    !this.options_editor_ctrl_wheel_zoom;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    /// The live preview: the sample SQL painted with the app theme's SQL colors and the staged
    /// font. (The editor's syntax colors themselves come from gpui-kit's theme.)
    fn editor_preview(&self) -> AnyElement {
        let theme = self.theme;
        let mut highlights = Vec::new();
        for span in sql::highlight(EDITOR_PREVIEW_SQL) {
            let color = match span.token {
                SqlToken::Keyword => theme.sql_keyword,
                SqlToken::String => theme.sql_string,
                SqlToken::Number => theme.sql_number,
                SqlToken::Comment => theme.sql_comment,
                SqlToken::Identifier => theme.text,
            };
            highlights.push((
                span.start..span.end,
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    ..Default::default()
                },
            ));
        }
        let size = self.options_editor_font_size.clamp(8, 48) as f32;
        div()
            .id("options-editor-preview")
            .w_full()
            .h(px(140.0))
            .bg(rgb(theme.editor_bg))
            .overflow_hidden()
            .px(px(14.0))
            .py(px(12.0))
            .font_family(resolve_editor_font(&self.options_editor_font_family))
            .text_size(px(size))
            .line_height(px((size * 1.5).max(16.0)))
            .text_color(rgb(theme.text))
            .child(StyledText::new(EDITOR_PREVIEW_SQL.to_string()).with_highlights(highlights))
            .into_any_element()
    }

    /// Whether a staged Options value differs from the applied settings: 应用 is only clickable
    /// while there is something to apply. Every edit is staged, so this compares the staged fields
    /// with the ones `apply_options` would overwrite; the statement limit counts only when the
    /// typed text parses to a different number, because an empty or invalid entry applies nothing.
    fn options_changed(&self) -> bool {
        self.options_language != self.language
            || self.options_theme != self.theme_setting
            || self.options_update_source != self.update_source
            || self.options_editor_font_family != self.editor_font_family
            || self.options_editor_font_size != self.editor_font_size
            || self.options_nav_font_family != self.nav_font_family
            || self.options_nav_font_size != self.nav_font_size
            || self.options_main_font_family != self.main_font_family
            || self.options_main_font_size != self.main_font_size
            || self.options_grid_font_family != self.grid_font_family
            || self.options_grid_font_size != self.grid_font_size
            || self.options_ui_ctrl_wheel_zoom != self.ui_ctrl_wheel_zoom
            || self.options_editor_line_numbers != self.editor_line_numbers
            || self.options_editor_word_wrap != self.editor_word_wrap
            || self.options_editor_ctrl_wheel_zoom != self.editor_ctrl_wheel_zoom
            || self.options_grid_show_comments != self.grid_show_comments
            || self.options_grid_show_types != self.grid_show_types
            || self.options_grid_show_defaults != self.designer_show_defaults
            || self.options_grid_auto_save != self.grid_auto_save
            || self.options_shortcuts != self.shortcuts
            || self.options_preserve_object_search != self.preserve_object_search
            || self.options_restore_session != self.restore_session
            || self.options_single_click_open != self.single_click_open
            || self.options_tree_group_schemas != self.tree_group_schemas
            || self.options_stop_on_error != self.stop_on_error
            || self.options_data_dir_changed()
            || self
                .options_max_statements
                .trim()
                .parse::<u32>()
                .is_ok_and(|limit| limit != self.max_statements_per_run)
    }

    /// Switch between grouping objects by schema and one flat list of qualified names. Persists at
    /// once, like the sidebar button that calls it; an unchanged value does nothing.
    pub(super) fn set_tree_group_schemas(&mut self, group: bool, cx: &mut Context<'_, Self>) {
        if self.tree_group_schemas == group {
            return;
        }
        self.tree_group_schemas = group;
        self.tree_grouping_changed(cx);
        self.persist_settings();
        cx.notify();
    }

    /// Restore one page's staged options to their built-in defaults. Nothing is applied until
    /// 确定 / 应用; the page-header 恢复默认 button and the footer's 全部恢复默认 both call this.
    fn reset_options_page(&mut self, section: OptionsSection, cx: &mut Context<'_, Self>) {
        match section {
            OptionsSection::General => {
                self.options_language = detect_system_language();
                self.options_restore_session = true;
                self.options_single_click_open = false;
                self.options_tree_group_schemas = true;
                self.options_preserve_object_search = true;
                self.restore_default_data_dir(cx);
                self.sync_language_combo(cx);
            }
            OptionsSection::Appearance => {
                self.options_theme = ThemeSetting::default();
                self.options_nav_font_family.clear();
                self.options_nav_font_size = rustgrid_config::DEFAULT_NAV_FONT_SIZE;
                self.options_main_font_family.clear();
                self.options_main_font_size = rustgrid_config::DEFAULT_NAV_FONT_SIZE;
                self.options_ui_ctrl_wheel_zoom = true;
                self.sync_theme_combo(cx);
                self.sync_editor_combos(cx);
            }
            OptionsSection::Editor => {
                self.options_editor_font_family.clear();
                self.options_editor_font_size = DEFAULT_EDITOR_FONT_SIZE;
                self.options_editor_line_numbers = true;
                self.options_editor_word_wrap = true;
                self.options_editor_ctrl_wheel_zoom = true;
                self.sync_editor_combos(cx);
            }
            OptionsSection::Grid => {
                self.options_grid_font_family.clear();
                self.options_grid_font_size = rustgrid_config::DEFAULT_GRID_FONT_SIZE;
                self.options_grid_show_comments = true;
                self.options_grid_show_types = true;
                self.options_grid_show_defaults = true;
                self.options_grid_auto_save = true;
                self.sync_editor_combos(cx);
            }
            OptionsSection::Execution => {
                self.options_stop_on_error = false;
                self.set_options_max_statements(
                    rustgrid_config::DEFAULT_MAX_STATEMENTS.to_string(),
                    cx,
                );
            }
            OptionsSection::Shortcuts => {
                self.options_shortcuts.clear();
                self.recording_shortcut = None;
            }
            OptionsSection::About => {
                self.options_update_source = UpdateSource::default();
                self.sync_update_source_combo(cx);
            }
        }
    }

    /// The footer: reset-all on the left, OK/Cancel on the right.
    fn options_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .child(self.dialog_button(
                "options-default",
                t!("options.reset_all").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| {
                    for section in OptionsSection::ALL {
                        this.reset_options_page(section, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(self.win_button(
                        "options-ok",
                        t!("form.ok").to_string(),
                        if self.options_data_dir_moving {
                            ButtonKind::Disabled
                        } else {
                            ButtonKind::Default
                        },
                        cx.listener(|this, _event, window, cx| {
                            this.apply_options_or_move(true, window, cx)
                        }),
                    ))
                    .child(self.win_button(
                        "options-cancel",
                        t!("form.cancel").to_string(),
                        if self.options_data_dir_moving {
                            ButtonKind::Disabled
                        } else {
                            ButtonKind::Normal
                        },
                        cx.listener(|this, _event, window, cx| this.close_options(window, cx)),
                    ))
                    .child(self.win_button(
                        "options-apply",
                        t!("form.apply").to_string(),
                        if self.options_changed() && !self.options_data_dir_moving {
                            ButtonKind::Normal
                        } else {
                            ButtonKind::Disabled
                        },
                        cx.listener(|this, _event, window, cx| {
                            this.apply_options_or_move(false, window, cx);
                        }),
                    )),
            )
            .text_color(rgb(theme.text))
    }
}

/// The keystroke string for a captured key, or `None` when it cannot stand as a shortcut on its
/// own: a bare modifier, or a character the user would only ever type (with or without Shift).
/// Function and navigation keys are accepted alone; everything else needs Ctrl/Alt/⌘.
fn shortcut_from_keystroke(keystroke: &Keystroke) -> Option<String> {
    let key = keystroke.key.as_str();
    if matches!(key, "control" | "shift" | "alt" | "platform" | "function") {
        return None;
    }
    let modifiers = keystroke.modifiers;
    if !(modifiers.control || modifiers.alt || modifiers.platform)
        && !is_function_key(key)
        && !is_navigation_key(key)
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.control {
        parts.push("ctrl");
    }
    if modifiers.alt {
        parts.push("alt");
    }
    if modifiers.shift {
        parts.push("shift");
    }
    if modifiers.platform {
        parts.push("cmd");
    }
    parts.push(key);
    Some(parts.join("-"))
}

/// Whether `key` moves rather than types, so it may be a shortcut without Ctrl/Alt/⌘ (F5-style
/// navigation: Page Down, Home, Tab, ...). Enter, Backspace and Space stay typing keys.
fn is_navigation_key(key: &str) -> bool {
    matches!(
        key,
        "up" | "down"
            | "left"
            | "right"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "tab"
            | "insert"
            | "delete"
    )
}

/// Whether `key` is one of the F1..F24 function keys.
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|number| number.parse::<u8>().ok())
        .is_some_and(|number| (1..=24).contains(&number))
}

/// The element id of the statement-limit setting, so other views can point it out.
pub(super) const OPTIONS_MAX_STATEMENTS: &str = "options-max-statements";

/// A section's name in the Options navigation.
fn options_section_label(section: OptionsSection) -> String {
    match section {
        OptionsSection::General => t!("options.general"),
        OptionsSection::Appearance => t!("options.appearance"),
        OptionsSection::Editor => t!("options.editor"),
        OptionsSection::Grid => t!("options.grid"),
        OptionsSection::Execution => t!("options.execution"),
        OptionsSection::Shortcuts => t!("options.shortcuts"),
        OptionsSection::About => t!("options.about"),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_family_options_lists_installed_fonts_after_default() {
        let installed = vec!["Arial".to_string(), "Menlo".to_string()];
        let options = font_family_options(&installed, "Default", "");
        let values: Vec<&str> = options.iter().map(|option| option.value.as_str()).collect();
        assert_eq!(values, [DEFAULT_FONT_VALUE, "Arial", "Menlo"]);
        assert_eq!(options[0].label, "Default");
        assert_eq!(options[1].label, "Arial");
    }

    #[test]
    fn font_family_options_keeps_a_missing_saved_family_visible() {
        let installed = vec!["Arial".to_string()];
        let options = font_family_options(&installed, "Default", "Consolas");
        let missing = options.last().expect("missing font row");
        assert_eq!(missing.value, "Consolas");
        assert!(
            missing.label.contains("Consolas"),
            "the row names the family"
        );
        assert_ne!(
            missing.label, "Consolas",
            "the row marks the family as not installed"
        );
    }

    #[test]
    fn font_family_options_does_not_repeat_an_installed_selection() {
        let installed = vec!["Arial".to_string()];
        let options = font_family_options(&installed, "Default", "Arial");
        assert_eq!(options.len(), 2);
    }

    fn record(keystroke: &str) -> Option<String> {
        shortcut_from_keystroke(
            &Keystroke::parse_with_os(keystroke, OperatingSystem::Windows).expect("keystroke"),
        )
    }

    #[test]
    fn recording_accepts_navigation_and_function_keys_alone() {
        assert_eq!(record("pagedown").as_deref(), Some("pagedown"));
        assert_eq!(record("shift-home").as_deref(), Some("shift-home"));
        assert_eq!(record("f5").as_deref(), Some("f5"));
        assert_eq!(record("ctrl-q").as_deref(), Some("ctrl-q"));
    }

    #[test]
    fn recording_rejects_plain_typing() {
        assert_eq!(record("a"), None);
        assert_eq!(record("shift-a"), None);
        assert_eq!(record("enter"), None);
        assert_eq!(record("space"), None);
    }
}
