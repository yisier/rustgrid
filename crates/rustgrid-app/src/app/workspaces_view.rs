use std::collections::BTreeSet;

use gpui::Context;
use rustgrid_config::Workspace;

use super::AppView;

pub(super) struct WorkspaceDialog {
    pub(super) edit_id: Option<String>,
    pub(super) name: String,
    pub(super) connection_ids: BTreeSet<String>,
    pub(super) search: String,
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
        if !self.workspace_config_writable {
            return false;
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
        self.workspace_name_input = None;
        self.workspace_search_input = None;
        self.workspace_dialog = Some(WorkspaceDialog {
            edit_id: None,
            name: String::new(),
            connection_ids: BTreeSet::new(),
            search: String::new(),
        });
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
        });
        self.workspace_name_input = None;
        self.workspace_search_input = None;
        cx.notify();
    }

    fn notify_workspace_views(&mut self, cx: &mut Context<'_, Self>) {
        self.tree_pane.update(cx, |_, cx| cx.notify());
        self.sidebar_host.update(cx, |_, cx| cx.notify());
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

    pub(super) fn save_workspace_dialog(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.workspace_dialog.as_ref() else {
            return;
        };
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
                && workspace.name.eq_ignore_ascii_case(&name)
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
            });
            self.workspaces.active_workspace_id = Some(id);
            self.workspace_dialog = None;
            self.persist_workspaces(cx);
            self.notify_workspace_views(cx);
            cx.notify();
            return;
        };
        existing.name = name;
        existing.connection_ids = connection_ids;
        self.workspace_dialog = None;
        self.persist_workspaces(cx);
        self.notify_workspace_views(cx);
        cx.notify();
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
        self.workspaces
            .workspaces
            .retain(|workspace| workspace.id != confirm.id);
        if self.workspaces.active_workspace_id.as_deref() == Some(confirm.id.as_str()) {
            self.workspaces.active_workspace_id = None;
        }
        self.persist_workspaces(cx);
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
    format!("workspace-{timestamp}-{serial}")
}
