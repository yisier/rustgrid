//! The New/Edit Connection window (新建连接 / 编辑连接).
//!
//! A separate OS window styled like the reference design: the shared title bar, a minimal tab bar
//! with an underline, one-column pages with labels above large inputs, and a footer with 重置 /
//! 测试连接 / 保存并连接.

use std::rc::Rc;

use gpui_kit::base::SelectableText;
use rfd::AsyncFileDialog;

use super::file_dialog::open_dialog;
use super::*;

/// A text field outside the six general fields.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FormExtra {
    TlsCa,
    TlsCert,
    TlsKey,
    ConnectTimeout,
    QueryTimeout,
    KeepaliveInterval,
    InitSql,
}

impl FormExtra {
    fn key(self) -> &'static str {
        match self {
            FormExtra::TlsCa => "form-tls-ca",
            FormExtra::TlsCert => "form-tls-cert",
            FormExtra::TlsKey => "form-tls-key",
            FormExtra::ConnectTimeout => "form-connect-timeout",
            FormExtra::QueryTimeout => "form-query-timeout",
            FormExtra::KeepaliveInterval => "form-keepalive-interval",
            FormExtra::InitSql => "form-init-sql",
        }
    }
}

/// One editable field of a tunnel layer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TunnelField {
    Host,
    Port,
    Username,
    Password,
    KeyPath,
}

/// The text inputs of one tunnel layer, parallel to `form.settings.tunnel`.
pub(super) struct TunnelInputs {
    pub(super) host: Entity<TextInput>,
    pub(super) port: Entity<TextInput>,
    pub(super) username: Entity<TextInput>,
    pub(super) password: Entity<TextInput>,
    pub(super) key_path: Entity<TextInput>,
}

/// `user@host:port`, as far as they are set.
fn remote_label(remote: &rustgrid_core::RemoteOptions) -> String {
    let user = (!remote.username.is_empty()).then(|| format!("{}@", remote.username));
    let port = remote.port.map(|port| format!(":{port}"));
    format!(
        "{}{}{}",
        user.unwrap_or_default(),
        remote.host,
        port.unwrap_or_default()
    )
}

/// Whose SSH settings a set of [`RemoteInputs`] edits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteOwner {
    Connection,
    Workspace,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteField {
    Host,
    Port,
    Username,
    KeyPath,
    Secret,
    ServerPath,
}

pub(super) struct RemoteInputs {
    pub host: Entity<TextInput>,
    pub port: Entity<TextInput>,
    pub username: Entity<TextInput>,
    pub key_path: Entity<TextInput>,
    pub secret: Entity<TextInput>,
    pub server_path: Entity<TextInput>,
}

/// How many database rows the picker builds per frame. An instance with thousands of databases
/// would otherwise lay out every row (and re-do it on each search keystroke, since the search box
/// notifies per character); the capped list says so and the search box reaches the rest. A virtual
/// list is the real fix, but a `uniform_list` needs its own wheel plumbing (see
/// `design_view.rs::render_grid_scaffold`), which is not worth the risk for a dialog page.
const FORM_DB_RENDER_LIMIT: usize = 500;

/// UI state for the connection window's 数据库 (visible-database filter) tab.
#[derive(Default)]
pub(super) struct FormDatabasePicker {
    pub(super) search: String,
    pub(super) search_input: Option<Entity<TextInput>>,
    pub(super) add_text: String,
    pub(super) add_input: Option<Entity<TextInput>>,
    pub(super) only_selected: bool,
    pub(super) server_databases: Vec<String>,
    pub(super) server_loaded: bool,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    pub(super) notice: Option<String>,
    /// Selections pinned to the top for the current load/session so clicking checkboxes does not
    /// reorder rows under the pointer.
    pub(super) pinned_selected: BTreeSet<String>,
    /// Incremented whenever the form resets or starts a new load so stale async results are dropped.
    pub(super) generation: u64,
}

impl FormDatabasePicker {
    pub(super) fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.search.clear();
        self.search_input = None;
        self.add_text.clear();
        self.add_input = None;
        self.only_selected = false;
        self.server_databases.clear();
        self.server_loaded = false;
        self.loading = false;
        self.error = None;
        self.notice = None;
        self.pinned_selected.clear();
    }

    pub(super) fn set_theme(&self, theme: Theme, cx: &mut Context<'_, AppView>) {
        if let Some(input) = self.search_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.add_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
    }
}

/// The root view of the connection OS window. It re-renders whenever `AppView` changes.
pub(super) struct ConnectionWindow {
    app: WeakEntity<AppView>,
    _subscription: Subscription,
}

impl ConnectionWindow {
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

impl Render for ConnectionWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div().into_any_element();
        };
        app.update(cx, |app, cx| app.connection_window_contents(window, cx))
    }
}

impl AppView {
    // ----- Window lifecycle --------------------------------------------------------------------

