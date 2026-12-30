use super::*;

/// Width of one titlebar icon button (theme / GitHub / settings).
const TITLEBAR_ICON_BUTTON: f32 = 34.0;
/// Width of the theme dropdown panel, used to right-align it under its button.
const THEME_MENU_WIDTH: f32 = 168.0;
/// The project's public repository, opened by the 关于 page's GitHub link.
pub(super) const GITHUB_URL: &str = "https://github.com/CamiloGato/rustgrid";
/// Engines shown greyed out in the New Connection menu: listed in Navicat's order, but not yet
/// implemented. Registered drivers are added from the registry and ordered by their descriptor's
/// `order`; these placeholders occupy their slots until an engine ships.
const PLANNED_ENGINES: [(&str, &str, u16); 1] = [("mongodb", "MongoDB", 70)];

/// The visual state of one main-toolbar button: `active` fills it with the brand tint, `enabled`
/// greys it out, and `caret` appends the dropdown chevron.
#[derive(Clone, Copy)]
pub(super) struct MainButtonState {
    pub(super) active: bool,
    pub(super) enabled: bool,
    pub(super) caret: bool,
}

impl AppView {
    /// The window titlebar: the draggable app identity on the left and, on the right, the theme
    /// picker, the update button and the settings button, followed by the min/max/close controls.
    ///
    /// The old File/View/Tools/Help menu bar used to sit below this; it was removed and its only
    /// working item (Tools → Options) now lives on the settings button.
    pub(super) fn render_titlebar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = self.theme_menu_anchor.clone();
        let actions = div()
            .flex()
            .flex_row()
            .items_center()
            .h_full()
            // The theme button is this row's first child; remember its bounds so the dropdown
            // can be anchored under its right edge.
            .on_children_prepainted(move |bounds, _window, _cx| {
                if let Some(bounds) = bounds.first() {
                    *anchor.borrow_mut() = Point::new(bounds.left(), bounds.bottom());
                }
            })
            .child(self.titlebar_theme_button(theme, cx))
            .child(self.titlebar_update_button(theme, cx))
            .child(titlebar_icon_button(
                "titlebar-settings",
                "icons/gear.svg",
                theme,
                cx.listener(|this, _event, _window, cx| this.open_options(cx)),
            ));
        let weak = cx.weak_entity();

