//! Extension management: the OS window opened from a PostgreSQL database's context menu.
//!
//! Extensions are database-scoped in PostgreSQL. The window lists the installed extensions and
//! the extensions the server offers for installation, and installs, updates, relocates, comments
//! on or drops them with a SQL preview. The actual SQL lives in the driver; this view only shows
//! the preview returned by `Connection::extension_sql` and calls `Connection::apply_extension`.

use std::rc::Rc;

use gpui_kit::base::SelectableText;
use rustgrid_core::{ExtensionChange, ExtensionInfo, ExtensionVersionInfo};

use super::*;

/// The filter tabs at the top of the extension list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtensionFilter {
    All,
    Installed,
    Available,
}

impl ExtensionFilter {
    const ALL: [Self; 3] = [Self::All, Self::Installed, Self::Available];

    fn label_key(self) -> &'static str {
        match self {
            Self::All => "extension.filter_all",
            Self::Installed => "extension.filter_installed",
            Self::Available => "extension.filter_available",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Installed => "installed",
            Self::Available => "available",
        }
    }
}

/// What the right panel currently shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtensionMode {
    Browse,
    Install,
    Update,
    SetSchema,
    Comment,
    Drop,
}

/// The values staged by the install/update/relocate/comment/drop form.
#[derive(Clone, Default)]
struct ExtensionForm {
    name: String,
    version: String,
    schema: String,
    cascade: bool,
    comment: String,
}

/// One open extension-management window.
pub(super) struct ExtensionManager {
    runtime: Arc<Runtime>,
    pub(super) theme: Theme,
    connection: Arc<dyn Connection>,
    connection_name: String,
    database: String,
    connection_index: usize,
    app: WeakEntity<AppView>,
    focus: FocusHandle,

    extensions: Vec<ExtensionInfo>,
    schemas: Vec<String>,
    loading: bool,
    load_error: Option<String>,
    search: String,
    filter: ExtensionFilter,
    selected: Option<String>,
    mode: ExtensionMode,
    form: ExtensionForm,
    form_error: Option<String>,
    status: Option<String>,
    saving: bool,
    /// `CREATE EXTENSION ... CASCADE` is PostgreSQL 9.6+; older servers install dependencies
    /// manually.
    cascade_supported: bool,

    search_input: Entity<TextInput>,
    comment_input: Option<Entity<TextInput>>,
    version_combo: Option<Entity<ComboBox>>,
    schema_combo: Option<Entity<ComboBox>>,
    preview_editor: Option<Entity<ui::SqlEditor>>,
}

impl ExtensionManager {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        connection: Arc<dyn Connection>,
        connection_name: String,
        database: String,
        connection_index: usize,
        app: WeakEntity<AppView>,
        runtime: Arc<Runtime>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let search_input = make_search_input(theme, weak, cx);
        let cascade_supported = connection.supports_extension_cascade();
        Self {
            runtime,
            theme,
            connection,
            connection_name,
            database,
            connection_index,
            app,
            focus: cx.focus_handle(),
            extensions: Vec::new(),
            schemas: Vec::new(),
            loading: true,
            load_error: None,
            search: String::new(),
            filter: ExtensionFilter::All,
            selected: None,
            mode: ExtensionMode::Browse,
            form: ExtensionForm::default(),
            form_error: None,
            status: None,
            saving: false,
            cascade_supported,
            search_input,
            comment_input: None,
            version_combo: None,
            schema_combo: None,
            preview_editor: None,
        }
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(super) fn connection(&self) -> &Arc<dyn Connection> {
        &self.connection
    }

    pub(super) fn connection_index(&self) -> usize {
        self.connection_index
    }

    pub(super) fn database(&self) -> &str {
        &self.database
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<'_, Self>) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        self.search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        if let Some(input) = self.comment_input.clone() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(combo) = self.version_combo.clone() {
            combo.update(cx, |combo, cx| combo.set_theme(theme, cx));
        }
        if let Some(combo) = self.schema_combo.clone() {
            combo.update(cx, |combo, cx| combo.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// Re-translate the cached input placeholders and repaint after a UI language change. The
    /// search and comment fields are built once, so without this their placeholders keep the
    /// language that was active when the window (or the action form) was created, while the
    /// title, filters and buttons re-render in the new one.
    pub(super) fn retranslate(&mut self, cx: &mut Context<'_, Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("extension.search").to_string(), cx);
        });
        if let Some(input) = self.comment_input.clone() {
            input.update(cx, |input, cx| {
                input.set_placeholder(t!("extension.comment_placeholder").to_string(), cx);
            });
        }
        cx.notify();
    }