    /// Open the OS window hosting the connection form (mirrors the Options/Export windows).
    pub(super) fn open_connection_window(
        &mut self,
        name_focus: FocusHandle,
        cx: &mut Context<'_, Self>,
    ) {
        // Only one connection window exists at a time. If it is already open (possibly behind the
        // main window), raise it and focus the alias field instead of silently doing nothing.
        if let Some(handle) = self.connection_window {
            let _ = handle.update(cx, |_, window, cx| {
                window.activate_window();
                window.focus(&name_focus, cx);
                window.refresh();
            });
            return;
        }
        let weak = cx.weak_entity();
        let app_entity = cx.entity();
        let title = self.form_heading();
        cx.defer(move |cx: &mut App| {
            let Some(_app) = weak.upgrade() else {
                return;
            };
            let bounds = Bounds::centered(None, size(px(620.0), px(560.0)), cx);
            let view_weak = weak.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // Below this the one-column form and the 高级 page's side-by-side cards no
                    // longer fit, and their right-hand content is clipped (the form fields are
                    // full width, so there is nothing to wrap around).
                    window_min_size: Some(size(px(560.0), px(440.0))),
                    ..ui::window_options(title)
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    crate::win_resize::install(window);
                    window.activate_window();
                    let view =
                        cx.new(|cx| ConnectionWindow::new(view_weak.clone(), &app_entity, cx));
                    let root = cx.new(|cx| gpui_kit::component::Root::new(view, window, cx));
                    window.focus(&name_focus, cx);
                    root
                },
            );
            store_opened_window(weak.clone(), opened, cx, |app, handle| {
                app.connection_window = Some(handle);
            });
        });
    }

    /// Drop the form state (the window, if any, is handled by the caller).
    pub(super) fn clear_form_state(&mut self) {
        self.form = None;
        self.form_initial = None;
        self.form_inputs = None;
        self.form_odbc_driver = None;
        self.form_errors.clear();
        self.form_tunnel_errors.clear();
        self.form_remote_errors = false;
        self.form_extra_inputs.clear();
        self.form_engine_inputs.clear();
        self.form_tunnel_inputs.clear();
        self.form_remote_inputs = None;
        self.form_connection_string = None;
        self.form_notice = None;
        self.form_select_open = false;
        self.form_tunnel_select_open = false;
        self.form_engine_select_open = None;
        self.form_db_picker.clear();
        self.editing = None;
        self.cancel_test_attempt();
    }

    /// Close the connection window (from a footer button or a successful save) and drop its state.
    ///
    /// The window is removed on the next effect flush instead of synchronously: removing a window
    /// fires gpui's window-closed observers, and the app's observer re-enters `AppView`. On the
    /// save path this runs from inside an `AppView` update, so a synchronous removal would
    /// double-lease the entity and panic; deferring lets the current update cycle unwind first.
    pub(super) fn close_connection_window(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.connection_window.take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
        self.clear_form_state();
        cx.notify();
    }

    /// Close the window from its own key handler (ESC).
    fn cancel_connection_form(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.connection_window = None;
        self.clear_form_state();
        window.remove_window();
        cx.notify();
    }

    /// The window's titlebar text: `Name - New Connection` / `Name - Edit Connection`.
    fn form_heading(&self) -> String {
        let title = if self.editing.is_some() {
            t!("form.edit_title")
        } else {
            t!("form.title")
        };
        let name = self
            .form
            .as_ref()
            .map(|form| form.name.trim().to_string())
            .unwrap_or_default();
        let name = if name.is_empty() {
            t!("app.title").to_string()
        } else {
            name
        };
        format!("{name} - {title}")
    }

    /// The whole window: header, tab bar, the page and the footer.
    pub(super) fn connection_window_contents(
        &self,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let radii = ui::window_radii(window, cx);

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.dialog_bg))
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .text_color(rgb(theme.text))
            .track_focus(&self.form_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_connection_form(window, cx);
                }
            }))
            .child(self.form_titlebar())
            .child(self.form_tab_strip(cx))
            .child(self.form_error_banner())
            .child(
                div()
                    .id("form-page")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .px_5()
                    .py_3()
                    .child(self.form_page(cx)),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .child(self.form_footer(cx)),
            );

        if self.form_select_open {
            root = root.child(self.render_select_menu(cx));
        }
        if self.form_tunnel_select_open {
            root = root.child(self.render_tunnel_auth_menu(cx));
        }
        if self.form_engine_select_open.is_some() {
            root = root.child(self.render_engine_select_menu(cx));
        }

        root.into_any_element()
    }

    /// A fixed error strip under the tab bar. The page body scrolls, so a message rendered at
    /// the bottom of a page could be off-screen; this keeps a failed 测试连接 / 保存 visible.
    fn form_error_banner(&self) -> AnyElement {
        let theme = self.theme;
        match &self.test_status {
            TestStatus::Failed(error) => div()
                .flex_none()
                .w_full()
                .px_6()
                .py_2()
                .border_b_1()
                .border_color(rgb(theme.border))
                .child(
                    div()
                        .w_full()
                        .cursor_text()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.danger))
                        .child(SelectableText::new("form-error", error.clone())),
                )
                .into_any_element(),
            _ => match self.form_notice.clone() {
                Some(notice) => div()
                    .flex_none()
                    .w_full()
                    .px_6()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(notice)
                    .into_any_element(),
                None => div().into_any_element(),
            },
        }
    }

    /// The window titlebar: the shared app chrome with the form's dynamic heading.
    fn form_titlebar(&self) -> impl IntoElement {
        let action = if self.editing.is_some() {
            t!("form.window.edit")
        } else {
            t!("form.window.new")
        };
        // The engine is part of the title so the window reads `New Connection · SQL Server`
        // rather than hard-coding MySQL.
        let title = match self
            .form
            .as_ref()
            .and_then(|form| self.registry.get(&form.driver))
        {
            Some(driver) => format!("{action} · {}", driver.display_name()),
            None => action.to_string(),
        };

        ui::title_bar(self.theme).child(ui::bar_title(title, self.theme))
    }

    /// The tab bar with a black underline on the active tab. The tabs come from the driver's spec
    /// (`form.pages`), so each engine shows its own page set.
    fn form_tab_strip(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let relay = self.relay_label();
        let mut strip = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .flex_none()
            .px_6()
            .bg(rgb(theme.dialog_bg))
            .border_b_1()
            .border_color(rgb(theme.border));

        let Some(form) = self.form.as_ref() else {
            return strip;
        };
        for tab in form.visible_pages() {
            let active = form.page == tab;
            let relay = relay.clone();
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("form-tab-{}", tab.id())))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(40.0))
                    .px_3()
                    .cursor_pointer()
                    .border_b(px(2.0))
                    .border_color(if active {
                        rgb(theme.text)
                    } else {
                        rgba(0x00000000)
                    })
                    .text_color(rgb(if active { theme.text } else { theme.text_muted }))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(!active, move |style| {
                        style.hover(move |style| style.text_color(rgb(theme.text)))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_form_page(tab, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .child(t!(tab.label_key()).to_string()),
                    )
                    .when(
                        tab == ConnectionPage::Databases
                            && form.custom_databases
                            && !form.settings.visible_databases.is_empty(),
                        move |row| {
                            row.child(small_pill(
                                form.settings.visible_databases.len().to_string(),
                                theme,
                            ))
                        },
                    )
                    .when(tab == ConnectionPage::Tunnel, move |row| {
                        row.child(small_pill(relay.clone(), theme))
                    }),
            );
        }

        strip
    }

    /// The current relay mode's short label, for the 隧道/代理 tab badge.
    fn relay_label(&self) -> String {
        match self
            .form
            .as_ref()
            .and_then(|form| form.settings.tunnel.first())
            .map(|layer| layer.kind)
        {
            None => t!("form.tunnel.direct").to_string(),
            Some(kind) => t!(kind.label_key()).to_string(),
        }
    }

    fn set_form_page(&mut self, page: ConnectionPage, cx: &mut Context<'_, Self>) {
        if let Some(form) = self.form.as_mut() {
            form.page = page;
        }
        self.form_select_open = false;
        self.form_tunnel_select_open = false;
        self.form_engine_select_open = None;
        if page == ConnectionPage::Databases
            && self.form.as_ref().is_some_and(|form| form.custom_databases)
            && !self.form_db_picker.server_loaded
            && !self.form_db_picker.loading
        {
            self.load_form_databases(false, cx);
        }
        cx.notify();
    }

    /// The active page's body.
    fn form_page(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let Some(form) = self.form.as_ref() else {
            return div().into_any_element();
        };
        match form.page {
            ConnectionPage::General => self.render_general_page(form, cx).into_any_element(),
            ConnectionPage::Databases => self.render_databases_page(form, cx).into_any_element(),
            ConnectionPage::Tls => self.render_tls_page(form, cx).into_any_element(),
            ConnectionPage::Tunnel => self.render_tunnel_page(form, cx).into_any_element(),
            ConnectionPage::Remote => self.render_remote_page(form, cx).into_any_element(),
            ConnectionPage::Advanced => self.render_advanced_page(form, cx).into_any_element(),
        }
    }

    // ----- 常规 --------------------------------------------------------------------------------

    fn render_general_page(&self, form: &ConnectionForm, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        // The engine is already named in the window title (`编辑连接 · Oracle`) and is chosen from
        // the New Connection menu, so 常规 does not repeat it as a read-only field.
        let input = |field: FormField| -> AnyElement {
            match self
                .form_inputs
                .as_ref()
                .map(|inputs| inputs.get(field).clone())
            {
                Some(input) => div().w_full().child(input).into_any_element(),
                None => div().into_any_element(),
            }
        };
        // A required field flagged by the last 测试连接 / 保存并连接 shows 此项为必填 in place of its
        // normal hint, matching the reference design.
        let error_hint = |field: FormField| -> Option<AnyElement> {
            self.form_errors.contains(&field).then(|| {
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(t!("form.required").to_string())
                    .into_any_element()
            })
        };
        // Standard-field labels, renamed per engine (Oracle's database field is a service name,
        // SQL Server's is the initial database, ...).
        let label = |field: ConnectionStandardField, default_key: &str| -> String {
            form.label_override(field)
                .map(|label| t!(label.label_key).to_string())
                .unwrap_or_else(|| t!(default_key).to_string())
        };
        let label_hint = |field: ConnectionStandardField| -> Option<AnyElement> {
            form.label_override(field)
                .and_then(|label| label.hint_key)
                .map(|key| {
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(theme.text_muted))
                        .child(t!(key).to_string())
                        .into_any_element()
                })
        };

        let mut page = div().flex().flex_col().gap_4();

        // The ODBC layout has its own raw connection-string field.
        if form.home != ConnectionHomePage::Odbc {
            page = page.child(div().flex().flex_row().child(outline_icon_button(
                "form-connection-string",
                "icons/import.svg",
                t!("form.connection_string.button").to_string(),
                theme,
                cx.listener(|this, _event, window, cx| {
                    this.open_connection_string_dialog(window, cx);
                }),
            )));
        }

        match form.home {
            // A file-based engine (SQLite) has no host/port/user/password: it edits one file.
            ConnectionHomePage::File => {
                page = page
                    .child(form_field(
                        label(ConnectionStandardField::Name, "form.alias"),
                        false,
                        None,
                        input(FormField::Name),
                        theme,
                    ))
                    .child(form_field(
                        label(ConnectionStandardField::File, "form.database_file"),
                        true,
                        error_hint(FormField::Database).or_else(|| {
                            label_hint(ConnectionStandardField::File).or_else(|| {
                                Some(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(theme.text_muted))
                                        .child(t!("form.database_file_hint").to_string())
                                        .into_any_element(),
                                )
                            })
                        }),
                        database_file_row(
                            theme,
                            input(FormField::Database),
                            !form.remote_enabled(),
                            cx,
                        ),
                        theme,
                    ));
            }
            // The generic ODBC driver: the plain form, plus the ODBC fields.
            ConnectionHomePage::Odbc => {
                page = page
                    .child(form_field(
                        label(ConnectionStandardField::Name, "form.alias"),
                        false,
                        None,
                        input(FormField::Name),
                        theme,
                    ))
                    .child(form_field(
                        t!("form.odbc.driver").to_string(),
                        false,
                        error_hint(FormField::OdbcDriver),
                        match self.form_odbc_driver.clone() {
                            Some(combo) => div().w_full().child(combo).into_any_element(),
                            // Nothing was enumerated from the system's ODBC driver manager: fall
                            // back to typing the driver name, and say what is missing instead of
                            // showing an empty dropdown that only says 此项为必填.
                            None => div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .w_full()
                                .child(input(FormField::OdbcDriver))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(theme.text_muted))
                                        .child(t!("form.odbc.no_drivers").to_string()),
                                )
                                .into_any_element(),
                        },
                        theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .child(div().flex_1().min_w(px(0.0)).child(form_field(
                                label(ConnectionStandardField::Host, "form.network"),
                                false,
                                error_hint(FormField::Host),
                                input(FormField::Host),
                                theme,
                            )))
                            .child(div().w(px(150.0)).flex_none().child(form_field(
                                label(ConnectionStandardField::Port, "form.port"),
                                false,
                                None,
                                input(FormField::Port),
                                theme,
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_4()
                            .child(form_field(
                                label(ConnectionStandardField::Username, "form.username"),
                                false,
                                None,
                                input(FormField::Username),
                                theme,
                            ))
                            .child(form_field(
                                label(ConnectionStandardField::Password, "form.password"),
                                false,
                                None,
                                input(FormField::Password),
                                theme,
                            )),
                    )
                    .child(form_field(
                        label(ConnectionStandardField::Database, "form.database_optional"),
                        false,
                        None,
                        input(FormField::Database),
                        theme,
                    ))
                    .child(form_field(
                        t!("form.odbc.connection_string").to_string(),
                        false,
                        None,
                        input(FormField::OdbcConnectionString),
                        theme,
                    ))
                    .child(form_field(
                        t!("form.odbc.dsn").to_string(),
                        false,
                        None,
                        input(FormField::OdbcDsn),
                        theme,
                    ))
                    .child(form_field(
                        t!("form.odbc.engine").to_string(),
                        false,
                        None,
                        input(FormField::OdbcEngine),
                        theme,
                    ));
            }
            // A network engine: alias + address/port + credentials + default database.
            ConnectionHomePage::Network => {
                page = page
                    .child(form_field(
                        label(ConnectionStandardField::Name, "form.alias"),
                        false,
                        None,
                        input(FormField::Name),
                        theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .child(
                                div().flex_1().min_w(px(0.0)).child(form_field(
                                    label(ConnectionStandardField::Host, "form.network"),
                                    true,
                                    error_hint(FormField::Host),
                                    match self
                                        .form_inputs
                                        .as_ref()
                                        .map(|inputs| inputs.get(FormField::Host).clone())
                                    {
                                        Some(input) => input.into_any_element(),
                                        None => div().into_any_element(),
                                    },
                                    theme,
                                )),
                            )
                            .child(
                                div().w(px(150.0)).flex_none().child(form_field(
                                    label(ConnectionStandardField::Port, "form.port"),
                                    true,
                                    error_hint(FormField::Port),
                                    match self
                                        .form_inputs
                                        .as_ref()
                                        .map(|inputs| inputs.get(FormField::Port).clone())
                                    {
                                        Some(input) => input.into_any_element(),
                                        None => div().into_any_element(),
                                    },
                                    theme,
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_4()
                            .child(form_field(
                                label(ConnectionStandardField::Username, "form.username"),
                                form.field_required(ConnectionStandardField::Username),
                                error_hint(FormField::Username)
                                    .or_else(|| label_hint(ConnectionStandardField::Username)),
                                input(FormField::Username),
                                theme,
                            ))
                            .child(form_field(
                                label(ConnectionStandardField::Password, "form.password"),
                                false,
                                error_hint(FormField::Password),
                                input(FormField::Password),
                                theme,
                            )),
                    );
            }
        }

        // The engine's own fields for this page, in declaration order. They render **before** the
        // standard "default database" field so that a controlling field (Oracle's 连接类型) sits
        // directly above the target field it controls and keeps the same position no matter which
        // target is shown (服务名/SID, TNS 别名, 连接串, ...).
        for option in self.page_option_elements(form, ConnectionPage::General, cx) {
            page = page.child(option);
        }

        // A file-based engine normally has no credentials, but one that encrypts its file (SQLite
        // with SQLCipher) shows the standard password field as its key. It follows the engine
        // option that turns encryption on, and hides again when that option is off.
        if form.home == ConnectionHomePage::File
            && form.standard_field_visible(ConnectionStandardField::Password)
        {
            page = page.child(form_field(
                label(ConnectionStandardField::Password, "form.password"),
                false,
                error_hint(FormField::Password)
                    .or_else(|| label_hint(ConnectionStandardField::Password)),
                input(FormField::Password),
                theme,
            ));
        }

        // A network engine's default database (Oracle's 服务名/SID, SQL Server's 初始数据库)
        // follows the engine fields and hides when the engine declares it unused (Oracle's TNS /
        // connect-string types).
        if form.home == ConnectionHomePage::Network
            && form.standard_field_visible(ConnectionStandardField::Database)
        {
            page = page.child(form_field(
                label(ConnectionStandardField::Database, "form.database_optional"),
                false,
                error_hint(FormField::Database)
                    .or_else(|| label_hint(ConnectionStandardField::Database)),
                input(FormField::Database),
                theme,
            ));
        }

        // TLS and the tunnel are optional transports: a plain local connection should not show
        // three empty pages. These checkboxes turn them on, which makes the corresponding tab
        // appear (the tab strip lists `visible_pages`).
        if form.pages.contains(&ConnectionPage::Remote)
            && (form.pages.contains(&ConnectionPage::Tls)
                || form.pages.contains(&ConnectionPage::Tunnel)
                || form.pages.contains(&ConnectionPage::Remote))
        {
            page = page.child(self.transport_toggles(form, theme, cx));
        }

        // 记住密码: the network and ODBC layouts both carry credentials; a file engine does only
        // when its password field is shown (SQLCipher's key).
        if form.home != ConnectionHomePage::File
            || form.standard_field_visible(ConnectionStandardField::Password)
            || form.remote_enabled()
        {
            page = page.child(self.save_password_row(form, theme, cx));
        }

        page.into_any_element()
    }

    /// The optional transport switches on 常规 (TLS / tunnel). They only enable the page; the
    /// page's own controls choose the mode or fill the tunnel fields.
    fn transport_toggles(
        &self,
        form: &ConnectionForm,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let tls_on = form.tls_enabled();
        let tunnel_on = form.tunnel_enabled();
        let has_tls = form.pages.contains(&ConnectionPage::Tls);
        let has_tunnel = form.pages.contains(&ConnectionPage::Tunnel);
        let remote_on = form.remote_enabled();
        let has_remote = form.pages.contains(&ConnectionPage::Remote);
        let workspace_ssh = self
            .form_workspaces()
            .first()
            .map(|workspace| workspace.id.clone());
        let mut row = div().flex().flex_row().items_center().gap_5();
        if has_tls {
            row = row.child(
                div()
                    .id("form-use-tls")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.settings.tls.mode = if tls_on {
                                rustgrid_core::TlsMode::Disabled
                            } else {
                                rustgrid_core::TlsMode::Required
                            };
                            if tls_on && form.page == ConnectionPage::Tls {
                                form.page = ConnectionPage::General;
                            }
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(tls_on, theme))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!("form.use_tls").to_string()),
                    ),
            );
        }
        if has_tunnel {
            row = row.child(
                div()
                    .id("form-use-tunnel")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            if tunnel_on {
                                form.settings.tunnel.clear();
                                if form.page == ConnectionPage::Tunnel {
                                    form.page = ConnectionPage::General;
                                }
                            } else {
                                form.settings.tunnel.push(rustgrid_core::TunnelLayer::new(
                                    rustgrid_core::TunnelKind::Ssh,
                                ));
                            }
                        }
                        // The tunnel page's inputs mirror the chain, so enabling or disabling the
                        // switch has to rebuild them: otherwise the tab opens with no controls
                        // until the relay mode is clicked again.
                        this.form_tunnel_errors.clear();
                        this.form_tunnel_select_open = false;
                        this.rebuild_tunnel_inputs(cx);
                        cx.notify();
                    }))
                    .child(checkbox_box(tunnel_on, theme))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!("form.use_tunnel").to_string()),
                    ),
            );
        }
        if has_remote {
            row = row.child(
                div()
                    .id("form-use-remote")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.settings.remote.enabled = !remote_on;
                            // Nothing of its own yet: start from the workspace's settings.
                            if !remote_on && form.settings.remote.host.is_empty() {
                                form.settings.remote.workspace_id = workspace_ssh.clone();
                            }
                            if remote_on && form.page == ConnectionPage::Remote {
                                form.page = ConnectionPage::General;
                            }
                        }
                        this.form_remote_errors = false;
                        this.rebuild_remote_inputs(cx);
                        cx.notify();
                    }))
                    .child(checkbox_box(remote_on, theme))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!("form.remote.enable").to_string()),
                    ),
            );
        }
        row.into_any_element()
    }

    /// The workspaces whose SSH settings the form offers: those with settings that hold this
    /// connection (the active one first, which a new connection joins), and the one already chosen.
    fn form_workspaces(&self) -> Vec<&rustgrid_config::Workspace> {
        let id = self
            .editing
            .and_then(|index| self.connections.get(index))
            .map(|node| node.profile.id.as_str());
        let chosen = self
            .form
            .as_ref()
            .and_then(|form| form.settings.remote.workspace_id.as_deref());
        let active = self.workspaces.active_workspace_id.as_deref();
        let mut found: Vec<_> = self
            .workspaces
            .workspaces
            .iter()
            .filter(|workspace| {
                let member = match id {
                    Some(id) => workspace.connection_ids.iter().any(|item| item == id),
                    None => active == Some(workspace.id.as_str()),
                };
                workspace.ssh.is_some() && (member || chosen == Some(workspace.id.as_str()))
            })
            .collect();
        found.sort_by_key(|workspace| active != Some(workspace.id.as_str()));
        found
    }

    /// One choice of whose SSH settings the connection uses.
    fn remote_source_row(
        &self,
        workspace_id: Option<String>,
        label: String,
        detail: Option<String>,
        selected: bool,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        div()
            .id(gpui::SharedString::from(format!(
                "form-remote-source-{}",
                workspace_id.as_deref().unwrap_or_default()
            )))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_size(px(12.5))
            .child(ui::radio_box(selected, theme))
            .child(label)
            .children(detail.map(|detail| div().text_color(rgb(theme.text_muted)).child(detail)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(form) = this.form.as_mut() {
                    form.settings.remote.workspace_id = workspace_id.clone();
                }
                this.form_remote_errors = false;
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_remote_page(&self, form: &ConnectionForm, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(inputs) = self.form_remote_inputs.as_ref() else {
            return div().into_any_element();
        };
        let chosen = form.settings.remote.workspace_id.clone();
        let muted = |text: String| {
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .child(text)
        };
        let choices: Vec<_> = self
            .form_workspaces()
            .into_iter()
            .map(|workspace| {
                (
                    workspace.id.clone(),
                    workspace.name.clone(),
                    workspace.ssh.as_ref().map(remote_label),
                )
            })
            .collect();
        let missing = chosen
            .as_ref()
            .is_some_and(|chosen| !choices.iter().any(|(id, ..)| id == chosen));
        let mut page = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(muted(t!("form.remote.hint").to_string()));
        if !choices.is_empty() || missing {
            let mut sources = div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.remote_source_row(
                    None,
                    t!("form.remote.source_own").to_string(),
                    None,
                    chosen.is_none(),
                    cx,
                ));
            for (id, name, detail) in choices {
                let selected = chosen.as_ref() == Some(&id);
                sources = sources.child(self.remote_source_row(
                    Some(id),
                    t!("form.remote.source_workspace", name = name).to_string(),
                    detail,
                    selected,
                    cx,
                ));
            }
            page = page.child(form_field(
                t!("form.remote.source").to_string(),
                false,
                None,
                sources,
                theme,
            ));
        }
        if missing {
            page = page.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(t!("form.remote.workspace_missing").to_string()),
            );
        } else if chosen.is_some() {
            page = page.child(muted(t!("form.remote.workspace_hint").to_string()));
        } else {
            let save = self.save_password_row(form, theme, cx);
            page = page.child(self.remote_fields(
                RemoteOwner::Connection,
                inputs,
                self.form_remote_errors,
                Some(save),
                cx,
            ));
        }
        page.into_any_element()
    }

    /// The SSH fields, in the connection window and in the workspace dialog.
    pub(super) fn remote_fields(
        &self,
        owner: RemoteOwner,
        inputs: &RemoteInputs,
        host_missing: bool,
        below_secret: Option<AnyElement>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let error = host_missing.then(|| {
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.danger))
                .child(t!("form.required").to_string())
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(form_field(
                t!("form.remote.host").to_string(),
                true,
                error,
                inputs.host.clone(),
                theme,
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().w(px(150.0)).child(form_field(
                        t!("form.remote.port").to_string(),
                        false,
                        None,
                        inputs.port.clone(),
                        theme,
                    )))
                    .child(div().flex_1().child(form_field(
                        t!("form.remote.username").to_string(),
                        false,
                        None,
                        inputs.username.clone(),
                        theme,
                    ))),
            )
            .child(form_field(
                t!("form.remote.key_path").to_string(),
                false,
                None,
                self.remote_path_row(owner, inputs.key_path.clone(), theme, cx),
                theme,
            ))
            .child(form_field(
                t!("form.remote.secret").to_string(),
                false,
                None,
                inputs.secret.clone(),
                theme,
            ))
            .children(below_secret)
            .child(form_field(
                t!("form.remote.server_path").to_string(),
                false,
                None,
                inputs.server_path.clone(),
                theme,
            ))
            .into_any_element()
    }

    fn remote_path_row(
        &self,
        owner: RemoteOwner,
        input: Entity<TextInput>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .flex()
            .gap_3()
            .child(div().flex_1().min_w(px(0.0)).child(input))
            .child(
                div()
                    .id("form-remote-key-browse")
                    .flex()
                    .items_center()
                    .h(px(32.0))
                    .px_4()
                    .flex_none()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.dialog_bg))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                    .child(t!("form.browse").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| this.browse_remote_key(owner, cx))),
            )
            .into_any_element()
    }

    /// The 记住密码 / keyring row shared by the network and ODBC 常规 layouts.
    fn save_password_row(
        &self,
        form: &ConnectionForm,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("form-save-password")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.save_password = !form.save_password;
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(form.save_password, theme))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!("form.remember_password").to_string()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(
                        svg()
                            .path("icons/lock.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .text_color(rgb(theme.text_muted)),
                    )
                    .child(t!("form.keyring_hint").to_string()),
            )
            .into_any_element()
    }

    /// The engine option rows shown on `page`, in declaration order, honouring each field's
    /// `visible_when` condition. Empty for a page the engine declares no options on.
    fn page_option_elements(
        &self,
        form: &ConnectionForm,
        page: ConnectionPage,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let theme = self.theme;
        let mut rows = Vec::new();
        for field in form.page_option_fields(page) {
            if !form.option_visible(field) {
                continue;
            }
            let hint = field.hint_key.map(|key| {
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(t!(key).to_string())
                    .into_any_element()
            });
            let control = match &field.kind {
                ConnectionFieldKind::Select(choices) => {
                    self.engine_select_trigger(field.key, choices, form, theme, cx)
                }
                ConnectionFieldKind::Folder => engine_folder_row(
                    field.key,
                    theme,
                    self.engine_input(field.key),
                    !form.remote_enabled(),
                    cx,
                )
                .into_any_element(),
                ConnectionFieldKind::Text | ConnectionFieldKind::Secret => div()
                    .w_full()
                    .child(self.engine_input(field.key))
                    .into_any_element(),
                // Not used by the restored Oracle form; the spec keeps the variants for future
                // engines, but this renderer has no control for them.
                ConnectionFieldKind::Radio(_) | ConnectionFieldKind::Multiline => {
                    div().into_any_element()
                }
            };
            rows.push(
                form_field(t!(field.label_key).to_string(), false, hint, control, theme)
                    .into_any_element(),
            );
        }
        rows
    }

    /// The input element of one engine-specific text/secret/folder field.
    fn engine_input(&self, key: &str) -> AnyElement {
        match self.form_engine_inputs.get(key).cloned() {
            Some(input) => input.into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// The closed trigger of one engine-specific `Select` field.
    fn engine_select_trigger(
        &self,
        key: &'static str,
        choices: &[ConnectionFieldChoice],
        form: &ConnectionForm,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let selected = engine_select_value(form, key, choices);
        let label = choices
            .iter()
            .find(|choice| choice.value == selected)
            .map(|choice| t!(choice.label_key).to_string())
            .unwrap_or_default();
        let anchor = self.form_engine_select_anchor.clone();

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .px_4()
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.input_bg))
            .h(px(32.0))
            .on_children_prepainted(move |bounds, _window, _cx| {
                if let (Some(first), Some(last)) = (bounds.first(), bounds.last()) {
                    *anchor.borrow_mut() = Point::new(first.left(), last.bottom());
                }
            })
            .id(SharedString::from(format!("{key}-select")))
            .cursor_pointer()
            .hover(move |style| style.border_color(rgb(theme.button_default_border)))
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.form_engine_select_open =
                    if this.form_engine_select_open.as_deref() == Some(key) {
                        None
                    } else {
                        Some(key.to_string())
                    };
                cx.notify();
            }))
            .child(div().text_size(px(13.0)).child(label))
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .into_any_element()
    }

    /// The open engine `Select`'s option menu.
    fn render_engine_select_menu(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(key) = self.form_engine_select_open.clone() else {
            return div().into_any_element();
        };
        let Some(form) = self.form.as_ref() else {
            return div().into_any_element();
        };
        let Some(field) = form.option_fields.iter().find(|field| field.key == key) else {
            return div().into_any_element();
        };
        let ConnectionFieldKind::Select(choices) = field.kind.clone() else {
            return div().into_any_element();
        };
        let selected = engine_select_value(form, &key, &choices);
        let anchor = *self.form_engine_select_anchor.borrow();

        let mut items = div().flex().flex_col().w(px(300.0)).p_1();
        for choice in &choices {
            let choice_value = choice.value;
            let is_selected = choice_value == selected;
            let option_key = key.clone();
            items = items.child(
                div()
                    .id(SharedString::from(format!("{key}-option-{choice_value}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(32.0))
                    .px_3()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_engine_option(&option_key, choice_value, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!(choice.label_key).to_string()),
                    )
                    .when(is_selected, |row| {
                        row.child(
                            svg()
                                .path("icons/check.svg")
                                .w(px(14.0))
                                .h(px(14.0))
                                .text_color(rgb(theme.brand)),
                        )
                    }),
            );
        }

        ui::popup_panel(theme)
            .left(anchor.x)
            .top(anchor.y + px(4.0))
            .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
                this.form_engine_select_open = None;
                cx.notify();
            }))
            .child(items)
            .into_any_element()
    }

    /// Apply one engine `Select` choice and close its menu.
    fn set_engine_option(&mut self, key: &str, value: &str, cx: &mut Context<'_, Self>) {
        self.set_form_option(key, value, cx);
        self.form_engine_select_open = None;
        cx.notify();
    }

    // ----- 数据库 ------------------------------------------------------------------------------

    pub(super) fn rebuild_form_db_picker(&mut self, cx: &mut Context<'_, Self>) {
        self.form_db_picker.clear();
        let Some(form) = self.form.as_ref() else {
            return;
        };
        self.form_db_picker.pinned_selected =
            form.settings.visible_databases.iter().cloned().collect();

        if let Some(index) = self.editing
            && let Some(node) = self.connections.get(index)
            && node.profile.settings.visible_databases.is_empty()
            && let Loadable::Loaded(databases) = &node.databases
        {
            self.form_db_picker.server_databases =
                databases.iter().map(|db| db.name.clone()).collect();
            self.form_db_picker.server_loaded = true;
        }

        let theme = self.theme;
        let weak_search = cx.weak_entity();
        self.form_db_picker.search_input = Some(cx.new(|cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    placeholder: t!("form.db.search_placeholder").to_string().into(),
                    icon: Some("icons/search.svg"),
                    clearable: true,
                    size: Some(gpui_kit::component::Size::Small),
                    text_size: Some(12.5),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak_search.update(cx, |app, cx| {
                    app.form_db_picker.search = text.to_string();
                    cx.notify();
                });
            }))
        }));

        let weak_add_change = cx.weak_entity();
        let weak_add_submit = cx.weak_entity();
        self.form_db_picker.add_input = Some(cx.new(|cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    placeholder: t!("form.db.add_placeholder").to_string().into(),
                    size: Some(gpui_kit::component::Size::Small),
                    text_size: Some(12.5),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak_add_change.update(cx, |app, _cx| {
                    app.form_db_picker.add_text = text.to_string();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = weak_add_submit.update(cx, |app, cx| {
                    app.add_manual_form_database(cx);
                });
            }))
        }));
    }

    fn load_form_databases(&mut self, explicit: bool, cx: &mut Context<'_, Self>) {
        if self.form_db_picker.loading {
            return;
        }
        let (incomplete, profile, password) = {
            let Some(form) = self.form.as_ref() else {
                return;
            };
            let incomplete = !form.missing_for_connect().is_empty()
                || !super::form::missing_tunnel_fields(form).is_empty();
            let password = if form.password.is_empty() {
                None
            } else {
                Some(form.password.clone())
            };
            (incomplete, form.to_profile(), password)
        };
        if incomplete {
            if explicit {
                self.form_db_picker.error = Some(t!("form.db.incomplete_connection").to_string());
                cx.notify();
            }
            return;
        }

        let reused = self.editing.and_then(|index| {
            let node = self.connections.get(index)?;
            if !super::form::connection_transport_matches(node, &profile, &password, false) {
                return None;
            }
            match &node.status {
                ConnectionStatus::Connected(connection) => Some(connection.clone()),
                _ => None,
            }
        });

        let profile = match self.resolve_remote(profile) {
            Ok(profile) => profile,
            Err(message) => {
                self.form_db_picker.error = Some(message);
                cx.notify();
                return;
            }
        };

        let driver = if reused.is_none() {
            let Some(driver) = self.registry.get(&profile.driver) else {
                self.form_db_picker.error = Some(t!("error.driver_missing").to_string());
                cx.notify();
                return;
            };
            Some(driver)
        } else {
            None
        };

        self.form_db_picker.generation = self.form_db_picker.generation.wrapping_add(1);
        let generation = self.form_db_picker.generation;
        self.form_db_picker.loading = true;
        self.form_db_picker.error = None;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = if let Some(connection) = reused {
                match runtime
                    .spawn(async move { connection.list_databases().await })
                    .await
                {
                    Ok(inner) => inner,
                    Err(error) => Err(Error::other(error)),
                }
            } else if let Some(driver) = driver {
                let config = ConnectionConfig {
                    driver: profile.driver,
                    host: profile.host,
                    port: profile.port,
                    username: profile.username,
                    password,
                    database: profile.database,
                    options: profile.options,
                    settings: profile.settings,
                };
                match runtime
                    .spawn(async move {
                        let connection = rustgrid_remote::connect(driver.as_ref(), &config).await?;
                        let databases = connection.list_databases().await;
                        let _ = connection.close().await;
                        databases
                    })
                    .await
                {
                    Ok(inner) => inner,
                    Err(error) => Err(Error::other(error)),
                }
            } else {
                Err(Error::Connection(t!("error.driver_missing").to_string()))
            };

            let _ = this.update(cx, |view, cx| {
                if view.form_db_picker.generation != generation || view.form.is_none() {
                    return;
                }
                view.form_db_picker.loading = false;
                match result {
                    Ok(databases) => {
                        let names: Vec<String> = databases.into_iter().map(|db| db.name).collect();
                        view.form_db_picker.server_databases =
                            crate::form::normalize_visible_databases(&names);
                        view.form_db_picker.server_loaded = true;
                        view.form_db_picker.error = None;
                        view.form_db_picker.notice = None;
                        if let Some(form) = view.form.as_ref() {
                            view.form_db_picker.pinned_selected =
                                form.settings.visible_databases.iter().cloned().collect();
                        }
                    }
                    Err(error) => {
                        view.form_db_picker.error = Some(super::widgets::error_text(&error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_manual_form_database(&mut self, cx: &mut Context<'_, Self>) {
        let raw = self.form_db_picker.add_text.clone();
        let added = self
            .form
            .as_mut()
            .and_then(|form| form.add_custom_database(&raw));
        let Some(name) = added else {
            return;
        };
        if self.form_db_picker.server_loaded
            && !self
                .form_db_picker
                .server_databases
                .iter()
                .any(|db| db == &name)
        {
            self.form_db_picker.notice =
                Some(t!("form.db.manual_not_found_hint", name = name.as_str()).to_string());
        } else {
            self.form_db_picker.notice = None;
        }
        self.form_db_picker.pinned_selected.insert(name);
        self.form_db_picker.add_text.clear();
        if let Some(input) = self.form_db_picker.add_input.clone() {
            input.update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        cx.notify();
    }

    fn render_databases_page(
        &self,
        form: &ConnectionForm,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let picker = &self.form_db_picker;
        let custom = form.custom_databases;
        let selected_count = form.settings.visible_databases.len();
        let total_count = picker.server_databases.len();

        let mut header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .id("form-db-use-custom")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        let mut should_load = false;
                        if let Some(form) = this.form.as_mut() {
                            form.custom_databases = !form.custom_databases;
                            should_load = form.custom_databases
                                && !this.form_db_picker.server_loaded
                                && !this.form_db_picker.loading;
                        }
                        if should_load {
                            this.load_form_databases(false, cx);
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(custom, theme))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(t!("form.db.use_custom").to_string()),
                    ),
            );

        if custom {
            let count_text = if picker.server_loaded {
                t!(
                    "form.db.selected_count",
                    selected = selected_count,
                    total = total_count
                )
                .to_string()
            } else {
                t!("form.db.selected_only_count", selected = selected_count).to_string()
            };
            let refresh_label = if picker.loading {
                t!("form.db.loading").to_string()
            } else {
                t!("form.db.refresh").to_string()
            };
            header = header.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text_muted))
                            .child(count_text),
                    )
                    .child(outline_icon_button(
                        "form-db-refresh",
                        "icons/refresh.svg",
                        refresh_label,
                        theme,
                        cx.listener(|this, _event, _window, cx| {
                            this.load_form_databases(true, cx);
                        }),
                    )),
            );
        }

        let mut page = div().flex().flex_col().gap_3().w_full().child(header);

        if !custom {
            return page
                .child(
                    div()
                        .w_full()
                        .px_4()
                        .py_4()
                        .rounded(px(8.0))
                        .border_1()
                        .border_color(rgb(theme.border))
                        .text_size(px(12.5))
                        .text_color(rgb(theme.text_muted))
                        .child(t!("form.db.all_hint").to_string()),
                )
                .into_any_element();
        }

        let rows = crate::form::build_database_picker_rows(
            &picker.server_databases,
            &form.settings.visible_databases,
            &picker.pinned_selected,
            &picker.search,
            picker.only_selected,
            picker.server_loaded,
        );
        // 全选 / 清空 act on every row the filters kept, so a truncated list never silently skips
        // a database; only the rows that are actually built are capped.
        let filtered_names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        let select_all_names = filtered_names.clone();
        let clear_all_names = filtered_names;
        let filtered_total = rows.len();
        let rows: Vec<_> = rows.into_iter().take(FORM_DB_RENDER_LIMIT).collect();
        let rendered_count = rows.len();

        let search_element = picker
            .search_input
            .clone()
            .map(|input| input.into_any_element())
            .unwrap_or_else(|| div().into_any_element());
        let only_selected = picker.only_selected;

        page = page.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w_full()
                .child(div().flex_1().min_w(px(0.0)).child(search_element))
                .child(
                    div()
                        .id("form-db-only-selected")
                        .flex()
                        .items_center()
                        .h(px(24.0))
                        .px_2()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(rgb(if only_selected {
                            theme.primary
                        } else {
                            theme.border
                        }))
                        .bg(rgb(if only_selected {
                            theme.tree_selected_bg
                        } else {
                            theme.dialog_bg
                        }))
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .text_color(rgb(if only_selected {
                            theme.text
                        } else {
                            theme.text_muted
                        }))
                        .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.form_db_picker.only_selected = !this.form_db_picker.only_selected;
                            cx.notify();
                        }))
                        .child(t!("form.db.only_selected").to_string()),
                )
                .child(db_action_button(
                    "form-db-select-all",
                    t!("form.db.select_all").to_string(),
                    theme,
                    cx.listener(move |this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.set_databases_selected(&select_all_names, true);
                        }
                        cx.notify();
                    }),
                ))
                .child(db_action_button(
                    "form-db-clear-all",
                    t!("form.db.clear_all").to_string(),
                    theme,
                    cx.listener(move |this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.set_databases_selected(&clear_all_names, false);
                        }
                        cx.notify();
                    }),
                )),
        );

        if let Some(error) = &picker.error {
            page = page.child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.danger))
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }

        let mut list = div()
            .id("form-db-list")
            .flex()
            .flex_col()
            .w_full()
            .h(px(220.0))
            .overflow_y_scroll()
            // The page body scrolls too, and gpui hands a `ScrollEvent` to every scrollable hitbox
            // under the cursor, so without this the wheel would scroll the list *and* drift the page
            // behind it. `BlockMouse` makes everything behind the list decline the gesture.
            .occlude()
            .p_1()
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.input_bg));

        if rows.is_empty() {
            let empty_label = if picker.loading {
                t!("form.db.loading").to_string()
            } else if !picker.search.trim().is_empty() || picker.only_selected {
                t!("form.db.no_match").to_string()
            } else {
                t!("form.db.not_loaded").to_string()
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px_4()
                    .text_size(px(12.5))
                    .text_color(rgb(theme.text_muted))
                    .child(empty_label),
            );
        } else {
            for (index, row) in rows.into_iter().enumerate() {
                let name = row.name;
                let checked = row.checked;
                let manual_only = row.manual_only;
                let toggle_name = name.clone();
                let remove_name = name.clone();

                let toggle_part = div()
                    .id(SharedString::from(format!("form-db-toggle-{index}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .px_2()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.toggle_database(&toggle_name);
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(checked, theme))
                    .child(
                        svg()
                            .path("icons/database.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .flex_none()
                            .text_color(rgb(if manual_only {
                                theme.warning
                            } else if checked {
                                theme.icon_database_active
                            } else {
                                theme.icon_database
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(rgb(theme.text))
                            .child(name),
                    )
                    .when(manual_only, move |item| {
                        item.child(warning_pill(t!("form.db.not_on_server").to_string(), theme))
                    });

                let mut item_row = div()
                    .id(SharedString::from(format!("form-db-row-{index}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .w_full()
                    .h(px(28.0))
                    .rounded(px(5.0))
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    .child(toggle_part);

                if manual_only {
                    item_row = item_row.child(
                        div()
                            .id(SharedString::from(format!("form-db-remove-{index}")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(22.0))
                            .h(px(22.0))
                            .mr_1()
                            .rounded(px(4.0))
                            .flex_none()
                            .cursor_pointer()
                            .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                if let Some(form) = this.form.as_mut() {
                                    form.remove_database(&remove_name);
                                }
                                this.form_db_picker.notice = None;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/cross.svg")
                                    .w(px(12.0))
                                    .h(px(12.0))
                                    .text_color(rgb(theme.text_muted)),
                            ),
                    );
                }

                list = list.child(item_row);
            }
        }

        page = page.child(list);

        if filtered_total > rendered_count {
            page = page.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(
                        t!(
                            "form.db.truncated",
                            shown = rendered_count,
                            total = filtered_total
                        )
                        .to_string(),
                    ),
            );
        }

        let add_element = picker
            .add_input
            .clone()
            .map(|input| input.into_any_element())
            .unwrap_or_else(|| div().into_any_element());
        page = page.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w_full()
                .child(div().flex_1().min_w(px(0.0)).child(add_element))
                .child(outline_icon_button(
                    "form-db-add",
                    "icons/plus.svg",
                    t!("form.db.add").to_string(),
                    theme,
                    cx.listener(|this, _event, _window, cx| {
                        this.add_manual_form_database(cx);
                    }),
                )),
        );

        if let Some(notice) = &picker.notice {
            page = page.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.warning))
                    .child(
                        svg()
                            .path("icons/warning.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .flex_none()
                            .text_color(rgb(theme.warning)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.0))
                            .text_color(rgb(theme.warning))
                            .child(notice.clone()),
                    ),
            );
        }

        if selected_count == 0 {
            page = page.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("form.db.empty_shows_all").to_string()),
            );
        }

        page.into_any_element()
    }

    // ----- TLS / SSL ---------------------------------------------------------------------------

    fn render_tls_page(
        &self,
        form: &ConnectionForm,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        // The cleartext-password plugin only exists on MySQL/MariaDB; other engines do not
        // offer that option.
        let mysql = matches!(form.driver.as_str(), "mysql" | "mariadb");
        let extra = |field: FormExtra| -> AnyElement {
            match self.form_extra_inputs.get(&field).cloned() {
                Some(input) => div().w_full().child(input).into_any_element(),
                None => div().into_any_element(),
            }
        };

        let mut page = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(form_field(
                t!("form.tls.mode").to_string(),
                false,
                None,
                self.form_select(cx),
                theme,
            ))
            .child(form_field(
                t!("form.tls.ca").to_string(),
                false,
                None,
                file_row(
                    FormExtra::TlsCa,
                    theme,
                    extra(FormExtra::TlsCa),
                    !form.remote_enabled(),
                    cx,
                ),
                theme,
            ))
            .child(form_field(
                t!("form.tls.client_cert").to_string(),
                false,
                None,
                file_row(
                    FormExtra::TlsCert,
                    theme,
                    extra(FormExtra::TlsCert),
                    !form.remote_enabled(),
                    cx,
                ),
                theme,
            ))
            .child(form_field(
                t!("form.tls.client_key").to_string(),
                false,
                None,
                file_row(
                    FormExtra::TlsKey,
                    theme,
                    extra(FormExtra::TlsKey),
                    !form.remote_enabled(),
                    cx,
                ),
                theme,
            ))
            .when(mysql, |page| {
                page.child(
                    div()
                        .id("form-tls-cleartext")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            if let Some(form) = this.form.as_mut() {
                                form.settings.cleartext_password =
                                    !form.settings.cleartext_password;
                            }
                            cx.notify();
                        }))
                        .child(checkbox_box(form.settings.cleartext_password, theme))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(t!("form.tls.cleartext").to_string()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(theme.text_muted))
                                        .child(t!("form.tls.cleartext_sub").to_string()),
                                ),
                        ),
                )
            });
        // The engine's own TLS-page fields (e.g. Oracle's TCPS wallet).
        for option in self.page_option_elements(form, ConnectionPage::Tls, cx) {
            page = page.child(option);
        }

        page
    }

    /// The custom select that shows the TLS mode and opens its option menu.
    fn form_select(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let mode = self
            .form
            .as_ref()
            .map(|form| form.settings.tls.mode)
            .unwrap_or_default();
        let anchor = self.form_select_anchor.clone();

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .px_4()
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.input_bg))
            .h(px(32.0))
            .on_children_prepainted(move |bounds, _window, _cx| {
                if let (Some(first), Some(last)) = (bounds.first(), bounds.last()) {
                    *anchor.borrow_mut() = Point::new(first.left(), last.bottom());
                }
            })
            .id("form-tls-select")
            .cursor_pointer()
            .hover(move |style| style.border_color(rgb(theme.button_default_border)))
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.form_select_open = !this.form_select_open;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(13.0))
                    .child(t!(mode.label_key()).to_string()),
            )
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .into_any_element()
    }

    /// The TLS mode option menu.
    fn render_select_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = *self.form_select_anchor.borrow();
        let current = self
            .form
            .as_ref()
            .map(|form| form.settings.tls.mode)
            .unwrap_or_default();

        let mut items = div().flex().flex_col().w(px(300.0)).p_1();
        for mode in TlsMode::all() {
            let selected = current == mode;
            items = items.child(
                div()
                    .id(SharedString::from(format!("form-tls-{}", mode.label_key())))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(32.0))
                    .px_3()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_tls_mode(mode, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!(mode.label_key()).to_string()),
                    )
                    .when(selected, |row| {
                        row.child(
                            svg()
                                .path("icons/check.svg")
                                .w(px(14.0))
                                .h(px(14.0))
                                .text_color(rgb(theme.brand)),
                        )
                    }),
            );
        }

        ui::popup_panel(theme)
            .left(anchor.x)
            .top(anchor.y + px(4.0))
            .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
                this.form_select_open = false;
                cx.notify();
            }))
            .child(items)
    }

    fn set_tls_mode(&mut self, mode: TlsMode, cx: &mut Context<'_, Self>) {
        if let Some(form) = self.form.as_mut() {
            form.settings.tls.mode = mode;
            // Turning TLS off hides its tab; leave the page on 常规 rather than showing an
            // unlisted page.
            if mode == TlsMode::Disabled && form.page == ConnectionPage::Tls {
                form.page = ConnectionPage::General;
            }
        }
        self.form_select_open = false;
        cx.notify();
    }

    /// Open the native file picker for one of the TLS path fields.
    fn browse_form_file(&mut self, field: FormExtra, cx: &mut Context<'_, Self>) {
        let title = match field {
            FormExtra::TlsCa => t!("form.tls.ca").to_string(),
            FormExtra::TlsCert => t!("form.tls.client_cert").to_string(),
            FormExtra::TlsKey => t!("form.tls.client_key").to_string(),
            _ => return,
        };
        cx.spawn(async move |this, cx| {
            let Some(handle) = AsyncFileDialog::new().set_title(title).pick_file().await else {
                return;
            };
            let path = handle.path().to_string_lossy().into_owned();
            let _ = this.update(cx, move |app, cx| {
                app.set_form_extra(field, &path, cx);
                if let Some(input) = app.form_extra_inputs.get(&field).cloned() {
                    input.update(cx, |input, cx| input.set_text(path.clone(), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the native file picker for a file-based engine's database (the SQLite file).
    fn browse_database_file(&mut self, cx: &mut Context<'_, Self>) {
        let title = t!("form.database_file").to_string();
        cx.spawn(async move |this, cx| {
            let Some(handle) = open_dialog(title, "SQLite", super::file_drop::SQLITE_EXTENSIONS)
                .pick_file()
                .await
            else {
                return;
            };
            let path = handle.path().to_string_lossy().into_owned();
            let _ = this.update(cx, move |app, cx| {
                app.set_form_field(FormField::Database, &path, cx);
                if let Some(input) = app
                    .form_inputs
                    .as_ref()
                    .map(|inputs| inputs.get(FormField::Database).clone())
                {
                    input.update(cx, |input, cx| input.set_text(path.clone(), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the native folder picker for one engine-specific `Folder` field.
    fn browse_engine_folder(&mut self, key: &'static str, cx: &mut Context<'_, Self>) {
        let title = t!("form.browse").to_string();
        cx.spawn(async move |this, cx| {
            let Some(handle) = AsyncFileDialog::new().set_title(title).pick_folder().await else {
                return;
            };
            let path = handle.path().to_string_lossy().into_owned();
            let _ = this.update(cx, move |app, cx| {
                app.set_form_option(key, &path, cx);
                if let Some(input) = app.form_engine_inputs.get(key).cloned() {
                    input.update(cx, |input, cx| input.set_text(path.clone(), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ----- 隧道 / 代理 -------------------------------------------------------------------------

    fn render_tunnel_page(
        &self,
        form: &ConnectionForm,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let kind = form.settings.tunnel.first().map(|layer| layer.kind);

        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(hop_chain(form, self.relay_label(), theme))
            .child(form_field(
                t!("form.tunnel.relay_mode").to_string(),
                false,
                None,
                self.relay_segmented(kind, cx),
                theme,
            ));

        match kind {
            None => {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .w_full()
                        .py_8()
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(rgb(theme.border))
                        .child(
                            svg()
                                .path("icons/zap.svg")
                                .w(px(20.0))
                                .h(px(20.0))
                                .text_color(rgb(theme.icon_connection)),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(t!("form.tunnel.direct_title").to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(theme.text_muted))
                                .child(t!("form.tunnel.direct_hint").to_string()),
                        ),
                );
            }
            Some(_) => {
                body = body.child(self.render_tunnel_layer(0, cx));
            }
        }

        body
    }

    /// The relay-mode segmented control.
    fn relay_segmented(
        &self,
        current: Option<TunnelKind>,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let options: [(Option<TunnelKind>, &'static str); 4] = [
            (None, "form.tunnel.direct"),
            (Some(TunnelKind::Ssh), "form.tunnel.ssh"),
            (Some(TunnelKind::Http), "form.tunnel.http"),
            (Some(TunnelKind::Socks5), "form.tunnel.socks5"),
        ];

        let mut track = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .rounded(px(9.0))
            .bg(rgb(theme.tree_hover_bg))
            .p_1();

        for (kind, key) in options {
            let active = current == kind;
            track = track.child(
                div()
                    .id(SharedString::from(format!("form-relay-{}", key)))
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(px(32.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(rgb(if active { theme.text } else { theme.text_muted }))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(active, move |style| {
                        style
                            .bg(rgb(theme.dialog_bg))
                            .border_1()
                            .border_color(rgb(theme.border))
                    })
                    .when(!active, move |style| {
                        style.hover(move |style| style.text_color(rgb(theme.text)))
                    })
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_relay_kind(kind, cx);
                    }))
                    .child(t!(key).to_string()),
            );
        }

        track
    }

    fn set_relay_kind(&mut self, kind: Option<TunnelKind>, cx: &mut Context<'_, Self>) {
        if let Some(form) = self.form.as_mut() {
            match kind {
                None => {
                    form.settings.tunnel.clear();
                    if form.page == ConnectionPage::Tunnel {
                        form.page = ConnectionPage::General;
                    }
                }
                Some(kind) => {
                    if form.settings.tunnel.first().map(|layer| layer.kind) != Some(kind) {
                        form.settings.tunnel = vec![TunnelLayer::new(kind)];
                    }
                }
            }
        }
        self.rebuild_tunnel_inputs(cx);
        self.rebuild_remote_inputs(cx);
        self.form_tunnel_select_open = false;
        cx.notify();
    }

    fn render_tunnel_layer(&self, index: usize, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let layer = self
            .form
            .as_ref()
            .and_then(|form| form.settings.tunnel.get(index));
        let kind = layer.map(|layer| layer.kind).unwrap_or(TunnelKind::Ssh);
        let auth = layer.map(|layer| layer.auth).unwrap_or_default();
        let remote_enabled = self
            .form
            .as_ref()
            .is_some_and(ConnectionForm::remote_enabled);
        let inputs = self.form_tunnel_inputs.get(index);
        let error_hint = |field: TunnelField| -> Option<AnyElement> {
            self.form_tunnel_errors.contains(&field).then(|| {
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(t!("form.required").to_string())
                    .into_any_element()
            })
        };

        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded(px(10.0))
            .border_1()
            .border_color(rgb(theme.border));

        if let Some(inputs) = inputs {
            let host_label = match kind {
                TunnelKind::Ssh => t!("form.tunnel.bastion_host"),
                TunnelKind::Http => t!("form.tunnel.http_host"),
                TunnelKind::Socks5 => t!("form.tunnel.socks5_host"),
            };
            let user_label = if kind == TunnelKind::Ssh {
                t!("form.tunnel.ssh_user")
            } else {
                t!("form.tunnel.proxy_user")
            };
            let password_label = if kind == TunnelKind::Ssh {
                t!("form.tunnel.auth.password")
            } else {
                t!("form.tunnel.proxy_password")
            };

            // Row 1: host + port, sharing one row for a compact layout.
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(div().flex_1().min_w(px(0.0)).child(form_field(
                        host_label.to_string(),
                        true,
                        error_hint(TunnelField::Host),
                        div().w_full().child(inputs.host.clone()),
                        theme,
                    )))
                    .child(div().w(px(150.0)).flex_none().child(form_field(
                        t!("form.port").to_string(),
                        true,
                        error_hint(TunnelField::Port),
                        div().w_full().child(inputs.port.clone()),
                        theme,
                    ))),
            );

            // Row 2: username + auth method (SSH) or username + password (proxy kinds).
            let username_field = form_field(
                user_label.to_string(),
                false,
                None,
                div().w_full().child(inputs.username.clone()),
                theme,
            );
            let second_control = if kind == TunnelKind::Ssh {
                form_field(
                    t!("form.tunnel.auth_method").to_string(),
                    false,
                    None,
                    self.tunnel_auth_select(cx),
                    theme,
                )
                .into_any_element()
            } else {
                form_field(
                    password_label.to_string(),
                    false,
                    None,
                    div().w_full().child(inputs.password.clone()),
                    theme,
                )
                .into_any_element()
            };
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(username_field)
                            .into_any_element(),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(second_control)),
            );

            // Row 3 (SSH only): password or private key path, depending on the auth method.
            if kind == TunnelKind::Ssh {
                if auth == TunnelAuth::KeyFile {
                    let key_index = index;
                    body = body.child(form_field(
                        t!("form.tunnel.key_path").to_string(),
                        true,
                        error_hint(TunnelField::KeyPath),
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().min_w(px(0.0)).child(inputs.key_path.clone()))
                            .when(!remote_enabled, |row| {
                                row.child(
                                    div()
                                        .id("form-tunnel-key-browse")
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap_2()
                                        .h(px(32.0))
                                        .px_4()
                                        .flex_none()
                                        .rounded(px(8.0))
                                        .border_1()
                                        .border_color(rgb(theme.border))
                                        .bg(rgb(theme.dialog_bg))
                                        .cursor_pointer()
                                        .text_size(px(12.5))
                                        .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                                        .on_click(cx.listener(move |this, _event, _window, cx| {
                                            this.browse_tunnel_file(key_index, cx);
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/folder.svg")
                                                .w(px(14.0))
                                                .h(px(14.0))
                                                .text_color(rgb(theme.text_muted)),
                                        )
                                        .child(t!("form.browse").to_string()),
                                )
                            }),
                        theme,
                    ));
                } else {
                    body = body.child(form_field(
                        password_label.to_string(),
                        false,
                        None,
                        div().w_full().child(inputs.password.clone()),
                        theme,
                    ));
                }
            }
        }

        body
    }

    /// The tunnel page's SSH auth-method select (the trigger; the menu is drawn separately).
    fn tunnel_auth_select(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let auth = self
            .form
            .as_ref()
            .and_then(|form| form.settings.tunnel.first())
            .map(|layer| layer.auth)
            .unwrap_or_default();
        let anchor = self.form_tunnel_select_anchor.clone();

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .px_4()
            .rounded(px(8.0))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.input_bg))
            .h(px(32.0))
            .on_children_prepainted(move |bounds, _window, _cx| {
                if let (Some(first), Some(last)) = (bounds.first(), bounds.last()) {
                    *anchor.borrow_mut() = Point::new(first.left(), last.bottom());
                }
            })
            .id("form-tunnel-auth-select")
            .cursor_pointer()
            .hover(move |style| style.border_color(rgb(theme.button_default_border)))
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.form_tunnel_select_open = !this.form_tunnel_select_open;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(13.0))
                    .child(t!(auth.label_key()).to_string()),
            )
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .into_any_element()
    }

    /// The SSH auth-method option menu.
    fn render_tunnel_auth_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = *self.form_tunnel_select_anchor.borrow();
        let current = self
            .form
            .as_ref()
            .and_then(|form| form.settings.tunnel.first())
            .map(|layer| layer.auth)
            .unwrap_or_default();

        let mut items = div().flex().flex_col().w(px(260.0)).p_1();
        for auth in TunnelAuth::all() {
            let selected = current == auth;
            items = items.child(
                div()
                    .id(SharedString::from(format!(
                        "form-tunnel-auth-{}",
                        auth.label_key()
                    )))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(32.0))
                    .px_3()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.set_tunnel_auth(auth, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .child(t!(auth.label_key()).to_string()),
                    )
                    .when(selected, |row| {
                        row.child(
                            svg()
                                .path("icons/check.svg")
                                .w(px(14.0))
                                .h(px(14.0))
                                .text_color(rgb(theme.brand)),
                        )
                    }),
            );
        }

        ui::popup_panel(theme)
            .left(anchor.x)
            .top(anchor.y + px(4.0))
            .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
                this.form_tunnel_select_open = false;
                cx.notify();
            }))
            .child(items)
    }

    fn set_tunnel_auth(&mut self, auth: TunnelAuth, cx: &mut Context<'_, Self>) {
        if let Some(form) = self.form.as_mut()
            && let Some(layer) = form.settings.tunnel.first_mut()
        {
            layer.auth = auth;
        }
        self.form_tunnel_select_open = false;
        cx.notify();
    }

    /// Open the native file picker for a tunnel layer's SSH private key.
    fn browse_tunnel_file(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let title = t!("form.tunnel.key_path").to_string();
        cx.spawn(async move |this, cx| {
            let Some(handle) = AsyncFileDialog::new().set_title(title).pick_file().await else {
                return;
            };
            let path = handle.path().to_string_lossy().into_owned();
            let _ = this.update(cx, move |app, cx| {
                app.set_tunnel_field(index, TunnelField::KeyPath, &path, cx);
                if let Some(input) = app
                    .form_tunnel_inputs
                    .get(index)
                    .map(|inputs| inputs.key_path.clone())
                {
                    input.update(cx, |input, cx| input.set_text(path.clone(), cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ----- 高级 --------------------------------------------------------------------------------

    fn render_advanced_page(
        &self,
        form: &ConnectionForm,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let settings = &form.settings;
        let extra = |field: FormExtra| -> AnyElement {
            match self.form_extra_inputs.get(&field).cloned() {
                Some(input) => div()
                    .w(px(90.0))
                    .h(px(32.0))
                    .child(input)
                    .into_any_element(),
                None => div().into_any_element(),
            }
        };

        let advanced = form.advanced;
        // Per-engine renames of the standard 高级 fields (SQLite's connect timeout is really its
        // lock / busy timeout, not a TCP handshake).
        let adv_label = |field: ConnectionStandardField, default_key: &str| -> String {
            form.label_override(field)
                .map(|label| t!(label.label_key).to_string())
                .unwrap_or_else(|| t!(default_key).to_string())
        };
        let adv_hint = |field: ConnectionStandardField, default_key: &str| -> String {
            form.label_override(field)
                .and_then(|label| label.hint_key)
                .map(|key| t!(key).to_string())
                .unwrap_or_else(|| t!(default_key).to_string())
        };
        let mut page = div().flex().flex_col().gap_3();

        // 超时与重试: only the timeout / keep-alive controls this engine actually honors.
        if advanced.connect_timeout || advanced.query_timeout || advanced.keepalive {
            page = page.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("form.advanced.section_timeout").to_string()),
            );
        }
        if advanced.connect_timeout || advanced.query_timeout {
            page = page.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .when(advanced.connect_timeout, |row| {
                        row.child(advanced_card(
                            adv_label(
                                ConnectionStandardField::ConnectTimeout,
                                "form.advanced.connect_timeout",
                            ),
                            adv_hint(
                                ConnectionStandardField::ConnectTimeout,
                                "form.advanced.connect_hint",
                            ),
                            seconds_input(extra(FormExtra::ConnectTimeout), theme),
                            theme,
                        ))
                    })
                    .when(advanced.query_timeout, |row| {
                        row.child(advanced_card(
                            adv_label(
                                ConnectionStandardField::QueryTimeout,
                                "form.advanced.query_timeout",
                            ),
                            adv_hint(
                                ConnectionStandardField::QueryTimeout,
                                "form.advanced.query_hint",
                            ),
                            seconds_input(extra(FormExtra::QueryTimeout), theme),
                            theme,
                        ))
                    }),
            );
        }
        if advanced.keepalive {
            page = page.child(advanced_card(
                adv_label(
                    ConnectionStandardField::Keepalive,
                    "form.advanced.keepalive",
                ),
                adv_hint(
                    ConnectionStandardField::Keepalive,
                    "form.advanced.keepalive_hint",
                ),
                seconds_input(extra(FormExtra::KeepaliveInterval), theme),
                theme,
            ));
        }
        // 只读安全模式 — engines that map it onto a read-only session.
        if advanced.read_only {
            page = page.child(
                div()
                    .id("form-read-only")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        if let Some(form) = this.form.as_mut() {
                            form.settings.read_only = !form.settings.read_only;
                        }
                        cx.notify();
                    }))
                    .child(checkbox_box(settings.read_only, theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(adv_label(
                                                ConnectionStandardField::ReadOnly,
                                                "form.advanced.read_only",
                                            )),
                                    )
                                    .child(small_pill(
                                        t!("form.advanced.guard").to_string(),
                                        theme,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(theme.text_muted))
                                    .child(adv_hint(
                                        ConnectionStandardField::ReadOnly,
                                        "form.advanced.read_only_hint",
                                    )),
                            ),
                    ),
            );
        }
        page = page.child(
            div()
                .id("form-allow-ai-agents")
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .w_full()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .border_1()
                .border_color(rgb(theme.border))
                .cursor_pointer()
                .on_click(cx.listener(|this, _event, _window, cx| {
                    if let Some(form) = this.form.as_mut() {
                        form.settings.allow_ai_agents = !form.settings.allow_ai_agents;
                    }
                    cx.notify();
                }))
                .child(checkbox_box(settings.allow_ai_agents, theme))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(t!("form.advanced.allow_ai_agents").to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(theme.text_muted))
                                .child(t!("form.advanced.allow_ai_agents_hint").to_string()),
                        ),
                ),
        );

        // 连接初始化 SQL — engines that run a session-init script on connect.
        if advanced.init_sql {
            page = page.child(form_field(
                adv_label(ConnectionStandardField::InitSql, "form.advanced.init_sql"),
                false,
                Some(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(theme.text_muted))
                        .child(adv_hint(
                            ConnectionStandardField::InitSql,
                            "form.advanced.init_sql_hint",
                        ))
                        .into_any_element(),
                ),
                div()
                    .w_full()
                    .h(px(32.0))
                    .font_family("Consolas")
                    .child(self.extra_input(FormExtra::InitSql)),
                theme,
            ));
        }
        // The engine's own 高级 fields (e.g. SQL Server's named instance / application name, Oracle's
        // TCPS wallet and tnsnames.ora directory).
        for option in self.page_option_elements(form, ConnectionPage::Advanced, cx) {
            page = page.child(option);
        }

        page
    }

    fn extra_input(&self, field: FormExtra) -> AnyElement {
        match self.form_extra_inputs.get(&field).cloned() {
            Some(input) => input.into_any_element(),
            None => div().into_any_element(),
        }
    }

    // ----- Footer ------------------------------------------------------------------------------

    fn form_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let editing = self.editing.is_some();
        let busy = matches!(self.test_status, TestStatus::Testing);

        let mut status = div().flex().flex_row().items_center().gap_2().flex_none();
        match &self.test_status {
            TestStatus::Idle => {}
            TestStatus::Testing => {
                status = status.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.text_muted))
                        .child(t!("form.testing").to_string()),
                );
            }
            TestStatus::Success => {
                status = status.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.icon_connection))
                        .child(t!("form.test_success").to_string()),
                );
            }
            TestStatus::Failed(_) => {
                status = status.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.danger))
                        .child(t!("form.test_failed").to_string()),
                );
            }
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(48.0))
            .px_6()
            .child(ghost_button(
                "form-reset",
                t!("form.reset").to_string(),
                theme,
                cx.listener(|this, _event, _window, cx| this.reset_form(cx)),
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(status)
                    .when(busy, |row| {
                        row.child(outline_icon_button(
                            "form-test-stop",
                            "icons/stop.svg",
                            t!("form.stop_test").to_string(),
                            theme,
                            cx.listener(|this, _event, _window, cx| this.stop_test(cx)),
                        ))
                    })
                    .when(!busy, |row| {
                        row.child(outline_icon_button(
                            "form-test",
                            "icons/activity.svg",
                            t!("form.test_connection").to_string(),
                            theme,
                            cx.listener(|this, _event, _window, cx| this.test_form(cx)),
                        ))
                    })
                    .child(primary_icon_button(
                        "form-save",
                        "icons/play.svg",
                        if editing {
                            t!("form.save").to_string()
                        } else {
                            t!("form.save_connect").to_string()
                        },
                        theme,
                        cx.listener(move |this, _event, _window, cx| {
                            if !busy {
                                this.save_form(cx);
                            }
                        }),
                    )),
            )
    }

    /// Restore the form to the values it had when the window opened.
    fn reset_form(&mut self, cx: &mut Context<'_, Self>) {
        let Some(initial) = self.form_initial.clone() else {
            return;
        };
        self.form = Some(initial);
        self.form_notice = None;
        self.cancel_test_attempt();
        self.form_errors.clear();
        self.form_tunnel_errors.clear();
        self.form_remote_errors = false;
        self.form_select_open = false;
        self.form_tunnel_select_open = false;
        self.form_engine_select_open = None;
        self.rebuild_form_extra_inputs(cx);
        self.rebuild_form_engine_inputs(cx);
        self.rebuild_tunnel_inputs(cx);
        self.rebuild_remote_inputs(cx);
        self.rebuild_form_db_picker(cx);

        let values: Vec<(FormField, String)> = self
            .form
            .as_ref()
            .map(|form| {
                FORM_FIELDS
                    .iter()
                    .map(|field| (*field, form.field_value(*field).to_string()))
                    .collect()
            })
            .unwrap_or_default();
        for (field, value) in values {
            if let Some(input) = self
                .form_inputs
                .as_ref()
                .map(|inputs| inputs.get(field).clone())
            {
                input.update(cx, |input, cx| input.set_text(value, cx));
            }
        }
        if let Some(combo) = self.form_odbc_driver.clone() {
            let selected = self
                .form
                .as_ref()
                .map(|form| form.odbc_driver.clone())
                .unwrap_or_default();
            combo.update(cx, |combo, cx| combo.set_selected(selected, cx));
        }
        cx.notify();
    }

    // ----- Inputs ------------------------------------------------------------------------------

    /// Build the TLS / advanced text inputs (once per form open).
    pub(super) fn rebuild_form_extra_inputs(&mut self, cx: &mut Context<'_, Self>) {
        self.form_extra_inputs.clear();
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let theme = self.theme;
        let weak = cx.weak_entity();

        let tls = form.settings.tls.clone();
        let connect_timeout = form
            .settings
            .connect_timeout
            .map(|value| value.to_string())
            .unwrap_or_default();
        let query_timeout = form
            .settings
            .query_timeout
            .map(|value| value.to_string())
            .unwrap_or_default();
        let keepalive = form
            .settings
            .keepalive
            .map(|value| value.to_string())
            .unwrap_or_default();
        let init_sql = form.settings.init_sql.clone();

        let entries = [
            (FormExtra::TlsCa, tls.ca, "", "form.tls.ca_placeholder"),
            (
                FormExtra::TlsCert,
                tls.cert,
                "",
                "form.tls.cert_placeholder",
            ),
            (FormExtra::TlsKey, tls.key, "", "form.tls.key_placeholder"),
            (FormExtra::ConnectTimeout, connect_timeout, "", ""),
            (FormExtra::QueryTimeout, query_timeout, "", ""),
            (FormExtra::KeepaliveInterval, keepalive, "", ""),
            (FormExtra::InitSql, init_sql, "", ""),
        ];

        for (field, value, _icon, placeholder_key) in entries {
            let placeholder = if placeholder_key.is_empty() {
                String::new()
            } else {
                t!(placeholder_key).to_string()
            };
            let input = make_extra_input(theme, value, placeholder, field, &weak, cx);
            self.form_extra_inputs.insert(field, input);
        }
    }

    /// Build the engine option inputs declared by the current driver. The driver is fixed for a
    /// form session, so this runs when the form opens or resets.
    pub(super) fn rebuild_form_engine_inputs(&mut self, cx: &mut Context<'_, Self>) {
        self.form_engine_inputs.clear();
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let theme = self.theme;
        let weak = cx.weak_entity();
        // Snapshot the fields first: `form` borrows `self` immutably, and the loop below inserts
        // into `self.form_engine_inputs`.
        let entries: Vec<(ConnectionFieldSpec, String)> = form
            .option_fields
            .iter()
            .map(|field| {
                let value = form.option_value(field.key).to_string();
                (field.clone(), value)
            })
            .collect();
        for (field, value) in entries {
            // A `Select` is drawn from its choices, not a text input.
            if matches!(&field.kind, ConnectionFieldKind::Select(_)) {
                continue;
            }
            let masked = field.kind == ConnectionFieldKind::Secret;
            let input = make_option_input(theme, value, masked, field.key, &weak, cx);
            self.form_engine_inputs.insert(field.key.to_string(), input);
        }
    }

    /// Build the tunnel layer inputs to match the current chain.
    pub(super) fn rebuild_tunnel_inputs(&mut self, cx: &mut Context<'_, Self>) {
        self.form_tunnel_inputs.clear();
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let theme = self.theme;
        let weak = cx.weak_entity();
        let layers: Vec<_> = form.settings.tunnel.clone();
        for (index, layer) in layers.into_iter().enumerate() {
            let (host_placeholder, user_placeholder, password_placeholder) =
                if layer.kind == TunnelKind::Ssh {
                    (
                        String::new(),
                        String::new(),
                        t!("form.tunnel.password_placeholder").to_string(),
                    )
                } else {
                    (
                        t!("form.tunnel.proxy_host_placeholder").to_string(),
                        t!("form.tunnel.anonymous_hint").to_string(),
                        t!("form.tunnel.anonymous_hint").to_string(),
                    )
                };
            let host = make_tunnel_input(
                theme,
                layer.host,
                host_placeholder,
                index,
                TunnelField::Host,
                &weak,
                cx,
            );
            let port = make_tunnel_input(
                theme,
                layer.port.to_string(),
                String::new(),
                index,
                TunnelField::Port,
                &weak,
                cx,
            );
            let username = make_tunnel_input(
                theme,
                layer.username,
                user_placeholder,
                index,
                TunnelField::Username,
                &weak,
                cx,
            );
            let password = make_tunnel_input(
                theme,
                layer.password,
                password_placeholder,
                index,
                TunnelField::Password,
                &weak,
                cx,
            );
            let key_path = make_tunnel_input(
                theme,
                layer.key_path,
                String::new(),
                index,
                TunnelField::KeyPath,
                &weak,
                cx,
            );
            self.form_tunnel_inputs.push(TunnelInputs {
                host,
                port,
                username,
                password,
                key_path,
            });
        }
    }

    pub(super) fn rebuild_remote_inputs(&mut self, cx: &mut Context<'_, Self>) {
        let remote = self.form.as_ref().map(|form| form.settings.remote.clone());
        self.form_remote_inputs =
            remote.map(|remote| self.remote_inputs(RemoteOwner::Connection, remote, cx));
    }

    pub(super) fn remote_inputs(
        &self,
        owner: RemoteOwner,
        remote: rustgrid_core::RemoteOptions,
        cx: &mut Context<'_, Self>,
    ) -> RemoteInputs {
        let weak = cx.weak_entity();
        let theme = self.theme;
        let make = |value: String,
                    placeholder: String,
                    masked: bool,
                    field: RemoteField,
                    cx: &mut Context<'_, AppView>| {
            let weak = weak.clone();
            cx.new(move |cx| {
                TextInput::new(
                    theme,
                    value,
                    TextInputOptions {
                        masked,
                        placeholder: placeholder.into(),
                        size: Some(gpui_kit::component::Size::Medium),
                        text_size: Some(13.0),
                        ..Default::default()
                    },
                    cx,
                )
                .on_change(Rc::new(move |text, _, cx| {
                    let _ = weak.update(cx, |app, cx| app.set_remote_field(owner, field, text, cx));
                }))
            })
        };
        RemoteInputs {
            host: make(
                remote.host,
                t!("form.remote.host_placeholder").to_string(),
                false,
                RemoteField::Host,
                cx,
            ),
            port: make(
                remote.port.map(|p| p.to_string()).unwrap_or_default(),
                "22".into(),
                false,
                RemoteField::Port,
                cx,
            ),
            username: make(
                remote.username,
                t!("form.remote.username_placeholder").to_string(),
                false,
                RemoteField::Username,
                cx,
            ),
            key_path: make(
                remote.key_path,
                t!("form.remote.key_placeholder").to_string(),
                false,
                RemoteField::KeyPath,
                cx,
            ),
            secret: make(
                remote.secret,
                t!("form.remote.secret_placeholder").to_string(),
                true,
                RemoteField::Secret,
                cx,
            ),
            server_path: make(
                remote.server_path,
                t!("form.remote.server_path_placeholder").to_string(),
                false,
                RemoteField::ServerPath,
                cx,
            ),
        }
    }

    pub(super) fn set_remote_field(
        &mut self,
        owner: RemoteOwner,
        field: RemoteField,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(remote) = self.remote_options_mut(owner) else {
            return;
        };
        match field {
            RemoteField::Host => remote.host = text.trim().to_string(),
            // Out-of-range numbers become 0, which `ssh` refuses, instead of silently using 22.
            RemoteField::Port => {
                remote.port = (!text.trim().is_empty()).then(|| text.trim().parse().unwrap_or(0));
            }
            RemoteField::Username => remote.username = text.trim().to_string(),
            RemoteField::KeyPath => remote.key_path = text.trim().to_string(),
            RemoteField::Secret => remote.secret = text.to_string(),
            RemoteField::ServerPath => remote.server_path = text.trim().to_string(),
        }
        if field == RemoteField::Host && !remote.host.is_empty() {
            match owner {
                RemoteOwner::Connection => self.form_remote_errors = false,
                RemoteOwner::Workspace => {
                    if let Some(dialog) = self.workspace_dialog.as_mut() {
                        dialog.ssh_host_missing = false;
                    }
                }
            }
        }
        cx.notify();
    }

    fn remote_options_mut(
        &mut self,
        owner: RemoteOwner,
    ) -> Option<&mut rustgrid_core::RemoteOptions> {
        match owner {
            RemoteOwner::Connection => self.form.as_mut().map(|form| &mut form.settings.remote),
            RemoteOwner::Workspace => self.workspace_dialog.as_mut().map(|dialog| &mut dialog.ssh),
        }
    }

    fn browse_remote_key(&mut self, owner: RemoteOwner, cx: &mut Context<'_, Self>) {
        let weak = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let Some(handle) = AsyncFileDialog::new()
                .set_title(t!("form.remote.key_path").to_string())
                .pick_file()
                .await
            else {
                return;
            };
            let path = handle.path().display().to_string();
            let _ = weak.update(cx, |app, cx| {
                if let Some(remote) = app.remote_options_mut(owner) {
                    remote.key_path = path.clone();
                }
                let inputs = match owner {
                    RemoteOwner::Connection => app.form_remote_inputs.as_ref(),
                    RemoteOwner::Workspace => app.workspace_ssh_inputs.as_ref(),
                };
                if let Some(input) = inputs.map(|inputs| inputs.key_path.clone()) {
                    input.update(cx, |input, cx| input.set_text(path, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_form_extra(
        &mut self,
        field: FormExtra,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let value = text.trim().to_string();
        match field {
            FormExtra::TlsCa => form.settings.tls.ca = value,
            FormExtra::TlsCert => form.settings.tls.cert = value,
            FormExtra::TlsKey => form.settings.tls.key = value,
            FormExtra::ConnectTimeout => {
                form.settings.connect_timeout = value.parse().ok().filter(|v| *v > 0)
            }
            FormExtra::QueryTimeout => {
                form.settings.query_timeout = value.parse().ok().filter(|v| *v > 0)
            }
            FormExtra::KeepaliveInterval => {
                form.settings.keepalive = value.parse().ok().filter(|v| *v > 0)
            }
            FormExtra::InitSql => form.settings.init_sql = text.to_string(),
        }
        cx.notify();
    }

    pub(super) fn set_tunnel_field(
        &mut self,
        index: usize,
        field: TunnelField,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let Some(layer) = form.settings.tunnel.get_mut(index) else {
            return;
        };
        match field {
            TunnelField::Host => layer.host = text.to_string(),
            TunnelField::Port => {
                // An empty or unparseable field clears the port (0), so validation can flag it
                // instead of silently keeping the previous value.
                layer.port = text.trim().parse().unwrap_or(0);
            }
            TunnelField::Username => layer.username = text.to_string(),
            TunnelField::Password => layer.password = text.to_string(),
            TunnelField::KeyPath => layer.key_path = text.to_string(),
        }
        // Editing a flagged tunnel field clears its "required" marker.
        self.form_tunnel_errors.remove(&field);
        cx.notify();
    }
}

// ----- Shared chrome ---------------------------------------------------------------------------

/// A labelled field: label (with an optional `*` and trailing hint) above the control.
fn form_field(
    label: String,
    required: bool,
    hint: Option<AnyElement>,
    control: impl IntoElement,
    theme: Theme,
) -> impl IntoElement {
    let mut label_row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .when(required, move |row| {
                    row.child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(theme.danger))
                            .child("*"),
                    )
                }),
        );
    if let Some(hint) = hint {
        // The hint takes the label's remaining width; a long localized note (MySQL's
        // compatibility hint, SQL Server's encryption hint) wraps inside that column instead of
        // running past the window edge. Short hints stay right-aligned.
        label_row = label_row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .text_align(gpui::TextAlign::Right)
                .child(hint),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .child(label_row)
        .child(control)
}

/// A large text input with a trailing 浏览 button.
fn file_row(
    field: FormExtra,
    theme: Theme,
    input: AnyElement,
    show_browse: bool,
    cx: &mut Context<'_, AppView>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w(px(0.0)).child(input))
        .when(show_browse, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!("{}-browse", field.key())))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .h(px(32.0))
                    .px_4()
                    .flex_none()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.dialog_bg))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.browse_form_file(field, cx);
                    }))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .text_color(rgb(theme.text_muted)),
                    )
                    .child(t!("form.browse").to_string()),
            )
        })
}

