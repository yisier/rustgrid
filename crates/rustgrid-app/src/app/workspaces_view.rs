use std::collections::BTreeSet;

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, WeakEntity};
use rustgrid_config::{Workspace, WorkspacesFile};
use rustgrid_core::{ConnectionProfile, RemoteOptions};

use super::{
    AppView, ToastKind,
    ui::{ComboBox, ComboOption},
};
use crate::{session::ConnectionStatus, theme::Theme};

/// The picker value of "All connections"; workspace ids are never empty.
const ALL_CONNECTIONS: &str = "";

/// How every workspace id starts, which also tells their secrets apart from the connections'.
pub(super) const WORKSPACE_ID_PREFIX: &str = "workspace-";

fn workspace_options(workspaces: &WorkspacesFile) -> Vec<ComboOption> {
    std::iter::once(ComboOption::new(
        ALL_CONNECTIONS,
        t!("workspace.all_connections").to_string(),
    ))
    .chain(
        workspaces
            .workspaces
            .iter()
            .map(|workspace| ComboOption::new(workspace.id.clone(), workspace.name.clone())),
    )
    .collect()
}

pub(super) fn workspace_combo(
    workspaces: &WorkspacesFile,
    app: WeakEntity<AppView>,
    cx: &mut App,
) -> Entity<ComboBox> {
    let options = workspace_options(workspaces);
    let selected = workspaces.active_workspace_id.clone().unwrap_or_default();
    cx.new(|cx| {
        let mut combo = ComboBox::new(Theme::dark(), options, selected, 200.0, cx)
            .on_select(Rc::new(move |value, _window, cx| {
                let id = (value != ALL_CONNECTIONS).then(|| value.to_string());
                let _ = app.update(cx, |app, cx| app.set_active_workspace(id, cx));
            }))
            .full_width();
        combo.set_placeholder(t!("workspace.all_connections").to_string(), cx);
        combo
    })
}

pub(super) struct WorkspaceDialog {
    pub(super) edit_id: Option<String>,
    pub(super) name: String,
    pub(super) connection_ids: BTreeSet<String>,
    pub(super) search: String,
    /// The SSH settings being edited; saved only while `enabled`.
    pub(super) ssh: RemoteOptions,
    pub(super) ssh_host_missing: bool,
}

pub(super) struct WorkspaceDeleteConfirm {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) delete_scripts: bool,
}

impl AppView {
    pub(super) fn add_connection_to_workspace(
        &mut self,
        workspace_id: &str,
        connection_id: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(workspace) = self
            .workspaces
            .workspaces
            .iter_mut()
            .find(|workspace| workspace.id == workspace_id)
        else {
            return;
        };
        if !workspace
            .connection_ids
            .iter()
            .any(|id| id == connection_id)
        {
            workspace.connection_ids.push(connection_id.to_string());
            self.persist_workspaces(cx);
            self.notify_workspace_views(cx);
            cx.notify();
        }
    }

    pub(super) fn add_connection_to_active_workspace(
        &mut self,
        connection_id: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(workspace_id) = self
            .active_workspace()
            .map(|workspace| workspace.id.clone())
        else {
            return;
        };
        self.add_connection_to_workspace(&workspace_id, connection_id, cx);
    }

    pub(super) fn remove_connection_from_active_workspace(
        &mut self,
        connection_id: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(workspace_id) = self
            .active_workspace()
            .map(|workspace| workspace.id.clone())
        else {
            return;
        };
        if let Some(workspace) = self
            .workspaces
            .workspaces
            .iter_mut()
            .find(|workspace| workspace.id == workspace_id)
        {
            workspace.connection_ids.retain(|id| id != connection_id);
            self.persist_workspaces(cx);
            self.notify_workspace_views(cx);
            cx.notify();
        }
    }