    /// Fetch the extension list and the database's schemas.
    pub(super) fn load(&mut self, cx: &mut Context<'_, Self>) {
        let connection = self.connection.clone();
        let runtime = self.runtime.clone();
        let database = self.database.clone();
        self.loading = true;
        self.load_error = None;
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    let extensions = connection.list_extensions(&database).await;
                    let schemas = connection.list_schemas(&database).await;
                    (extensions, schemas)
                })
                .await;
            let _ = this.update(cx, |manager, cx| {
                manager.loading = false;
                match result {
                    Ok((Ok(extensions), Ok(schemas))) => {
                        manager.extensions = extensions;
                        manager.schemas = schemas;
                        manager.ensure_selection();
                        if manager.mode != ExtensionMode::Browse
                            && manager.form_extension().is_none()
                        {
                            manager.mode = ExtensionMode::Browse;
                            manager.reset_form();
                        } else if manager.mode != ExtensionMode::Browse {
                            manager.recreate_form_widgets(cx);
                        }
                    }
                    Ok((extensions, schemas)) => {
                        let mut messages = Vec::new();
                        match extensions {
                            Ok(extensions) => {
                                manager.extensions = extensions;
                                manager.ensure_selection();
                            }
                            Err(error) => messages.push(super::widgets::error_text(&error)),
                        }
                        match schemas {
                            Ok(schemas) => manager.schemas = schemas,
                            Err(error) => messages.push(super::widgets::error_text(&error)),
                        }
                        if manager.extensions.is_empty() {
                            manager.load_error = Some(messages.join("\n"));
                        } else if !messages.is_empty() {
                            manager.status = Some(messages.join("\n"));
                        }
                    }
                    Err(error) => {
                        manager.load_error = Some(super::widgets::error_text(&Error::other(error)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ensure_selection(&mut self) {
        let still_there = self
            .selected
            .as_deref()
            .is_some_and(|name| self.extensions.iter().any(|ext| ext.name == name));
        if still_there {
            return;
        }
        self.selected = self
            .extensions
            .iter()
            .find(|ext| ext.is_installed())
            .or_else(|| self.extensions.first())
            .map(|ext| ext.name.clone());
    }

    fn selected_extension(&self) -> Option<&ExtensionInfo> {
        let name = self.selected.as_deref()?;
        self.extensions.iter().find(|ext| ext.name == name)
    }

    fn form_extension(&self) -> Option<&ExtensionInfo> {
        self.extensions
            .iter()
            .find(|ext| ext.name == self.form.name)
    }

    fn form_version_info(&self) -> Option<&ExtensionVersionInfo> {
        let ext = self.form_extension()?;
        if self.form.version.is_empty() {
            ext.active_version_info()
        } else {
            ext.version_info(&self.form.version)
                .or_else(|| ext.active_version_info())
        }
    }

    fn filtered_extensions(&self) -> Vec<&ExtensionInfo> {
        let query = self.search.trim().to_lowercase();
        self.extensions
            .iter()
            .filter(|ext| {
                let matches_filter = match self.filter {
                    ExtensionFilter::All => true,
                    ExtensionFilter::Installed => ext.is_installed(),
                    ExtensionFilter::Available => !ext.is_installed(),
                };
                if !matches_filter {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                ext.name.to_lowercase().contains(&query)
                    || ext.comment.to_lowercase().contains(&query)
                    || ext
                        .schema
                        .as_deref()
                        .is_some_and(|schema| schema.to_lowercase().contains(&query))
            })
            .collect()
    }

    fn installed_count(&self) -> usize {
        self.extensions
            .iter()
            .filter(|extension| extension.is_installed())
            .count()
    }

    fn set_filter(&mut self, filter: ExtensionFilter, cx: &mut Context<'_, Self>) {
        self.filter = filter;
        cx.notify();
    }

    fn select_extension(&mut self, name: String, cx: &mut Context<'_, Self>) {
        if self.saving {
            return;
        }
        self.selected = Some(name);
        if self.mode != ExtensionMode::Browse {
            self.mode = ExtensionMode::Browse;
            self.reset_form();
        }
        self.status = None;
        cx.notify();
    }

    fn reset_form(&mut self) {
        self.form = ExtensionForm::default();
        self.form_error = None;
        self.comment_input = None;
        self.version_combo = None;
        self.schema_combo = None;
    }

    fn cancel_form(&mut self, cx: &mut Context<'_, Self>) {
        if self.saving {
            return;
        }
        self.mode = ExtensionMode::Browse;
        self.reset_form();
        cx.notify();
    }

    fn recreate_form_widgets(&mut self, cx: &mut Context<'_, Self>) {
        self.comment_input = None;
        self.version_combo = None;
        self.schema_combo = None;
        self.create_form_widgets(cx);
    }

    fn create_form_widgets(&mut self, cx: &mut Context<'_, Self>) {
        let theme = self.theme;
        let weak = cx.weak_entity();
        match self.mode {
            ExtensionMode::Browse => {}
            ExtensionMode::Install => {
                let Some(ext) = self.form_extension().cloned() else {
                    return;
                };
                if !ext.versions.is_empty() {
                    let mut versions: Vec<String> = ext
                        .versions
                        .iter()
                        .map(|version| version.version.clone())
                        .collect();
                    if !self.form.version.is_empty() && !versions.contains(&self.form.version) {
                        versions.insert(0, self.form.version.clone());
                    }
                    let options = versions.into_iter().map(ComboOption::plain).collect();
                    self.version_combo = Some(make_version_combo(
                        theme,
                        options,
                        self.form.version.clone(),
                        weak.clone(),
                        cx,
                    ));
                }
                self.rebuild_schema_combo(cx);
                self.comment_input = Some(make_comment_input(
                    theme,
                    self.form.comment.clone(),
                    weak,
                    cx,
                ));
            }
            ExtensionMode::Update => {
                let Some(ext) = self.form_extension().cloned() else {
                    return;
                };
                if !ext.update_versions.is_empty() {
                    let options = ext
                        .update_versions
                        .iter()
                        .map(|version| ComboOption::plain(version.clone()))
                        .collect();
                    self.version_combo = Some(make_version_combo(
                        theme,
                        options,
                        self.form.version.clone(),
                        weak,
                        cx,
                    ));
                }
            }
            ExtensionMode::SetSchema => {
                let options = self.target_schema_options();
                if !options.is_empty() {
                    let selected = self.form.schema.clone();
                    self.schema_combo = Some(make_schema_combo(theme, options, selected, weak, cx));
                }
            }
            ExtensionMode::Comment => {
                self.comment_input = Some(make_comment_input(
                    theme,
                    self.form.comment.clone(),
                    weak,
                    cx,
                ));
            }
            ExtensionMode::Drop => {}
        }
    }

    fn schema_options(&self, selected: &str) -> Vec<ComboOption> {
        let mut options = vec![ComboOption::new(
            "",
            t!("extension.default_schema").to_string(),
        )];
        for schema in &self.schemas {
            options.push(ComboOption::plain(schema.clone()));
        }
        if !selected.is_empty() && !self.schemas.iter().any(|schema| schema == selected) {
            options.push(ComboOption::plain(selected.to_string()));
        }
        options
    }

    fn target_schema_options(&self) -> Vec<ComboOption> {
        let current = self
            .form_extension()
            .and_then(|ext| ext.schema.clone())
            .unwrap_or_default();
        self.schemas
            .iter()
            .filter(|schema| schema.as_str() != current)
            .map(|schema| ComboOption::plain(schema.clone()))
            .collect()
    }

    fn rebuild_schema_combo(&mut self, cx: &mut Context<'_, Self>) {
        self.schema_combo = None;
        if self.mode != ExtensionMode::Install {
            return;
        }
        let Some(info) = self.form_version_info().cloned() else {
            return;
        };
        if !info.relocatable {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let selected = self.form.schema.clone();
        let options = self.schema_options(&selected);
        self.schema_combo = Some(make_schema_combo(theme, options, selected, weak, cx));
    }

    fn set_form_version(&mut self, value: String, cx: &mut Context<'_, Self>) {
        if self.mode != ExtensionMode::Install && self.mode != ExtensionMode::Update {
            return;
        }
        self.form.version = value;
        if self.mode == ExtensionMode::Install {
            if let Some(info) = self.form_version_info().cloned() {
                self.form.schema = if info.relocatable {
                    info.schema.unwrap_or_default()
                } else {
                    String::new()
                };
            }
            self.rebuild_schema_combo(cx);
        }
        self.form_error = None;
        cx.notify();
    }

    fn set_form_schema(&mut self, value: String, cx: &mut Context<'_, Self>) {
        self.form.schema = value;
        self.form_error = None;
        cx.notify();
    }

    fn set_form_comment(&mut self, value: String, cx: &mut Context<'_, Self>) {
        self.form.comment = value;
        self.form_error = None;
        cx.notify();
    }

    fn toggle_cascade(&mut self, cx: &mut Context<'_, Self>) {
        self.form.cascade = !self.form.cascade;
        self.form_error = None;
        cx.notify();
    }

    fn start_install_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(ext) = self.selected_extension().cloned() else {
            return;
        };
        if ext.is_installed() {
            return;
        }
        let version = if ext.default_version.is_empty() {
            ext.versions
                .last()
                .map(|info| info.version.clone())
                .unwrap_or_default()
        } else {
            ext.default_version.clone()
        };
        let schema = ext
            .version_info(&version)
            .filter(|info| info.relocatable)
            .and_then(|info| info.schema.clone())
            .unwrap_or_default();
        self.mode = ExtensionMode::Install;
        self.form = ExtensionForm {
            name: ext.name,
            version,
            schema,
            cascade: false,
            comment: String::new(),
        };
        self.form_error = None;
        self.status = None;
        self.create_form_widgets(cx);
        cx.notify();
    }

    fn start_update_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(ext) = self.selected_extension().cloned() else {
            return;
        };
        if !ext.is_installed() || ext.update_versions.is_empty() {
            return;
        }
        let version = if ext.update_versions.contains(&ext.default_version) {
            ext.default_version.clone()
        } else {
            ext.update_versions.first().cloned().unwrap_or_default()
        };
        self.mode = ExtensionMode::Update;
        self.form = ExtensionForm {
            name: ext.name,
            version,
            ..ExtensionForm::default()
        };
        self.form_error = None;
        self.status = None;
        self.create_form_widgets(cx);
        cx.notify();
    }

    fn start_set_schema_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(ext) = self.selected_extension().cloned() else {
            return;
        };
        if !ext.is_installed() || !ext.relocatable {
            return;
        }
        let targets: Vec<String> = self
            .schemas
            .iter()
            .filter(|schema| Some(schema.as_str()) != ext.schema.as_deref())
            .cloned()
            .collect();
        let Some(target) = targets.first().cloned() else {
            self.status = Some(t!("extension.no_schema_target").to_string());
            cx.notify();
            return;
        };
        self.mode = ExtensionMode::SetSchema;
        self.form = ExtensionForm {
            name: ext.name,
            schema: target,
            ..ExtensionForm::default()
        };
        self.form_error = None;
        self.status = None;
        self.create_form_widgets(cx);
        cx.notify();
    }

    fn start_comment_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(ext) = self.selected_extension().cloned() else {
            return;
        };
        if !ext.is_installed() {
            return;
        }
        self.mode = ExtensionMode::Comment;
        self.form = ExtensionForm {
            name: ext.name,
            comment: ext.comment,
            ..ExtensionForm::default()
        };
        self.form_error = None;
        self.status = None;
        self.create_form_widgets(cx);
        cx.notify();
    }

    fn start_drop_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(ext) = self.selected_extension().cloned() else {
            return;
        };
        if !ext.is_installed() {
            return;
        }
        self.mode = ExtensionMode::Drop;
        self.form = ExtensionForm {
            name: ext.name,
            ..ExtensionForm::default()
        };
        self.form_error = None;
        self.status = None;
        self.create_form_widgets(cx);
        cx.notify();
    }

    fn current_change(&self) -> Option<ExtensionChange> {
        let name = self.form.name.clone();
        if name.is_empty() {
            return None;
        }
        match self.mode {
            ExtensionMode::Browse => None,
            ExtensionMode::Install => {
                let info = self.form_version_info();
                let schema = if info.is_some_and(|info| info.relocatable) {
                    Some(self.form.schema.clone()).filter(|schema| !schema.trim().is_empty())
                } else {
                    None
                };
                Some(ExtensionChange::Install {
                    name,
                    schema,
                    version: Some(self.form.version.clone())
                        .filter(|version| !version.trim().is_empty()),
                    cascade: self.form.cascade && self.cascade_supported,
                    comment: Some(self.form.comment.clone())
                        .filter(|comment| !comment.trim().is_empty()),
                })
            }
            ExtensionMode::Update => Some(ExtensionChange::Update {
                name,
                version: Some(self.form.version.clone())
                    .filter(|version| !version.trim().is_empty()),
            }),
            ExtensionMode::SetSchema => {
                let schema = self.form.schema.trim();
                if schema.is_empty() {
                    return None;
                }
                Some(ExtensionChange::SetSchema {
                    name,
                    schema: schema.to_string(),
                })
            }
            ExtensionMode::Comment => Some(ExtensionChange::Comment {
                name,
                comment: Some(self.form.comment.clone())
                    .filter(|comment| !comment.trim().is_empty()),
            }),
            ExtensionMode::Drop => Some(ExtensionChange::Drop {
                name,
                cascade: self.form.cascade,
            }),
        }
    }

    fn preview_sql(&self) -> String {
        match self.current_change() {
            Some(change) => self.connection.extension_sql(&self.database, &change),
            None => String::new(),
        }
    }

    fn missing_requires(&self) -> Vec<String> {
        let Some(info) = self.form_version_info() else {
            return Vec::new();
        };
        info.requires
            .iter()
            .filter(|required| {
                !self
                    .extensions
                    .iter()
                    .any(|ext| ext.name == **required && ext.is_installed())
            })
            .cloned()
            .collect()
    }

    fn submit_form(&mut self, cx: &mut Context<'_, Self>) {
        if self.saving {
            return;
        }
        let Some(change) = self.current_change() else {
            return;
        };
        let name = change.name().to_string();
        let connection = self.connection.clone();
        let runtime = self.runtime.clone();
        let database = self.database.clone();
        let connection_index = self.connection_index;
        let app = self.app.clone();
        self.saving = true;
        self.form_error = None;
        self.status = None;
        cx.spawn(async move |this, cx| {
            let task_database = database.clone();
            let result = runtime
                .spawn(async move { connection.apply_extension(&task_database, &change).await })
                .await;
            let _ = this.update(cx, |manager, cx| {
                manager.saving = false;
                match result {
                    Ok(Ok(())) => {
                        manager.mode = ExtensionMode::Browse;
                        manager.status = Some(t!("extension.applied", name = name).to_string());
                        manager.reset_form();
                        let _ = app.update(cx, |app, cx| {
                            app.refresh_database_after_extension_change(
                                connection_index,
                                &database,
                                cx,
                            );
                        });
                        manager.load(cx);
                    }
                    Ok(Err(error)) => {
                        manager.form_error = Some(super::widgets::error_text(&error));
                    }
                    Err(error) => {
                        manager.form_error = Some(super::widgets::error_text(&Error::other(error)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn make_search_input(
    theme: Theme,
    weak: WeakEntity<ExtensionManager>,
    cx: &mut Context<'_, ExtensionManager>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(
            theme,
            "",
            TextInputOptions {
                placeholder: t!("extension.search").to_string().into(),
                icon: Some("icons/search.svg"),
                clearable: true,
                size: Some(gpui_kit::component::Size::XSmall),
                ..TextInputOptions::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = weak.update(cx, |manager, cx| {
                manager.search = text.to_string();
                cx.notify();
            });
        }))
    })
}

fn make_comment_input(
    theme: Theme,
    initial: String,
    weak: WeakEntity<ExtensionManager>,
    cx: &mut Context<'_, ExtensionManager>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(
            theme,
            initial,
            TextInputOptions {
                placeholder: t!("extension.comment_placeholder").to_string().into(),
                ..TextInputOptions::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let text = text.to_string();
            let _ = weak.update(cx, |manager, cx| manager.set_form_comment(text, cx));
        }))
    })
}

fn make_version_combo(
    theme: Theme,
    options: Vec<ComboOption>,
    selected: String,
    weak: WeakEntity<ExtensionManager>,
    cx: &mut Context<'_, ExtensionManager>,
) -> Entity<ComboBox> {
    cx.new(|cx| {
        ComboBox::new(theme, options, selected, 240.0, cx)
            .full_width()
            .on_select(Rc::new(move |value, _window, cx| {
                let value = value.to_string();
                let _ = weak.update(cx, |manager, cx| manager.set_form_version(value, cx));
            }))
    })
}

fn make_schema_combo(
    theme: Theme,
    options: Vec<ComboOption>,
    selected: String,
    weak: WeakEntity<ExtensionManager>,
    cx: &mut Context<'_, ExtensionManager>,
) -> Entity<ComboBox> {
    cx.new(|cx| {
        ComboBox::new(theme, options, selected, 240.0, cx)
            .full_width()
            .on_select(Rc::new(move |value, _window, cx| {
                let value = value.to_string();
                let _ = weak.update(cx, |manager, cx| manager.set_form_schema(value, cx));
            }))
    })
}

impl Render for ExtensionManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let radii = ui::window_radii(window, cx);
        let title = format!(
            "{} - {} - {}",
            self.connection_name,
            self.database,
            t!("extension.title")
        );
        div()
            .id("extension-manager")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.editor_bg))
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .text_color(rgb(theme.text))
            .text_size(px(12.5))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" || this.saving {
                    return;
                }
                if this.mode != ExtensionMode::Browse {
                    this.cancel_form(cx);
                } else {
                    window.remove_window();
                }
            }))
            .child(ui::window_title_bar(title, theme, None))
            .child(self.render_toolbar(cx))
            .child(self.render_body(cx))
            .child(self.render_footer(radii, cx))
    }
}