/// A text input with a trailing 浏览 button for one engine-specific `Folder` field.
fn engine_folder_row(
    key: &'static str,
    theme: Theme,
    input: AnyElement,
    show_browse: bool,
    cx: &mut Context<'_, AppView>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w(px(0.0)).child(input))
        .when(show_browse, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!("{key}-browse")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .h(px(32.0))
                    .px_4()
                    .flex_none()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.dialog_bg))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.browse_engine_folder(key, cx);
                    }))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .text_color(rgb(theme.text_muted)),
                    )
                    .child(t!("form.browse").to_string()),
            )
        })
}

/// A text input with a trailing 浏览 button for a file-based engine's database file.
fn database_file_row(
    theme: Theme,
    input: AnyElement,
    show_browse: bool,
    cx: &mut Context<'_, AppView>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w(px(0.0)).child(input))
        .when(show_browse, |row| {
            row.child(
                div()
                    .id("form-database-browse")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .h(px(32.0))
                    .px_4()
                    .flex_none()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.dialog_bg))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.browse_database_file(cx);
                    }))
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .w(px(14.0))
                            .h(px(14.0))
                            .text_color(rgb(theme.text_muted)),
                    )
                    .child(t!("form.browse").to_string()),
            )
        })
}

/// The hop-chain visual on the tunnel page.
fn hop_chain(form: &ConnectionForm, relay: String, theme: Theme) -> impl IntoElement {
    let target = format!("{}:{}", form.host.trim(), form.port.trim());
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .w_full()
        .px_3()
        .py_2()
        .rounded(px(10.0))
        .border_1()
        .border_color(rgb(theme.border))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .child(
                    svg()
                        .path("icons/monitor.svg")
                        .w(px(14.0))
                        .h(px(14.0))
                        .text_color(rgb(theme.text_muted)),
                )
                .child(t!("form.tunnel.client").to_string()),
        )
        .child(chain_arrow(theme))
        .child(small_pill(relay, theme))
        .child(chain_arrow(theme))
        .child(
            div()
                .flex()
                .items_center()
                .h(px(24.0))
                .px_3()
                .rounded(px(6.0))
                .bg(rgb(theme.primary))
                .text_size(px(11.5))
                .text_color(rgb(theme.dialog_bg))
                .child(target),
        )
}