        ui::title_bar(theme)
            .child(ui::bar_title(t!("app.title").to_string(), theme))
            .child(ui::action_cluster(actions))
            .on_close_window(move |_event, window, cx| {
                if let Some(app) = weak.upgrade() {
                    app.update(cx, |app, cx| app.request_quit(window, cx));
                } else {
                    window.remove_window();
                }
            })
    }

    /// The titlebar theme button; its icon mirrors the current setting (monitor / sun / moon).
    fn titlebar_theme_button(&self, theme: Theme, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .id("titlebar-theme")
            .flex()
            .items_center()
            .justify_center()
            .w(px(TITLEBAR_ICON_BUTTON))
            .h_full()
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
            .when(self.theme_menu_open, move |style| {
                style.bg(rgb(theme.button_hover_bg))
            })
            .on_click(cx.listener(|this, _event, _window, cx| {
                this.theme_menu_open = !this.theme_menu_open;
                this.connect_menu_open = false;
                cx.notify();
            }))
            .child(
                svg()
                    .path(theme_setting_icon(self.theme_setting))
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
    }

    /// The theme dropdown: 跟随系统 / 亮色模式 / 暗黑模式, with a check on the active setting.
    pub(super) fn render_theme_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = *self.theme_menu_anchor.borrow();
        // Right-align the panel under its button, clamped so it never leaves the window.
        let left = (anchor.x - (px(THEME_MENU_WIDTH) - px(TITLEBAR_ICON_BUTTON))).max(px(4.0));

        let items = div()
            .flex()
            .flex_col()
            .w(px(THEME_MENU_WIDTH))
            .p_0p5()
            .child(self.theme_menu_item(
                "theme-menu-system",
                ThemeSetting::System,
                "icons/monitor.svg",
                t!("theme.follow_system").to_string(),
                cx,
            ))
            .child(self.theme_menu_item(
                "theme-menu-light",
                ThemeSetting::Light,
                "icons/sun.svg",
                t!("theme.light_mode").to_string(),
                cx,
            ))
            .child(self.theme_menu_item(
                "theme-menu-dark",
                ThemeSetting::Dark,
                "icons/moon.svg",
                t!("theme.dark_mode").to_string(),
                cx,
            ));

        ui::popup_panel(theme)
            .left(left)
            .top(anchor.y + px(4.0))
            .on_mouse_down_out(cx.listener(|this, _event, _window, cx| {
                this.theme_menu_open = false;
                cx.notify();
            }))
            .child(items)
    }

    /// One row of the theme dropdown: icon, label, and a check mark that stays invisible when the
    /// row is not the active setting, so rows never shift.
    fn theme_menu_item(
        &self,
        id: &'static str,
        setting: ThemeSetting,
        icon: &'static str,
        label: String,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.theme_setting == setting;
        div()
            .id(id)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .h(px(28.0))
            .px_2()
            .rounded_sm()
            .text_size(px(12.5))
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.theme_menu_open = false;
                this.set_theme(setting, cx);
                cx.notify();
            }))
            .child(
                svg()
                    .path(icon)
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_none()
                    .text_color(rgb(theme.text_muted)),
            )
            .child(div().flex_1().child(label))
            .child(
                svg()
                    .path("icons/check.svg")
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_none()
                    .text_color(rgb(theme.brand))
                    .opacity(if selected { 1.0 } else { 0.0 }),
            )
    }

    pub(super) fn render_main_toolbar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = self.connect_menu_anchor.clone();
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            // The first child is the New Connection button; remember where it sits so its engine
            // dropdown can be anchored under it.
            .on_children_prepainted(move |bounds, _window, _cx| {
                if let Some(bounds) = bounds.first() {
                    *anchor.borrow_mut() = Point::new(bounds.left(), bounds.bottom());
                }
            })
            .child(self.main_button(
                "main-connect",
                "icons/new_connection.svg",
                t!("main.new_connection").to_string(),
                MainButtonState {
                    active: self.connect_menu_open,
                    enabled: true,
                    caret: true,
                },
                cx.listener(|this, _event, _window, cx| {
                    this.connect_menu_open = !this.connect_menu_open;
                    this.theme_menu_open = false;
                    this.import_submenu = false;
                    // A toolbar-initiated New Connection is never filed under a group.
                    this.connect_menu_group = None;
                    this.pending_group = None;
                    cx.notify();
                }),
            ))
            .child(
                self.main_button(
                    "main-query",
                    "icons/new_query.svg",
                    t!("main.new_query").to_string(),
                    MainButtonState {
                        active: false,
                        enabled: true,
                        caret: false,
                    },
                    cx.listener(|this, _event, _window, cx| this.open_new_query(cx)),
                )
                .tooltip(ui::action_tooltip(
                    t!("main.new_query").to_string(),
                    Some(Box::new(NewQueryTab)),
                    Some(WORKSPACE_CONTEXT),
                )),
            )
            .child(main_separator(theme));

        // A document store (MongoDB) has collections and a query console, not views/routines/
        // accounts/backups; it uses the same 表 / 查询 ribbon as a key-value engine.
        let documents = self
            .active_connection_index(cx)
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Documents));
        let key_value = self
            .active_connection_index(cx)
            .is_some_and(|index| self.driver_supports(index, DriverCapability::KeyValue));
        let compact = key_value || documents;
        for (tab, icon, label_key) in MAIN_TABS {
            if compact && !matches!(tab, MainTab::Tables | MainTab::Queries) {
                continue;
            }
            // Unusable tabs (engines without the feature, or lists with no database open yet) are
            // hidden from the ribbon instead of shown greyed out.
            if !self.main_tab_usable(tab, cx) {
                continue;
            }
            let label = if documents && tab == MainTab::Tables {
                t!("main.collections").to_string()
            } else {
                t!(label_key).to_string()
            };
            bar = bar.child(self.render_main_tab(tab, icon, label, cx));
        }

        if self.main_tab == MainTab::Queries {
            bar = bar
                .child(main_separator(theme))
                .child(self.main_button(
                    "queries-open-folder",
                    "icons/folder.svg",
                    t!("query.folder.open").to_string(),
                    MainButtonState {
                        active: false,
                        enabled: true,
                        caret: false,
                    },
                    cx.listener(|this, _, _, cx| {
                        let path = this.config.queries_dir();
                        let _ = std::fs::create_dir_all(&path);
                        super::backup::reveal_in_file_manager(&path);
                        cx.notify();
                    }),
                ))
                .child(self.main_button(
                    "queries-change-folder",
                    "icons/folder.svg",
                    t!("query.folder.change").to_string(),
                    MainButtonState {
                        active: false,
                        enabled: true,
                        caret: false,
                    },
                    cx.listener(|this, _, _, cx| this.choose_queries_dir(cx)),
                ));
        }

        bar
    }

    /// The New Connection engine dropdown. Registered drivers come from the registry (ordered by
    /// their descriptor's `order`); the not-yet-implemented engines are listed greyed out, like
    /// Navicat's menu.
    pub(super) fn render_connect_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let anchor = *self.connect_menu_anchor.borrow();

        // Merge registered drivers with the planned placeholders, then sort once by `order`, so the
        // menu keeps a single stable, engine-driven order.
        let mut entries: Vec<(u16, DriverId, String, bool)> = self
            .registry
            .drivers_sorted()
            .into_iter()
            .map(|driver| {
                let descriptor = driver.descriptor();
                (
                    descriptor.order,
                    descriptor.id.clone(),
                    descriptor.display_name,
                    true,
                )
            })
            .collect();
        for (id, name, order) in PLANNED_ENGINES {
            let driver = DriverId::new(id);
            if self.registry.get(&driver).is_none() {
                entries.push((order, driver, name.to_string(), false));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));

        let mut items = div().flex().flex_col().w(px(150.0)).p_0p5();
        let target_group = self.connect_menu_group;
        for (_, id, name, enabled) in entries {
            let label = name;
            if enabled {
                let driver = id.clone();
                items = items.child(self.menu_row(
                    id.as_str().to_string(),
                    label,
                    cx.listener(move |this, _event, window, cx| {
                        this.connect_menu_open = false;
                        this.connect_menu_group = None;
                        this.pending_group = target_group;
                        this.open_new_form(driver.clone(), window, cx);
                    }),
                ));
            } else {
                items = items.child(
                    self.menu_row_disabled(id.as_str().to_string(), label)
                        .tooltip(ui::text_tooltip(t!("main.engine_planned").to_string())),
                );
            }
        }

        items = self.connect_menu_transfer_items(items, cx);

        ui::popup_panel(theme)
            .left(anchor.x)
            .top(anchor.y + px(2.0))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                // The 导入连接 flyout overflows past this panel, so a click on it also reads as
                // "outside" here; keep the menu alive when the click is on the flyout.
                let on_flyout = this.import_zone.borrow().contains(&event.position);
                if on_flyout {
                    return;
                }
                this.connect_menu_open = false;
                this.import_submenu = false;
                cx.notify();
            }))
            .child(items)
    }

    /// The New Connection dropdown's trailing group: 导入连接 (a submenu) and 导出连接.
    fn connect_menu_transfer_items(&self, mut items: Div, cx: &mut Context<'_, Self>) -> Div {
        let theme = self.theme;
        items = items
            .child(div().h(px(1.0)).my_1().bg(rgb(theme.border)))
            .child(self.import_connections_submenu_item(cx))
            .child(self.menu_row(
                "connect-export-connections",
                t!("connection.export_connection").to_string(),
                cx.listener(|this, _event, _window, cx| {
                    this.connect_menu_open = false;
                    this.import_submenu = false;
                    this.open_export_connections_window(cx);
                }),
            ));
        items
    }

    pub(super) fn render_main_tab(
        &self,
        tab: MainTab,
        icon: &'static str,
        label: String,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let active = self.main_tab == tab;
        self.main_button(
            SharedString::from(format!("main-tab-{}", tab as usize)),
            icon,
            label,
            MainButtonState {
                active,
                enabled: true,
                caret: false,
            },
            cx.listener(move |this, _event, _window, cx| this.select_main_tab(tab, cx)),
        )
    }

    /// The connection whose capabilities decide whether a main tab is available:
    /// Users follows the accounts scope, Sequences the open object pane (falling back to the
    /// active tab's connection), Backups the tree's backup scope. `None` means there is no
    /// connection context yet.
    fn main_tab_connection_index(&self, tab: MainTab, cx: &App) -> Option<usize> {
        match tab {
            MainTab::Users => self.users_connection_index(cx),
            MainTab::Sequences => self
                .object_pane
                .as_ref()
                .map(|pane| pane.read(cx).connection_index)
                .or_else(|| self.active_connection_index(cx)),
            MainTab::Backups => self
                .backup_scope(cx)
                .map(|(index, _, _)| index)
                .or_else(|| {
                    let selected = self.tree_pane.read(cx).selected.clone()?;
                    parse_tree_scope(&selected)
                        .map(|(index, _, _)| index)
                        .or_else(|| parse_scope_id(&selected).map(|(index, _)| index))
                        .or_else(|| {
                            selected
                                .strip_prefix("conn-")
                                .and_then(|rest| rest.split('-').next())
                                .and_then(|value| value.parse().ok())
                        })
                }),
            _ => None,
        }
    }

    /// Whether a main tab applies to the connection it would read from. Unusable tabs are hidden
    /// from the ribbon: Users/Functions/Sequences on engines without them (and Functions until a
    /// database is open), and Backups on engines without backup support.
    pub(super) fn main_tab_usable(&self, tab: MainTab, cx: &App) -> bool {
        match tab {
            MainTab::Users => self
                .main_tab_connection_index(tab, cx)
                .is_some_and(|index| self.driver_supports(index, DriverCapability::Users)),
            MainTab::Functions => self
                .object_pane
                .as_ref()
                .map(|pane| pane.read(cx).connection_index)
                .is_some_and(|index| self.driver_supports(index, DriverCapability::Routines)),
            MainTab::Sequences => self
                .main_tab_connection_index(tab, cx)
                .is_some_and(|index| self.driver_supports(index, DriverCapability::Sequences)),
            MainTab::Backups => self
                .main_tab_connection_index(tab, cx)
                .is_none_or(|index| self.driver_supports_backup(index)),
            _ => true,
        }
    }

    pub(super) fn main_button(
        &self,
        id: impl Into<SharedString>,
        icon: &'static str,
        label: String,
        state: MainButtonState,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let theme = self.theme;
        let MainButtonState {
            active,
            enabled,
            caret,
        } = state;
        let text_color = if active {
            theme.brand
        } else if enabled {
            theme.text
        } else {
            theme.text_muted
        };

        div()
            .id(id.into())
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1()
            // A minimum width keeps the short (mostly 2-character) labels on a common grid, but the
            // button grows past it for longer localized labels (e.g. "New Connection") so the text
            // never wraps onto a second line.
            .min_w(px(62.0))
            .px_2()
            .flex_none()
            .h(px(52.0))
            .rounded_sm()
            .when(enabled, |style| style.cursor_pointer())
            .text_color(rgb(text_color))
            .when(active, move |style| style.bg(rgb(theme.brand_muted)))
            .when(!active && enabled, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .when(enabled, |this| this.on_click(on_click))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_0p5()
                    .child(
                        svg()
                            .path(icon)
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex_none()
                            .text_color(rgb(text_color)),
                    )
                    .when(caret, move |row| {
                        row.child(
                            svg()
                                .path("icons/chevron-down.svg")
                                .w(px(11.0))
                                .h(px(11.0))
                                .flex_none()
                                .text_color(rgb(text_color)),
                        )
                    }),
            )
            .child(div().text_size(px(11.0)).whitespace_nowrap().child(label))
    }

    /// The `(connection_index, database_index)` implied by the connection tree's current
    /// selection, if it points at a database row or one of its children. Falls back to the open
    /// object pane's coordinates so the tree still follows the main tabs when the selection is a
    /// connection row.
    pub(super) fn tree_selection_scope(&self, cx: &App) -> Option<(usize, usize)> {
        if let Some(pair) = self
            .tree_pane
            .read(cx)
            .selected
            .as_deref()
            .and_then(parse_scope_id)
        {
            return Some(pair);
        }
        self.object_pane.as_ref().map(|pane| {
            let pane = pane.read(cx);
            (pane.connection_index, pane.database_index)
        })
    }

    /// The schema the tree's current selection belongs to, if it names one. Table/query/backup
    /// leaves inherit the pane's schema when that pane is already on the same database, so
    /// switching main tabs does not widen a schema-qualified engine back to every schema.
    pub(super) fn tree_selection_schema(
        &self,
        connection_index: usize,
        database_index: usize,
        cx: &App,
    ) -> Option<String> {
        let selected = self.tree_pane.read(cx).selected.clone()?;
        if let Some(rest) = selected.strip_prefix("schema-") {
            let mut parts = rest.splitn(3, '-');
            let connection = parts.next()?.parse::<usize>().ok()?;
            let database = parts.next()?.parse::<usize>().ok()?;
            let schema = parts.next()?;
            if connection == connection_index && database == database_index {
                return (!schema.is_empty()).then(|| schema.to_string());
            }
        }
        if let Some(rest) = selected.strip_prefix("cat-") {
            let mut parts = rest.splitn(3, '-');
            let connection = parts.next()?.parse::<usize>().ok()?;
            let database = parts.next()?.parse::<usize>().ok()?;
            let tail = parts.next()?;
            if connection == connection_index && database == database_index {
                let schema = tail.rsplit_once('-').map(|(scope, _)| scope).unwrap_or("");
                return (!schema.is_empty()).then(|| schema.to_string());
            }
        }
        // Object leaves carry no schema in their id; keep the pane's scope when it matches.
        self.object_pane.as_ref().and_then(|pane| {
            let pane = pane.read(cx);
            (pane.connection_index == connection_index && pane.database_index == database_index)
                .then(|| pane.schema.clone())
                .flatten()
        })
    }

    /// Move the connection tree's cursor onto `category`'s node under the currently selected
    /// database, so switching main tabs also moves the tree highlight.
    ///
    /// Any database-level selection belongs to the user: a main-tab switch must not steal it
    /// (doing so also cleared the Queries/Backups scope, left those tabs empty until the database
    /// was clicked again, and made a selected table lose its highlight). Only a connection row
    /// (or no selection at all) is moved onto the category node.
    fn select_tree_category(&mut self, category: Category, cx: &mut Context<'_, Self>) {
        let selected = self.tree_pane.read(cx).selected.clone();
        if selected
            .as_deref()
            .is_some_and(|id| !id.starts_with("conn-"))
        {
            return;
        }
        let Some((connection_index, database_index)) = self.tree_selection_scope(cx) else {
            return;
        };
        // Match the tree's own id shape (`cat-<ci>-<di>-<scope>-<id>`, scope empty here).
        let id = format!("cat-{connection_index}-{database_index}--{}", category.id());
        // The category is a single, non-selectable row: drop any connection/group multi-selection.
        self.tree_selection.clear();
        self.tree_pane.update(cx, |pane, cx| {
            pane.selected = Some(id);
            pane.selected_table = None;
            cx.notify();
        });
    }

    /// Clear the object list's per-database state (selection, search), shared by every main-tab
    /// switch so Users/Backups do not leave a stale list behind. The schema scope is kept: a
    /// schema-qualified engine must not silently widen back to every schema.
    fn clear_object_list_state(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(pane) = self.object_pane.as_ref() {
            pane.update(cx, |pane, cx| {
                pane.selected = None;
                pane.selected_routine = None;
                cx.notify();
            });
        }
        self.objects_selection.clear();
        self.objects_row_rects.clear();
        self.clear_object_search_unless_kept(cx);
        self.clear_info_routine();
    }

    pub(super) fn select_main_tab(&mut self, tab: MainTab, cx: &mut Context<'_, Self>) {
        if !self.main_tab_usable(tab, cx) {
            return;
        }
        self.main_tab = tab;
        // Clicking a main tab clears that list's own search even while 保留对象搜索 is on (the
        // setting keeps searches across database/connection switches, not a re-entry into the tab).
        self.clear_main_tab_search(tab, cx);
        // The sync page's 选项 popover and the New Connection menu are page-scoped.
        self.sync.options_open = false;
        self.connect_menu_open = false;
        if tab == MainTab::Users {
            self.refresh_users(cx);
            self.active_grid = None;
            self.active_query = None;
            self.active_design = None;
            self.saved_query_selected = None;
            self.query_selection.clear();
            self.clear_object_list_state(cx);
            cx.notify();
            return;
        }
        if tab == MainTab::Backups {
            self.select_tree_category(Category::Backups, cx);
            self.refresh_backups(cx);
            self.active_grid = None;
            self.active_query = None;
            self.active_design = None;
            self.saved_query_selected = None;
            self.query_selection.clear();
            self.clear_object_list_state(cx);
            cx.notify();
            return;
        }
        if tab == MainTab::Sync {
            self.active_grid = None;
            self.active_query = None;
            self.active_design = None;
            self.saved_query_selected = None;
            self.query_selection.clear();
            self.clear_object_list_state(cx);
            cx.notify();
            return;
        }
        let category = match tab {
            MainTab::Tables => Category::Tables,
            MainTab::Views => Category::Views,
            MainTab::Functions => Category::Functions,
            MainTab::Sequences => Category::Sequences,
            MainTab::Queries => Category::Queries,
            _ => return,
        };
        // A main tab shows the objects of the database/schema selected in the tree, not whatever
        // database the content pane happened to show last. Without this, opening a table in one
        // database and then clicking 表 left the other database's list on screen while the tree
        // highlighted the selected one.
        if let Some((connection_index, database_index)) = self.tree_selection_scope(cx) {
            let schema = self.tree_selection_schema(connection_index, database_index, cx);
            self.show_object_category(connection_index, database_index, schema, category, cx);
        } else if let Some(pane) = self.object_pane.as_ref() {
            pane.update(cx, |pane, cx| {
                pane.category = category;
                // Keep the pane's schema: a schema engine must keep showing only the schema the
                // user opened (resetting it to `None` would list every schema's objects).
                pane.selected = None;
                pane.selected_routine = None;
                cx.notify();
            });
        }
        // The previous category's multi-selection keys do not apply to the new one.
        self.objects_selection.clear();
        self.objects_row_rects.clear();
        if category == Category::Functions
            && let Some(pane) = self.object_pane.as_ref()
        {
            let (connection_index, database_index) = {
                let pane = pane.read(cx);
                (pane.connection_index, pane.database_index)
            };
            self.ensure_routines_loaded(connection_index, database_index, cx);
        }
        if category == Category::Sequences
            && let Some(pane) = self.object_pane.as_ref()
        {
            let (connection_index, database_index) = {
                let pane = pane.read(cx);
                (pane.connection_index, pane.database_index)
            };
            self.ensure_sequences_loaded(connection_index, database_index, cx);
        }
        self.clear_object_search_unless_kept(cx);
        // The object list's highlight is gone, so its routine detail should not linger either.
        self.clear_info_routine();
        self.active_grid = None;
        self.active_query = None;
        self.active_design = None;
        self.saved_query_selected = None;
        self.query_selection.clear();
        self.select_tree_category(category, cx);
        if tab == MainTab::Queries {
            self.refresh_query_files(cx);
        }
        cx.notify();
    }
}