    pub(super) fn active_workspace(&self) -> Option<&Workspace> {
        let id = self.workspaces.active_workspace_id.as_deref()?;
        self.workspaces
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id)
    }

    pub(super) fn set_active_workspace(&mut self, id: Option<String>, cx: &mut Context<'_, Self>) {
        if id.as_ref() == self.workspaces.active_workspace_id.as_ref() {
            return;
        }
        if id
            .as_ref()
            .is_some_and(|id| !self.workspaces.workspaces.iter().any(|ws| &ws.id == id))
        {
            return;
        }
        self.workspaces.active_workspace_id = id;
        self.persist_workspaces(cx);
        self.notify_workspace_views(cx);
        cx.notify();
    }

    pub(super) fn persist_workspaces(&mut self, cx: &mut Context<'_, Self>) -> bool {
        // What was loaded is not what is on disk, so saving would erase it.
        if !self.workspace_config_writable {
            self.error_dialog = Some(match self.config.load_workspaces() {
                Ok(_) => t!("workspace.restart_required").to_string(),
                Err(error) => error.to_string(),
            });
            cx.notify();
            return false;
        }
        // Saving, renaming and deleting a script update its entry in the file directly, so the
        // copy held here is stale: writing it back would forget the scripts' connections.
        if let Ok(saved) = self.config.load_workspaces() {
            for workspace in &mut self.workspaces.workspaces {
                if let Some(saved) = saved.workspaces.iter().find(|item| item.id == workspace.id) {
                    workspace.scripts = saved.scripts.clone();
                }
            }
        }
        match self.config.save_workspaces(&self.workspaces) {
            Ok(()) => true,
            Err(error) => {
                self.error_dialog = Some(error.to_string());
                cx.notify();
                false
            }
        }
    }

    pub(super) fn begin_workspace_create(&mut self, cx: &mut Context<'_, Self>) {
        if !self.workspace_config_writable {
            self.persist_workspaces(cx);
            return;
        }
        self.workspace_name_input = None;
        self.workspace_search_input = None;
        self.workspace_dialog = Some(WorkspaceDialog {
            edit_id: None,
            name: String::new(),
            connection_ids: BTreeSet::new(),
            search: String::new(),
            ssh: RemoteOptions::default(),
            ssh_host_missing: false,
        });
        self.workspace_ssh_inputs = None;
        cx.notify();
    }

    pub(super) fn begin_workspace_edit(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(workspace) = self.workspaces.workspaces.iter().find(|ws| ws.id == id) else {
            return;
        };
        self.workspace_dialog = Some(WorkspaceDialog {
            edit_id: Some(workspace.id.clone()),
            name: workspace.name.clone(),
            connection_ids: workspace.connection_ids.iter().cloned().collect(),
            search: String::new(),
            ssh: workspace.ssh.clone().unwrap_or_default(),
            ssh_host_missing: false,
        });
        self.workspace_ssh_inputs = None;
        self.workspace_name_input = None;
        self.workspace_search_input = None;
        cx.notify();
    }

    fn notify_workspace_views(&mut self, cx: &mut Context<'_, Self>) {
        self.tree_pane.update(cx, |_, cx| cx.notify());
        self.sidebar_host.update(cx, |_, cx| cx.notify());
        // Deferred: the picker itself is being updated when it is what switched the workspace.
        let combo = self.workspace_combo.clone();
        let options = workspace_options(&self.workspaces);
        let selected = self
            .workspaces
            .active_workspace_id
            .clone()
            .unwrap_or_default();
        cx.defer(move |cx| {
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        });
        self.refresh_query_files(cx);
    }

    pub(super) fn set_workspace_search(&mut self, value: String, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.workspace_dialog.as_mut() {
            dialog.search = value;
            cx.notify();
        }
    }

    pub(super) fn set_workspace_name(&mut self, value: String, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.workspace_dialog.as_mut() {
            dialog.name = value;
            cx.notify();
        }
    }

    pub(super) fn toggle_workspace_connection(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.workspace_dialog.as_mut() {
            if !dialog.connection_ids.insert(id.to_string()) {
                dialog.connection_ids.remove(id);
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_workspace_ssh(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.workspace_dialog.as_mut() {
            dialog.ssh.enabled = !dialog.ssh.enabled;
            dialog.ssh_host_missing = false;
            cx.notify();
        }
    }

    /// `profile` with the SSH settings it runs with: when it takes them from a workspace, that
    /// workspace's. Everything that opens a connection goes through here. A workspace without
    /// settings is an error, because connecting from this machine instead could reach another
    /// database.
    pub(super) fn resolve_remote(
        &self,
        mut profile: ConnectionProfile,
    ) -> Result<ConnectionProfile, String> {
        let remote = &mut profile.settings.remote;
        if remote.enabled
            && let Some(id) = remote.workspace_id.as_deref()
        {
            *remote = self
                .workspaces
                .workspaces
                .iter()
                .find(|workspace| workspace.id == id)
                .and_then(|workspace| workspace.ssh.clone())
                .ok_or_else(|| t!("form.remote.workspace_missing").to_string())?;
        }
        Ok(profile)
    }

    fn uses_workspace_ssh(profile: &ConnectionProfile, workspace_id: &str) -> bool {
        let remote = &profile.settings.remote;
        remote.enabled && remote.workspace_id.as_deref() == Some(workspace_id)
    }

    pub(super) fn save_workspace_dialog(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.workspace_dialog.as_mut() else {
            return;
        };
        if dialog.ssh.enabled && dialog.ssh.host.is_empty() {
            dialog.ssh_host_missing = true;
            cx.notify();
            return;
        }
        let ssh = dialog.ssh.enabled.then(|| dialog.ssh.clone());
        let name = dialog.name.trim().to_string();
        let edit_id = dialog.edit_id.clone();
        let requested_ids = dialog.connection_ids.clone();
        if name.is_empty() {
            self.error_dialog = Some(t!("workspace.name_required").to_string());
            cx.notify();
            return;
        }
        if self.workspaces.workspaces.iter().any(|workspace| {
            Some(workspace.id.as_str()) != edit_id.as_deref()
                && workspace.name.to_lowercase() == name.to_lowercase()
        }) {
            self.error_dialog = Some(t!("workspace.name_exists").to_string());
            cx.notify();
            return;
        }
        let id = edit_id.unwrap_or_else(new_workspace_id);
        let connection_ids: Vec<String> = requested_ids
            .iter()
            .filter(|id| {
                self.connections
                    .iter()
                    .any(|connection| &connection.profile.id == *id)
            })
            .cloned()
            .collect();
        let Some(existing) = self
            .workspaces
            .workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
        else {
            self.workspaces.workspaces.push(Workspace {
                id: id.clone(),
                name,
                connection_ids,
                scripts: Vec::new(),
                ssh,
            });
            self.workspaces.active_workspace_id = Some(id);
            self.workspace_dialog = None;
            if self.persist_workspaces(cx) {
                self.persist_secrets(cx);
            }
            self.notify_workspace_views(cx);
            cx.notify();
            return;
        };
        existing.name = name;
        existing.connection_ids = connection_ids;
        let ssh_changed = existing.ssh != ssh;
        existing.ssh = ssh;
        self.workspace_dialog = None;
        if self.persist_workspaces(cx) && ssh_changed {
            self.persist_secrets(cx);
            self.reconcile_mcp_bridges();
            if self.connections.iter().any(|node| {
                matches!(node.status, ConnectionStatus::Connected(_))
                    && Self::uses_workspace_ssh(&node.profile, &id)
            }) {
                self.toast(ToastKind::Info, t!("workspace.ssh_changed").to_string(), cx);
            }
        }
        self.notify_workspace_views(cx);
        cx.notify();
    }

    /// Connections that used the workspace's SSH settings get a copy, so they keep working.
    fn keep_ssh_of_deleted_workspace(&mut self, id: &str) {
        let Some(ssh) = self
            .workspaces
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id)
            .and_then(|workspace| workspace.ssh.clone())
        else {
            return;
        };
        for node in &mut self.connections {
            if Self::uses_workspace_ssh(&node.profile, id) {
                node.profile.settings.remote = ssh.clone();
                // Saving the SSH secret also saves the database password, which stays the user's
                // choice when there is one.
                if node.password.is_none() && !ssh.secret.is_empty() {
                    node.password_saved = true;
                }
            }
        }
    }

    pub(super) fn cancel_workspace_dialog(&mut self, cx: &mut Context<'_, Self>) {
        self.workspace_dialog = None;
        cx.notify();
    }

    pub(super) fn open_workspace_manager(&mut self, cx: &mut Context<'_, Self>) {
        self.workspace_dialog = None;
        self.workspace_manager_open = true;
        cx.notify();
    }

    pub(super) fn close_workspace_manager(&mut self, cx: &mut Context<'_, Self>) {
        self.workspace_manager_open = false;
        cx.notify();
    }

    pub(super) fn request_workspace_delete(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(workspace) = self.workspaces.workspaces.iter().find(|ws| ws.id == id) else {
            return;
        };
        self.workspace_manager_open = false;
        self.workspace_delete_confirm = Some(WorkspaceDeleteConfirm {
            id: workspace.id.clone(),
            name: workspace.name.clone(),
            delete_scripts: false,
        });
        cx.notify();
    }

    pub(super) fn toggle_workspace_delete_scripts(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(confirm) = self.workspace_delete_confirm.as_mut() {
            confirm.delete_scripts = !confirm.delete_scripts;
            cx.notify();
        }
    }

    pub(super) fn cancel_workspace_delete(&mut self, cx: &mut Context<'_, Self>) {
        self.workspace_delete_confirm = None;
        cx.notify();
    }

    pub(super) fn confirm_workspace_delete(&mut self, cx: &mut Context<'_, Self>) {
        let Some(confirm) = self.workspace_delete_confirm.take() else {
            return;
        };
        if confirm.delete_scripts {
            let dir = self.config.workspace_queries_dir(&confirm.id);
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file()
                        && path.extension().and_then(|ext| ext.to_str()) == Some("sql")
                        && let Err(error) = std::fs::remove_file(path)
                    {
                        self.error_dialog = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                }
            }
        }
        self.keep_ssh_of_deleted_workspace(&confirm.id);
        self.workspaces
            .workspaces
            .retain(|workspace| workspace.id != confirm.id);
        if self.workspaces.active_workspace_id.as_deref() == Some(confirm.id.as_str()) {
            self.workspaces.active_workspace_id = None;
        }
        // The connections first: they must not be left naming a workspace that is gone.
        self.persist_profiles(cx);
        if self.persist_workspaces(cx) {
            self.persist_secrets(cx);
        }
        self.notify_workspace_views(cx);
        cx.notify();
    }
}