fn chain_arrow(theme: Theme) -> impl IntoElement {
    div().flex().items_center().child(
        svg()
            .path("icons/arrow-right.svg")
            .w(px(14.0))
            .h(px(14.0))
            .text_color(rgb(theme.text_muted)),
    )
}

/// A small muted pill (tab badge, relay label).
fn small_pill(text: String, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .h(px(20.0))
        .px_2()
        .rounded(px(5.0))
        .bg(rgb(theme.tree_hover_bg))
        .text_size(px(11.0))
        .text_color(rgb(theme.text_muted))
        .child(text)
}

/// A warning-tinted pill for manually added databases not returned by the server.
fn warning_pill(text: String, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .h(px(20.0))
        .px_2()
        .rounded(px(5.0))
        .border_1()
        .border_color(rgb(theme.warning))
        .text_size(px(11.0))
        .text_color(rgb(theme.warning))
        .child(
            svg()
                .path("icons/warning.svg")
                .w(px(11.0))
                .h(px(11.0))
                .flex_none()
                .text_color(rgb(theme.warning)),
        )
        .child(text)
}

/// An advanced-settings card: a title, a hint and a trailing control.
fn advanced_card(
    title: String,
    hint: String,
    control: impl IntoElement,
    theme: Theme,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .flex_1()
        .px_3()
        .py_2()
        .rounded(px(10.0))
        .border_1()
        .border_color(rgb(theme.border))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(theme.text_muted))
                        .child(hint),
                ),
        )
        .child(control)
}