/// Parse a connection-tree selection id (`db-` / `tbl-` / `cat-` / `qry-`) into its
/// `(connection_index, database_index)` pair.
fn parse_scope_id(id: &str) -> Option<(usize, usize)> {
    let rest = [
        "db-", "schema-", "tbl-", "rtn-", "seq-", "cat-", "qry-", "bak-", "keys-",
    ]
    .into_iter()
    .find_map(|prefix| id.strip_prefix(prefix))?;
    let mut parts = rest.splitn(3, '-');
    let connection_index = parts.next()?.parse().ok()?;
    let database_index = parts.next()?.parse().ok()?;
    Some((connection_index, database_index))
}

/// The icon for a theme setting, shared by the titlebar button and the dropdown rows.
fn theme_setting_icon(setting: ThemeSetting) -> &'static str {
    match setting {
        ThemeSetting::System => "icons/monitor.svg",
        ThemeSetting::Light => "icons/sun.svg",
        ThemeSetting::Dark => "icons/moon.svg",
    }
}

/// One titlebar icon button (GitHub, settings). `on_click` is the full handler so a call site can
/// pass either a plain closure or a `cx.listener`.
fn titlebar_icon_button(
    id: &'static str,
    icon: &'static str,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(TITLEBAR_ICON_BUTTON))
        .h_full()
        .cursor_pointer()
        .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
        .on_click(on_click)
        .child(
            svg()
                .path(icon)
                .w(px(16.0))
                .h(px(16.0))
                .flex_none()
                .text_color(rgb(theme.text_muted)),
        )
}