impl ExtensionManager {
    fn render_toolbar(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(38.0))
            .flex_none()
            .px_3()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .w(px(240.0))
                    .h(px(24.0))
                    .flex_none()
                    .child(self.search_input.clone()),
            );
        for filter in ExtensionFilter::ALL {
            let active = self.filter == filter;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!(
                        "extension-filter-{}",
                        filter.id()
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(22.0))
                    .px_2()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .when(active, move |style| {
                        style
                            .bg(rgb(theme.brand_muted))
                            .text_color(rgb(theme.text))
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, move |style| {
                        style
                            .text_color(rgb(theme.text_muted))
                            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_filter(filter, cx);
                    }))
                    .child(t!(filter.label_key()).to_string()),
            );
        }
        bar = bar
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(
                        t!(
                            "extension.count",
                            installed = self.installed_count(),
                            total = self.extensions.len()
                        )
                        .to_string(),
                    ),
            )
            .child(ui::button(
                "extension-refresh",
                t!("common.refresh").to_string(),
                if self.loading || self.saving {
                    ButtonKind::Disabled
                } else {
                    ButtonKind::Normal
                },
                theme,
                cx.listener(|this, _event, _window, cx| {
                    if !this.loading && !this.saving {
                        this.load(cx);
                    }
                }),
            ));
        bar.into_any_element()
    }

    fn render_body(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(self.render_list(cx))
            .child(self.render_detail(cx))
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let filtered = self.filtered_extensions();
        let mut list = div()
            .flex()
            .flex_col()
            .w(px(430.0))
            .flex_none()
            .min_h(px(0.0))
            .border_r_1()
            .border_color(rgb(theme.border))
            .child(
                ui::detail_header_row(theme)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(11.5))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("extension.name").to_string()),
                    )
                    .child(
                        div()
                            .w(px(64.0))
                            .flex_none()
                            .text_size(px(11.5))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("extension.version").to_string()),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .flex_none()
                            .text_size(px(11.5))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("extension.status").to_string()),
                    ),
            );
        let mut rows = div()
            .id("extension-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll();
        if self.loading && self.extensions.is_empty() {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .py_8()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("extension.loading").to_string()),
            );
        } else if let Some(error) = &self.load_error {
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(SelectableText::new("extension-load-error", error.clone())),
            );
        } else if filtered.is_empty() {
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .py_8()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("extension.empty").to_string()),
            );
        } else {
            for ext in filtered {
                let name = ext.name.clone();
                let selected = self.selected.as_deref() == Some(name.as_str());
                let installed = ext.is_installed();
                let has_update = installed && !ext.update_versions.is_empty();
                let version_text = ext
                    .installed_version
                    .clone()
                    .unwrap_or_else(|| ext.default_version.clone());
                let status_label = if !installed {
                    t!("extension.available_flag").to_string()
                } else if has_update {
                    t!("extension.update_available").to_string()
                } else {
                    t!("extension.installed").to_string()
                };
                let row_id = format!("extension-row-{name}");
                let name_id = format!("extension-row-name-{name}");
                rows = rows.child(
                    ui::detail_row(row_id, selected, theme)
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.select_extension(name.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    svg()
                                        .path("icons/extension.svg")
                                        .w(px(14.0))
                                        .h(px(14.0))
                                        .flex_none()
                                        .text_color(rgb(if installed {
                                            theme.icon_functions
                                        } else {
                                            theme.text_muted
                                        })),
                                )
                                .child(ui::detail_cell_text(name_id, ext.name.clone()).flex_1()),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(rgb(theme.text_muted))
                                .child(version_text),
                        )
                        .child(
                            div()
                                .w(px(76.0))
                                .flex_none()
                                .child(ui::tag_chip(status_label, theme)),
                        ),
                );
            }
        }
        list = list.child(rows);
        list.into_any_element()
    }

    fn render_detail(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        if self.mode != ExtensionMode::Browse {
            return self.render_form(cx);
        }
        let theme = self.theme;
        let Some(ext) = self.selected_extension().cloned() else {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .flex_1()
                .min_w(px(0.0))
                .text_color(rgb(theme.text_muted))
                .child(t!("extension.no_selection").to_string())
                .into_any_element();
        };
        let installed = ext.is_installed();
        let mut detail = div()
            .id("extension-detail")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p_4()
            .gap_3();
        let status_label = if !installed {
            t!("extension.available_flag").to_string()
        } else if !ext.update_versions.is_empty() {
            t!("extension.update_available").to_string()
        } else {
            t!("extension.installed").to_string()
        };
        detail = detail.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    svg()
                        .path("icons/extension.svg")
                        .w(px(22.0))
                        .h(px(22.0))
                        .flex_none()
                        .text_color(rgb(theme.icon_functions)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(ext.name.clone()),
                )
                .child(ui::tag_chip(status_label, theme)),
        );
        if !ext.comment.trim().is_empty() {
            detail = detail.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(ext.comment.clone()),
            );
        }
        detail = detail
            .child(property_row(
                theme,
                t!("extension.installed_version").to_string(),
                div()
                    .child(
                        ext.installed_version
                            .clone()
                            .unwrap_or_else(|| t!("extension.not_installed").to_string()),
                    )
                    .into_any_element(),
            ))
            .child(property_row(
                theme,
                t!("extension.default_version").to_string(),
                div()
                    .child(if ext.default_version.is_empty() {
                        "—".to_string()
                    } else {
                        ext.default_version.clone()
                    })
                    .into_any_element(),
            ))
            .child(property_row(
                theme,
                t!("extension.schema").to_string(),
                div()
                    .child(ext.schema.clone().unwrap_or_else(|| "—".to_string()))
                    .into_any_element(),
            ))
            .child(property_row(
                theme,
                t!("extension.relocatable").to_string(),
                div()
                    .child(if ext.relocatable {
                        t!("common.yes").to_string()
                    } else {
                        t!("common.no").to_string()
                    })
                    .into_any_element(),
            ));
        if installed && !ext.owner.is_empty() {
            detail = detail.child(property_row(
                theme,
                t!("extension.owner").to_string(),
                div().child(ext.owner.clone()).into_any_element(),
            ));
        }
        let requires: AnyElement = if ext.requires.is_empty() {
            div()
                .text_color(rgb(theme.text_muted))
                .child(t!("extension.requires_none").to_string())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_1()
                .children(
                    ext.requires
                        .iter()
                        .map(|required| ui::tag_chip(required.clone(), theme)),
                )
                .into_any_element()
        };
        detail = detail.child(property_row(
            theme,
            t!("extension.requires").to_string(),
            requires,
        ));
        let updates_text = if ext.update_versions.is_empty() {
            t!("extension.no_update").to_string()
        } else {
            ext.update_versions.join(", ")
        };
        detail = detail.child(property_row(
            theme,
            t!("extension.update_versions").to_string(),
            div().child(updates_text).into_any_element(),
        ));
        let versions_text = if ext.versions.is_empty() {
            "—".to_string()
        } else {
            ext.versions
                .iter()
                .map(|version| version.version.clone())
                .collect::<Vec<_>>()
                .join(", ")
        };
        detail = detail.child(property_row(
            theme,
            t!("extension.available_versions").to_string(),
            div().child(versions_text).into_any_element(),
        ));
        detail.into_any_element()
    }

    fn render_form(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let ext_name = self.form.name.clone();
        let title = match self.mode {
            ExtensionMode::Install => t!("extension.install_title").to_string(),
            ExtensionMode::Update => t!("extension.update_title").to_string(),
            ExtensionMode::SetSchema => t!("extension.set_schema_title").to_string(),
            ExtensionMode::Comment => t!("extension.comment_title").to_string(),
            ExtensionMode::Drop => t!("extension.drop_title").to_string(),
            ExtensionMode::Browse => String::new(),
        };
        let mut body = div()
            .id("extension-form")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(theme.text_muted))
                            .child(ext_name),
                    ),
            );

        match self.mode {
            ExtensionMode::Browse => {}
            ExtensionMode::Install => {
                if let Some(combo) = self.version_combo.clone() {
                    body = body.child(form_row(
                        theme,
                        t!("extension.version").to_string(),
                        div()
                            .w(px(260.0))
                            .h(px(24.0))
                            .child(combo)
                            .into_any_element(),
                    ));
                }
                let info = self.form_version_info().cloned();
                let relocatable = info.as_ref().is_some_and(|info| info.relocatable);
                if relocatable {
                    if let Some(combo) = self.schema_combo.clone() {
                        body = body.child(form_row(
                            theme,
                            t!("extension.schema").to_string(),
                            div()
                                .w(px(260.0))
                                .h(px(24.0))
                                .child(combo)
                                .into_any_element(),
                        ));
                    }
                } else {
                    let fixed = info
                        .as_ref()
                        .and_then(|info| info.schema.clone())
                        .map(|schema| t!("extension.fixed_schema", schema = schema).to_string())
                        .unwrap_or_else(|| t!("extension.no_schema").to_string());
                    body = body.child(form_row(
                        theme,
                        t!("extension.schema").to_string(),
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text_muted))
                            .child(fixed)
                            .into_any_element(),
                    ));
                }
                if let Some(info) = info.as_ref() {
                    let missing = self.missing_requires();
                    if !missing.is_empty() {
                        let message = if self.cascade_supported {
                            t!("extension.requires_missing", names = missing.join(", "))
                        } else {
                            t!(
                                "extension.requires_missing_manual",
                                names = missing.join(", ")
                            )
                        };
                        body = body.child(warning_line(theme, message.to_string()));
                    }
                    if info.superuser {
                        body = body.child(warning_line(
                            theme,
                            t!("extension.superuser_required").to_string(),
                        ));
                    }
                }
                if self.cascade_supported {
                    body = body.child(self.render_cascade_row(cx));
                }
                if let Some(input) = self.comment_input.clone() {
                    body = body.child(form_row(
                        theme,
                        t!("extension.comment").to_string(),
                        div()
                            .w(px(260.0))
                            .h(px(24.0))
                            .child(input)
                            .into_any_element(),
                    ));
                }
            }
            ExtensionMode::Update => {
                let current = self
                    .form_extension()
                    .and_then(|ext| ext.installed_version.clone())
                    .unwrap_or_default();
                body = body.child(form_row(
                    theme,
                    t!("extension.installed_version").to_string(),
                    div().child(current).into_any_element(),
                ));
                if let Some(combo) = self.version_combo.clone() {
                    body = body.child(form_row(
                        theme,
                        t!("extension.target_version").to_string(),
                        div()
                            .w(px(260.0))
                            .h(px(24.0))
                            .child(combo)
                            .into_any_element(),
                    ));
                }
            }
            ExtensionMode::SetSchema => {
                let current = self
                    .form_extension()
                    .and_then(|ext| ext.schema.clone())
                    .unwrap_or_default();
                body = body.child(form_row(
                    theme,
                    t!("extension.current_schema").to_string(),
                    div().child(current).into_any_element(),
                ));
                if let Some(combo) = self.schema_combo.clone() {
                    body = body.child(form_row(
                        theme,
                        t!("extension.target_schema").to_string(),
                        div()
                            .w(px(260.0))
                            .h(px(24.0))
                            .child(combo)
                            .into_any_element(),
                    ));
                }
            }
            ExtensionMode::Comment => {
                if let Some(input) = self.comment_input.clone() {
                    body = body.child(form_row(
                        theme,
                        t!("extension.comment").to_string(),
                        div()
                            .w(px(260.0))
                            .h(px(24.0))
                            .child(input)
                            .into_any_element(),
                    ));
                }
            }
            ExtensionMode::Drop => {
                body = body.child(warning_line(
                    theme,
                    t!("extension.drop_warning").to_string(),
                ));
                if self.form.cascade {
                    body = body.child(warning_line(
                        theme,
                        t!("extension.drop_cascade_warning").to_string(),
                    ));
                }
                body = body.child(self.render_cascade_row(cx));
            }
        }

        body = body.child(self.render_sql_preview(cx));
        if let Some(error) = &self.form_error {
            body = body.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(SelectableText::new("extension-form-error", error.clone())),
            );
        }
        body.into_any_element()
    }

    fn render_cascade_row(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id("extension-cascade")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        if !this.saving {
                            this.toggle_cascade(cx);
                        }
                    }))
                    .child(checkbox_box(self.form.cascade, theme))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .child(t!("extension.cascade").to_string()),
                    ),
            )
            .child(
                div()
                    .pl(px(22.0))
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("extension.cascade_hint").to_string()),
            )
            .into_any_element()
    }

    fn render_sql_preview(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let sql = self.preview_sql();
        let editor = self
            .preview_editor
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    ui::SqlEditor::new(cx).options(ui::SqlEditorOptions {
                        language: "sql".into(),
                        font_family: "Consolas".into(),
                        font_size: 12.0,
                        line_number: false,
                        readonly: true,
                    })
                })
            })
            .clone();
        if editor.read(cx).text() != sql {
            editor.update(cx, |editor, cx| editor.set_text(sql, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("extension.sql_preview").to_string()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .h(px(110.0))
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.editor_bg))
                    .child(editor),
            )
            .into_any_element()
    }

    fn render_footer(&self, radii: Corners<Pixels>, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let status = if self.saving {
            Some(t!("extension.preparing").to_string())
        } else {
            self.status.clone()
        };
        let mut buttons = div().flex().flex_row().items_center().gap_2().flex_none();
        if self.mode == ExtensionMode::Browse {
            if let Some(ext) = self.selected_extension() {
                let installed = ext.is_installed();
                if installed {
                    let can_update = !ext.update_versions.is_empty() && !self.saving;
                    let can_schema = ext.relocatable && !self.saving;
                    let enabled = !self.saving && !self.loading;
                    buttons = buttons
                        .child(ui::button(
                            "extension-action-update",
                            t!("extension.update").to_string(),
                            if can_update {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Disabled
                            },
                            theme,
                            cx.listener(|this, _event, _window, cx| {
                                if !this.saving && !this.loading {
                                    this.start_update_form(cx);
                                }
                            }),
                        ))
                        .child(ui::button(
                            "extension-action-schema",
                            t!("extension.set_schema").to_string(),
                            if can_schema {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Disabled
                            },
                            theme,
                            cx.listener(|this, _event, _window, cx| {
                                if !this.saving && !this.loading {
                                    this.start_set_schema_form(cx);
                                }
                            }),
                        ))
                        .child(ui::button(
                            "extension-action-comment",
                            t!("extension.edit_comment").to_string(),
                            if enabled {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Disabled
                            },
                            theme,
                            cx.listener(|this, _event, _window, cx| {
                                if !this.saving && !this.loading {
                                    this.start_comment_form(cx);
                                }
                            }),
                        ))
                        .child(ui::button(
                            "extension-action-drop",
                            t!("extension.drop").to_string(),
                            if enabled {
                                ButtonKind::Danger
                            } else {
                                ButtonKind::Disabled
                            },
                            theme,
                            cx.listener(|this, _event, _window, cx| {
                                if !this.saving && !this.loading {
                                    this.start_drop_form(cx);
                                }
                            }),
                        ));
                } else {
                    buttons = buttons.child(ui::button(
                        "extension-action-install",
                        t!("extension.install").to_string(),
                        if !self.saving && !self.loading {
                            ButtonKind::Default
                        } else {
                            ButtonKind::Disabled
                        },
                        theme,
                        cx.listener(|this, _event, _window, cx| {
                            if !this.saving && !this.loading {
                                this.start_install_form(cx);
                            }
                        }),
                    ));
                }
            }
        } else {
            buttons = buttons
                .child(ui::button(
                    "extension-form-cancel",
                    t!("form.cancel").to_string(),
                    if self.saving {
                        ButtonKind::Disabled
                    } else {
                        ButtonKind::Normal
                    },
                    theme,
                    cx.listener(|this, _event, _window, cx| this.cancel_form(cx)),
                ))
                .child(ui::button(
                    "extension-form-execute",
                    if self.saving {
                        t!("extension.preparing").to_string()
                    } else {
                        match self.mode {
                            ExtensionMode::Install => t!("extension.install"),
                            ExtensionMode::Update => t!("extension.update"),
                            ExtensionMode::SetSchema => t!("extension.set_schema"),
                            ExtensionMode::Comment => t!("design.save"),
                            ExtensionMode::Drop => t!("extension.drop"),
                            ExtensionMode::Browse => t!("extension.execute"),
                        }
                        .to_string()
                    },
                    if self.saving || self.current_change().is_none() {
                        ButtonKind::Disabled
                    } else if self.mode == ExtensionMode::Drop {
                        ButtonKind::Danger
                    } else {
                        ButtonKind::Default
                    },
                    theme,
                    cx.listener(|this, _event, _window, cx| this.submit_form(cx)),
                ));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .w_full()
            .flex_none()
            .px_4()
            .py_2()
            .bg(rgb(theme.dialog_bg))
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .when_some(status, |bar, status| {
                        bar.child(SelectableText::new("extension-status", status))
                    }),
            )
            .child(buttons)
            .into_any_element()
    }
}