/// A number input followed by a `s` unit.
fn seconds_input(input: AnyElement, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_none()
        .child(input)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(theme.text_muted))
                .child(t!("form.advanced.seconds").to_string()),
        )
}

/// A plain text footer button (重置).
fn ghost_button(
    id: &'static str,
    label: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.0))
        .px_3()
        .rounded(px(6.0))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(rgb(theme.text_muted))
        .hover(move |style| {
            style
                .bg(rgb(theme.tree_hover_bg))
                .text_color(rgb(theme.text))
        })
        .on_click(on_click)
        .child(label)
}

/// A compact toolbar-style action button inside the 数据库 picker (全选 / 清空).
fn db_action_button(
    id: &'static str,
    label: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(24.0))
        .px_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.dialog_bg))
        .cursor_pointer()
        .text_size(px(12.0))
        .text_color(rgb(theme.text))
        .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
        .on_click(on_click)
        .child(label)
}

/// An outline footer button with a leading icon (测试连接).
fn outline_icon_button(
    id: &'static str,
    icon_path: &'static str,
    label: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(28.0))
        .px_3()
        .rounded(px(6.0))
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.dialog_bg))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(rgb(theme.text))
        .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
        .on_click(on_click)
        .child(
            svg()
                .path(icon_path)
                .w(px(14.0))
                .h(px(14.0))
                .text_color(rgb(theme.text)),
        )
        .child(label)
}