fn new_workspace_id() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{WORKSPACE_ID_PREFIX}{timestamp}-{serial}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::sidebar,
        runtime::Runtime,
        session::{ConnectionNode, ConnectionStatus, Loadable},
    };
    use rustgrid_config::ConfigStore;
    use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry, SavedQuery};
    use std::sync::Arc;

    fn node(id: &str) -> ConnectionNode {
        ConnectionNode {
            profile: ConnectionProfile {
                id: id.to_string(),
                name: id.to_string(),
                driver: DriverId::new("sqlite"),
                host: String::new(),
                port: 0,
                username: String::new(),
                database: None,
                options: Default::default(),
                settings: Default::default(),
            },
            password: None,
            password_saved: false,
            status: ConnectionStatus::Disconnected,
            databases: Loadable::Idle,
            expanded: false,
        }
    }

    fn app_with(
        name: &str,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<AppView>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-workspace-view-{name}-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, _| app.connections = vec![node("a"), node("b")]);
        (app, path)
    }

    fn create(
        app: &mut AppView,
        name: &str,
        ids: &[&str],
        cx: &mut Context<'_, AppView>,
    ) -> String {
        app.begin_workspace_create(cx);
        app.set_workspace_name(name.to_string(), cx);
        for id in ids {
            app.toggle_workspace_connection(id, cx);
        }
        app.save_workspace_dialog(cx);
        assert_eq!(app.error_dialog, None);
        app.workspaces.active_workspace_id.clone().expect("active")
    }

    #[gpui_kit::test]
    fn switching_filters_the_tree_and_leaves_connections_and_layout_alone(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, path) = app_with("switch", cx);
        app.update(cx, |app, cx| {
            let layout = app.tree_layout.clone();
            let first = create(app, "First", &["a"], cx);
            assert_eq!(sidebar::visible_connection_ids(app), ["a"]);
            create(app, "Second", &["a", "b"], cx);
            assert_eq!(sidebar::visible_connection_ids(app), ["a", "b"]);
            app.set_active_workspace(Some(first), cx);
            assert_eq!(sidebar::visible_connection_ids(app), ["a"]);
            app.set_active_workspace(None, cx);
            assert_eq!(sidebar::visible_connection_ids(app), ["a", "b"]);
            assert_eq!(app.connections.len(), 2);
            assert!(app.tree_layout == layout);
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// A script's entry is written to the file directly, so saving the in-memory registry (every
    /// workspace switch does) must not drop it.
    #[gpui_kit::test]
    fn switching_keeps_the_connection_a_script_was_saved_with(cx: &mut gpui::TestAppContext) {
        let (app, path) = app_with("scripts", cx);
        app.update(cx, |app, cx| {
            let id = create(app, "Reports", &["a"], cx);
            app.config
                .save_query_file(&SavedQuery {
                    name: "monthly".into(),
                    sql: "select 1".into(),
                    connection_id: "a".into(),
                    group_id: None,
                    workspace_id: Some(id.clone()),
                    database: "main".into(),
                    schema: None,
                })
                .expect("save script");
            app.set_active_workspace(None, cx);
            app.set_active_workspace(Some(id), cx);
            let file = app
                .query_files
                .iter()
                .find(|file| file.name == "monthly")
                .expect("listed script");
            assert_eq!(file.connection_id, "a");
            assert_eq!(file.database, "main");

            // The connection leaves the workspace: the script still opens, bound to nothing.
            app.remove_connection_from_active_workspace("a", cx);
            let index = app
                .query_files
                .iter()
                .position(|file| file.name == "monthly")
                .expect("still listed");
            app.open_saved_query(index, cx);
            assert_eq!(app.queries.last().expect("tab").connection_index, None);
            assert!(app.error_dialog.is_some());
        });
        let _ = std::fs::remove_dir_all(path);
    }

    fn ssh_host(host: &str, secret: &str) -> RemoteOptions {
        RemoteOptions {
            enabled: true,
            host: host.into(),
            secret: secret.into(),
            ..Default::default()
        }
    }

    fn host_of(app: &AppView, index: usize) -> Result<String, String> {
        app.resolve_remote(app.connections[index].profile.clone())
            .map(|profile| profile.settings.remote.host)
    }

    fn reopen(path: &std::path::Path, cx: &mut gpui::TestAppContext) -> Entity<AppView> {
        let config = Arc::new(ConfigStore::with_root(path));
        cx.update(|cx| {
            cx.new(|cx| {
                AppView::new(
                    Arc::new(DriverRegistry::new()),
                    config,
                    Arc::new(Runtime::new()),
                    cx,
                )
            })
        })
    }

    #[gpui_kit::test]
    fn a_connection_can_run_with_the_ssh_settings_of_its_workspace(cx: &mut gpui::TestAppContext) {
        let (app, path) = app_with("ssh", cx);
        app.update(cx, |app, cx| {
            app.begin_workspace_create(cx);
            app.set_workspace_name("Team".into(), cx);
            app.toggle_workspace_connection("a", cx);
            app.toggle_workspace_ssh(cx);
            app.save_workspace_dialog(cx);
            let dialog = app.workspace_dialog.as_mut().expect("the host is required");
            assert!(dialog.ssh_host_missing);
            dialog.ssh = ssh_host("team", "team-secret");
            app.save_workspace_dialog(cx);
            assert!(app.workspace_dialog.is_none());
            let id = app.workspaces.active_workspace_id.clone().expect("active");

            // "a" follows the workspace and keeps its own settings aside; "b" only has its own.
            app.connections[0].profile.settings.remote = RemoteOptions {
                workspace_id: Some(id),
                ..ssh_host("own", "")
            };
            app.connections[1].profile.settings.remote = ssh_host("other", "");
            assert_eq!(host_of(app, 0).as_deref(), Ok("team"));
            assert_eq!(host_of(app, 1).as_deref(), Ok("other"));
            app.persist_profiles(cx);
        });
        let file = std::fs::read_to_string(path.join("workspaces.json")).expect("saved");
        assert!(!file.contains("team-secret"));

        let app = reopen(&path, cx);
        app.update(cx, |app, cx| {
            let id = app.workspaces.workspaces[0].id.clone();
            let remote = app
                .resolve_remote(app.connections[0].profile.clone())
                .expect("resolved")
                .settings
                .remote;
            assert_eq!(remote, ssh_host("team", "team-secret"));

            // An edit reaches the connection; switching the settings off never means "run here".
            app.begin_workspace_edit(&id, cx);
            app.workspace_dialog.as_mut().expect("dialog").ssh.host = "team2".into();
            app.save_workspace_dialog(cx);
            assert_eq!(host_of(app, 0).as_deref(), Ok("team2"));
            app.begin_workspace_edit(&id, cx);
            app.toggle_workspace_ssh(cx);
            app.save_workspace_dialog(cx);
            assert!(host_of(app, 0).is_err());
            app.connect(0, cx);
            assert!(app.error_dialog.take().is_some());
            assert!(matches!(
                app.connections[0].status,
                ConnectionStatus::Disconnected
            ));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn deleting_a_workspace_leaves_its_ssh_settings_to_its_connections(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, path) = app_with("ssh-delete", cx);
        app.update(cx, |app, cx| {
            let id = create(app, "Team", &["a"], cx);
            app.workspaces.workspaces[0].ssh = Some(ssh_host("team", "team-secret"));
            app.connections[0].profile.settings.remote = RemoteOptions {
                enabled: true,
                workspace_id: Some(id.clone()),
                ..Default::default()
            };
            app.request_workspace_delete(&id, cx);
            app.confirm_workspace_delete(cx);
        });
        let app = reopen(&path, cx);
        app.update(cx, |app, _| {
            assert!(app.workspaces.workspaces.is_empty());
            assert_eq!(
                app.connections[0].profile.settings.remote,
                ssh_host("team", "team-secret")
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn names_are_unique_ignoring_case_beyond_ascii(cx: &mut gpui::TestAppContext) {
        let (app, path) = app_with("names", cx);
        app.update(cx, |app, cx| {
            create(app, "Campañas", &[], cx);
            app.begin_workspace_create(cx);
            app.set_workspace_name("CAMPAÑAS".into(), cx);
            app.save_workspace_dialog(cx);
            assert!(app.error_dialog.is_some());
            assert_eq!(app.workspaces.workspaces.len(), 1);
        });
        let _ = std::fs::remove_dir_all(path);
    }
}