/// Open `url` in the OS default browser.
pub(super) fn open_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("rundll32")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        let _ = url;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{ConnectionNode, ConnectionStatus, Loadable};
    use gpui::AppContext;
    use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
    use std::sync::Arc;

    fn profile(id: &str, driver: &str) -> ConnectionProfile {
        ConnectionProfile {
            id: id.to_string(),
            name: id.to_string(),
            driver: DriverId::new(driver),
            host: String::new(),
            port: 0,
            username: String::new(),
            database: None,
            options: Default::default(),
            settings: Default::default(),
        }
    }

    fn node(id: &str, driver: &str) -> ConnectionNode {
        ConnectionNode {
            profile: profile(id, driver),
            password: None,
            password_saved: false,
            status: ConnectionStatus::Disconnected,
            databases: Loadable::Idle,
            expanded: false,
        }
    }

    /// Unusable main tabs are hidden (not greyed out): capability tabs on engines that lack
    /// them, and per-database tabs before a connection/database context exists.
    #[gpui_kit::test]
    fn unusable_main_tabs_are_hidden(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-main-tabs-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_mysql::MysqlDriver::new()));
        registry.register(Arc::new(rustgrid_mysql::MariaDbDriver::new()));
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        registry.register(Arc::new(rustgrid_clickhouse::ClickHouseDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections = vec![
                node("mysql", "mysql"),
                node("sqlite", "sqlite"),
                node("clickhouse", "clickhouse"),
                node("mariadb", "mariadb"),
            ];

            // Nothing selected or connected: the per-database/capability tabs are hidden too
            // (the startup ribbon shows only Tables, Views, Queries, Backups and Sync).
            assert!(app.main_tab_usable(MainTab::Tables, cx));
            assert!(app.main_tab_usable(MainTab::Views, cx));
            assert!(app.main_tab_usable(MainTab::Queries, cx));
            assert!(app.main_tab_usable(MainTab::Backups, cx));
            assert!(app.main_tab_usable(MainTab::Sync, cx));
            assert!(!app.main_tab_usable(MainTab::Users, cx));
            assert!(!app.main_tab_usable(MainTab::Functions, cx));
            assert!(!app.main_tab_usable(MainTab::Sequences, cx));

            // SQLite has no accounts, routines or sequences; backups are supported.
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("conn-1".to_string());
            });
            assert!(app.main_tab_usable(MainTab::Tables, cx));
            assert!(!app.main_tab_usable(MainTab::Users, cx));
            assert!(!app.main_tab_usable(MainTab::Functions, cx));
            assert!(!app.main_tab_usable(MainTab::Sequences, cx));
            assert!(app.main_tab_usable(MainTab::Backups, cx));

            // MySQL has accounts and routines but no sequences; Functions needs an open database.
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("conn-0".to_string());
            });
            assert!(app.main_tab_usable(MainTab::Users, cx));
            assert!(!app.main_tab_usable(MainTab::Functions, cx));
            assert!(!app.main_tab_usable(MainTab::Sequences, cx));
            assert!(app.main_tab_usable(MainTab::Backups, cx));

            // MariaDB supports sequences; Users/Sequences are available from the connection.
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("conn-3".to_string());
            });
            assert!(app.main_tab_usable(MainTab::Users, cx));
            assert!(!app.main_tab_usable(MainTab::Functions, cx));
            assert!(app.main_tab_usable(MainTab::Sequences, cx));
            assert!(app.main_tab_usable(MainTab::Backups, cx));

            // ClickHouse has no accounts, routines, sequences or backups.
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("conn-2".to_string());
            });
            assert!(app.main_tab_usable(MainTab::Tables, cx));
            assert!(!app.main_tab_usable(MainTab::Users, cx));
            assert!(!app.main_tab_usable(MainTab::Functions, cx));
            assert!(!app.main_tab_usable(MainTab::Sequences, cx));
            assert!(!app.main_tab_usable(MainTab::Backups, cx));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// Clicking a category or leaf in the connection tree switches the ribbon to that category's
    /// main tab and points the content pane at its list.
    #[gpui_kit::test]
    fn tree_category_selection_switches_the_main_tab(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-tree-main-tab-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_mysql::MysqlDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections = vec![node("mysql", "mysql")];
            app.main_tab = MainTab::Queries;
            app.show_tree_category(0, 0, None, Category::Tables, cx);
            assert!(matches!(app.main_tab, MainTab::Tables));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| { matches!(pane.read(cx).category, Category::Tables) })
            );

            app.show_tree_category(0, 0, None, Category::Views, cx);
            assert!(matches!(app.main_tab, MainTab::Views));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| { matches!(pane.read(cx).category, Category::Views) })
            );

            app.show_tree_category(0, 0, None, Category::Functions, cx);
            assert!(matches!(app.main_tab, MainTab::Functions));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| { matches!(pane.read(cx).category, Category::Functions) })
            );

            app.show_tree_category(0, 0, None, Category::Queries, cx);
            assert!(matches!(app.main_tab, MainTab::Queries));

            app.show_tree_category(0, 0, None, Category::Backups, cx);
            assert!(matches!(app.main_tab, MainTab::Backups));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// Navicat's interaction: opening or switching query tabs does not change the Objects tab's
    /// section; only clicking another top main tab does. Returning to the Objects tab therefore
    /// shows the list that was there before the query opened.
    #[gpui_kit::test]
    fn query_tabs_keep_the_objects_section(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-objects-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_mysql::MysqlDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections = vec![node("mysql", "mysql")];
            app.show_tree_category(0, 0, None, Category::Tables, cx);
            assert!(matches!(app.main_tab, MainTab::Tables));

            // 新建查询 opens a query tab but leaves the Objects section on 表.
            app.open_new_query(cx);
            assert_eq!(app.queries.len(), 1);
            assert_eq!(app.active_query, Some(0));
            assert!(matches!(app.main_tab, MainTab::Tables));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| matches!(pane.read(cx).category, Category::Tables))
            );

            // Switching to another query tab also leaves Objects unchanged.
            app.open_query_with(Some(0), Some("db".to_string()), None, cx);
            assert_eq!(app.queries.len(), 2);
            app.activate_query(0, cx);
            assert_eq!(app.active_query, Some(0));
            assert!(matches!(app.main_tab, MainTab::Tables));

            // The fixed Objects tab returns to the table list, not the saved-queries page.
            app.activate_grid(None, cx);
            assert_eq!(app.active_query, None);
            assert!(matches!(app.main_tab, MainTab::Tables));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| matches!(pane.read(cx).category, Category::Tables))
            );

            // Clicking another top main tab is what changes the Objects section.
            app.select_main_tab(MainTab::Views, cx);
            assert!(matches!(app.main_tab, MainTab::Views));
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| matches!(pane.read(cx).category, Category::Views))
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// Switching a main tab from the toolbar must not steal a selected table leaf: the tree keeps
    /// the table highlighted (and F2's table target), while the content pane shows the new
    /// category scoped to the same database. A bare connection selection still follows the tab.
    #[gpui_kit::test]
    fn main_tab_switch_keeps_selected_table_leaf(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-main-tab-leaf-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_mysql::MysqlDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections = vec![node("mysql", "mysql")];
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("tbl-0-0-orders_10m".to_string());
                tree.selected_table = Some((0, 0, "orders_10m".to_string(), false));
            });

            app.select_main_tab(MainTab::Queries, cx);
            assert!(matches!(app.main_tab, MainTab::Queries));
            let tree = app.tree_pane.read(cx);
            assert_eq!(tree.selected.as_deref(), Some("tbl-0-0-orders_10m"));
            assert_eq!(
                tree.selected_table,
                Some((0, 0, "orders_10m".to_string(), false))
            );
            assert!(
                app.object_pane
                    .as_ref()
                    .is_some_and(|pane| { matches!(pane.read(cx).category, Category::Queries) })
            );

            // A connection row has no database scope of its own, so the cursor still moves onto
            // the category node under the pane's database.
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("conn-0".to_string());
                tree.selected_table = None;
            });
            app.select_main_tab(MainTab::Views, cx);
            assert_eq!(
                app.tree_pane.read(cx).selected.as_deref(),
                Some("cat-0-0--v")
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }
}