fn property_row(theme: Theme, label: String, value: AnyElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_3()
        .child(
            div()
                .w(px(120.0))
                .flex_none()
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .child(label),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .child(value),
        )
}

fn form_row(theme: Theme, label: String, control: AnyElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .min_h(px(24.0))
        .child(
            div()
                .w(px(120.0))
                .flex_none()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(label),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .child(control),
        )
}

fn warning_line(theme: Theme, message: String) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .text_size(px(12.0))
        .text_color(rgb(theme.warning))
        .child(message)
        .into_any_element()
}

impl AppView {
    /// Open the extension manager for one database (a `DriverCapability::Extensions` engine).
    pub(super) fn open_extension_manager(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.driver_supports(connection_index, DriverCapability::Extensions) {
            return;
        }
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        let Some(connection) = self.connection_arc(connection_index) else {
            self.error_dialog = Some(t!("info.not_connected").to_string());
            cx.notify();
            return;
        };
        let same = self.extension_manager.as_ref().is_some_and(|manager| {
            manager.read(cx).connection_index() == connection_index
                && manager.read(cx).database() == database
        });
        if same && self.extension_window.is_some() {
            self.focus_extension_manager(cx);
            if self.extension_window.is_some() {
                return;
            }
        }
        if let Some(handle) = self.extension_window.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        self.extension_manager = None;

        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let theme = self.theme;
        let runtime = self.runtime.clone();
        let app = cx.weak_entity();
        let manager = cx.new(|cx| {
            ExtensionManager::new(
                connection,
                connection_name.clone(),
                database.clone(),
                connection_index,
                app,
                runtime,
                theme,
                cx,
            )
        });
        manager.update(cx, |manager, cx| manager.load(cx));
        self.extension_manager = Some(manager.clone());
        let focus = manager.read(cx).focus_handle();
        let title = format!(
            "{} - {} - {}",
            connection_name,
            database,
            t!("extension.title")
        );
        let weak = cx.weak_entity();
        cx.defer(move |cx: &mut App| {
            let Some(_app) = weak.upgrade() else {
                return;
            };
            let bounds = Bounds::centered(None, size(px(980.0), px(660.0)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..ui::window_options(title)
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    crate::win_resize::install(window);
                    window.activate_window();
                    let root = cx.new(|cx| gpui_kit::component::Root::new(manager, window, cx));
                    window.focus(&focus, cx);
                    root
                },
            );
            store_opened_window(weak.clone(), opened, cx, |app, handle| {
                app.extension_window = Some(handle);
            });
        });
        cx.notify();
    }