/// The dark primary footer button (保存并连接).
fn primary_icon_button(
    id: &'static str,
    icon_path: &'static str,
    label: String,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(28.0))
        .px_3()
        .rounded(px(6.0))
        .bg(rgb(theme.primary))
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(rgb(theme.dialog_bg))
        .hover(move |style| style.opacity(0.9))
        .on_click(on_click)
        .child(
            svg()
                .path(icon_path)
                .w(px(14.0))
                .h(px(14.0))
                .text_color(rgb(theme.dialog_bg)),
        )
        .child(label)
}

fn make_extra_input(
    theme: Theme,
    value: String,
    placeholder: String,
    field: FormExtra,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    cx.new(move |cx| {
        TextInput::new(
            theme,
            value,
            TextInputOptions {
                placeholder: placeholder.into(),
                size: Some(gpui_kit::component::Size::Medium),
                text_size: Some(13.0),
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change.update(cx, |app, cx| app.set_form_extra(field, text, cx));
        }))
    })
}

/// The value an engine `Select` currently resolves to: the stored option, or the first choice
/// (the field's implicit default) when the option is unset.
fn engine_select_value(
    form: &ConnectionForm,
    key: &str,
    choices: &[ConnectionFieldChoice],
) -> String {
    let value = form.option_value(key);
    if !value.is_empty() {
        return value.to_string();
    }
    choices
        .first()
        .map(|choice| choice.value.to_string())
        .unwrap_or_default()
}

/// Build one engine-specific connection input, keyed by its `profile.options` key.
fn make_option_input(
    theme: Theme,
    value: String,
    masked: bool,
    key: &'static str,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    cx.new(move |cx| {
        TextInput::new(
            theme,
            value,
            TextInputOptions {
                masked,
                size: Some(gpui_kit::component::Size::Medium),
                text_size: Some(13.0),
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change.update(cx, |app, cx| app.set_form_option(key, text, cx));
        }))
    })
}

fn make_tunnel_input(
    theme: Theme,
    value: String,
    placeholder: String,
    index: usize,
    field: TunnelField,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    cx.new(move |cx| {
        TextInput::new(
            theme,
            value,
            TextInputOptions {
                masked: field == TunnelField::Password,
                placeholder: placeholder.into(),
                size: Some(gpui_kit::component::Size::Medium),
                text_size: Some(13.0),
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change.update(cx, |app, cx| app.set_tunnel_field(index, field, text, cx));
        }))
    })
}