    fn focus_extension_manager(&mut self, cx: &mut Context<'_, Self>) {
        let Some(handle) = self.extension_window else {
            return;
        };
        let focused = handle
            .update(cx, |_, window, _| {
                window.activate_window();
                window.refresh();
            })
            .is_ok();
        if !focused {
            self.extension_window = None;
            self.extension_manager = None;
        }
    }

    /// Close the extension manager when its connection is disconnected.
    pub(super) fn close_extension_manager_for_connection(
        &mut self,
        connection: &Arc<dyn Connection>,
        cx: &mut Context<'_, Self>,
    ) {
        let belongs = self
            .extension_manager
            .as_ref()
            .is_some_and(|manager| Arc::ptr_eq(manager.read(cx).connection(), connection));
        if !belongs {
            return;
        }
        let handle = self.extension_window.take();
        self.extension_manager = None;
        cx.notify();
        if let Some(handle) = handle {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    /// Reload the tables/routines/schemas of the database whose extensions changed, so objects
    /// created or removed by an extension appear in the connection tree.
    pub(super) fn refresh_database_after_extension_change(
        &mut self,
        connection_index: usize,
        database: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        let Some(database_index) = self.database_index_by_name(connection_index, database) else {
            return;
        };
        let Some(database_node) =
            self.connections
                .get(connection_index)
                .and_then(|node| match &node.databases {
                    Loadable::Loaded(databases) => databases.get(database_index),
                    _ => None,
                })
        else {
            return;
        };
        let tables = matches!(
            database_node.tables,
            Loadable::Loaded(_) | Loadable::Failed(_)
        );
        let routines = matches!(
            database_node.routines,
            Loadable::Loaded(_) | Loadable::Failed(_)
        );
        let schemas = database_node
            .schemas
            .as_ref()
            .is_some_and(|schemas| matches!(schemas, Loadable::Loaded(_) | Loadable::Failed(_)));
        if tables {
            self.reload_tables(connection_index, database_index, cx);
        }
        if routines {
            self.reload_routines(&connection, database, cx);
        }
        if schemas {
            self.load_schemas(
                connection_index,
                database_index,
                connection,
                database.to_string(),
                cx,
            );
        }
        cx.notify();
    }
}
