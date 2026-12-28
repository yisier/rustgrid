//! Cross-database table paste.
//!
//! Copying a table remembers its source (connection profile id, database, schema, table names and
//! whether rows were included). Pasting into the same database duplicates it with the fast
//! engine-native copy; pasting into another database, connection or engine opens a confirmation
//! dialog and runs the shared transfer engine in [`super::table_transfer`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustgrid_core::DriverCapability;

use super::objects::object_display;
use super::table_transfer::{
    CopyContent, ExistingConflict, PasteJobSpec, PasteProgress, PasteReport, run_paste_tables,
};
use super::*;

/// Where a paste goes, resolved from the focused tree row, object list, or a context-menu target.
#[derive(Clone, Debug)]
pub(super) struct PasteTarget {
    pub connection_index: usize,
    pub database_index: usize,
    /// An explicit schema from the row (schema node, schema-qualified table name); `None` lets the
    /// resolver pick the object pane's schema or the engine's default.
    pub schema: Option<String>,
}

/// The cross-database paste confirmation dialog's state.
#[derive(Clone)]
pub(super) struct PasteTableDialog {
    /// Source connection profile id, resolved back to a live connection when confirmed.
    pub connection_id: String,
    pub source_connection_name: String,
    pub source_database: String,
    pub source_schema: String,
    pub names: Vec<String>,
    pub target_connection_index: usize,
    pub target_database_index: usize,
    pub target_connection_name: String,
    pub target_database: String,
    pub target_schema: String,
    pub target_has_schemas: bool,
    pub source_engine: String,
    pub target_engine: String,
    pub same_engine: bool,
    pub content: CopyContent,
    pub conflict: ExistingConflict,
}

/// Progress of a running paste; mapped to the cancelable progress dialog.
pub(super) struct PasteTablesProgress {
    pub done: usize,
    pub total: usize,
    /// The source table being copied; empty while preparing.
    pub current: String,
    pub cancel: Arc<AtomicBool>,
    pub cancelling: bool,
}

impl AppView {
    /// Remember one or more tables (with the requested copy content) for Ctrl+V / context-menu
    /// paste, anywhere in the app. The source schema is captured so a same-schema paste can keep
    /// the fast duplicate path while a schema/database/connection change goes through transfer.
    pub(super) fn set_table_clipboard(
        &mut self,
        connection_index: usize,
        database_index: usize,
        names: Vec<String>,
        include_data: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if names.is_empty() {
            return;
        }
        let Some(node) = self.connections.get(connection_index) else {
            return;
        };
        let connection_id = node.profile.id.clone();
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        let schema = self.clipboard_source_schema(connection_index, database_index, &names, cx);
        let count = names.len();
        self.table_clipboard = Some(TableClipboard {
            connection_id,
            database,
            schema,
            names,
            include_data,
        });
        self.toast(
            ToastKind::Success,
            t!("object.paste_copy_ready", count = count).to_string(),
            cx,
        );
    }

    /// The schema prefix of the copied tables: the qualified name's prefix, else the object pane's
    /// schema for that database, else the engine's default schema. Empty for schema-less engines.
    fn clipboard_source_schema(
        &self,
        connection_index: usize,
        database_index: usize,
        names: &[String],
        cx: &App,
    ) -> String {
        if let Some((schema, _)) = names.iter().find_map(|name| {
            name.split_once('.')
                .filter(|(schema, object)| !schema.is_empty() && !object.is_empty())
        }) {
            return schema.to_string();
        }
        if !self.driver_supports(connection_index, DriverCapability::Schemas) {
            return String::new();
        }
        if let Some(pane) = self.object_pane.as_ref() {
            let pane = pane.read(cx);
            if pane.connection_index == connection_index
                && pane.database_index == database_index
                && let Some(schema) = pane.schema.as_ref().filter(|schema| !schema.is_empty())
            {
                return schema.clone();
            }
        }
        self.preferred_schema(connection_index)
    }

    /// The target schema for a schema-aware connection: the explicit row schema, else the object
    /// pane's schema when it shows the same database, else the engine's default schema.
    fn resolve_paste_schema(
        &self,
        connection_index: usize,
        database_index: usize,
        explicit: Option<String>,
        cx: &App,
    ) -> String {
        if !self.driver_supports(connection_index, DriverCapability::Schemas) {
            return String::new();
        }
        if let Some(schema) = explicit.filter(|schema| !schema.is_empty()) {
            return schema;
        }
        if let Some(pane) = self.object_pane.as_ref() {
            let pane = pane.read(cx);
            if pane.connection_index == connection_index
                && pane.database_index == database_index
                && let Some(schema) = pane.schema.as_ref().filter(|schema| !schema.is_empty())
            {
                return schema.clone();
            }
        }
        self.preferred_schema(connection_index)
    }

    /// Engine display name for a connection (empty when unknown).
    fn paste_engine_name(&self, connection_index: usize) -> String {
        self.connections
            .get(connection_index)
            .and_then(|node| self.registry.get(&node.profile.driver))
            .map(|driver| driver.display_name())
            .unwrap_or_default()
    }

    /// Ctrl+V on the connection tree: paste relative to the selected row. A database/schema/
    /// category/table row is the destination; a connection row targets its default database; any
    /// other row keeps the original behaviour (duplicate inside the clipboard's source database).
    pub(super) fn paste_table_clipboard_from_tree(&mut self, cx: &mut Context<'_, Self>) {
        let selected = self.tree_pane.read(cx).selected.clone();
        if let Some(selected) = selected.as_deref() {
            if let Some((connection_index, database_index, mut schema)) = parse_tree_scope(selected)
            {
                if schema.is_none()
                    && let Some(name) = selected
                        .strip_prefix("tbl-")
                        .and_then(|rest| rest.splitn(3, '-').nth(2))
                    && let Some((prefix, object)) = name.split_once('.')
                    && !prefix.is_empty()
                    && !object.is_empty()
                {
                    schema = Some(prefix.to_string());
                }
                self.paste_table_clipboard(
                    PasteTarget {
                        connection_index,
                        database_index,
                        schema,
                    },
                    cx,
                );
                return;
            }
            if let Some(connection_index) = selected
                .strip_prefix("conn-")
                .and_then(|rest| rest.parse::<usize>().ok())
            {
                let database_index = self
                    .default_query_database(connection_index, cx)
                    .and_then(|name| self.database_index_by_name(connection_index, &name));
                if let Some(database_index) = database_index {
                    self.paste_table_clipboard(
                        PasteTarget {
                            connection_index,
                            database_index,
                            schema: None,
                        },
                        cx,
                    );
                } else {
                    self.error_dialog = Some(t!("object.paste_target_required").to_string());
                    cx.notify();
                }
                return;
            }
        }
        self.paste_table_clipboard_to_source(cx);
    }

    /// Paste with no database-scoped row selected: duplicate into the clipboard's source database.
    fn paste_table_clipboard_to_source(&mut self, cx: &mut Context<'_, Self>) {
        let Some(clipboard) = self.table_clipboard.clone() else {
            return;
        };
        let Some(connection_index) = self
            .connections
            .iter()
            .position(|node| node.profile.id == clipboard.connection_id)
        else {
            self.error_dialog = Some(t!("object.paste_source_missing").to_string());
            cx.notify();
            return;
        };
        let Some(database_index) =
            self.database_index_by_name(connection_index, &clipboard.database)
        else {
            self.error_dialog = Some(t!("object.paste_source_missing").to_string());
            cx.notify();
            return;
        };
        self.paste_table_clipboard(
            PasteTarget {
                connection_index,
                database_index,
                schema: (!clipboard.schema.is_empty()).then(|| clipboard.schema.clone()),
            },
            cx,
        );
    }

    /// Paste the remembered tables into `target`.
    ///
    /// The same connection, database and schema keeps the original in-database duplicate flow
    /// (new-name prompt for one table, confirmation for several). Any other destination goes
    /// through the cross-database confirmation dialog and the shared transfer engine.
    pub(super) fn paste_table_clipboard(
        &mut self,
        target: PasteTarget,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(clipboard) = self.table_clipboard.clone() else {
            return;
        };
        if clipboard.names.is_empty() {
            return;
        }
        let Some(target_database) =
            self.database_name(target.connection_index, target.database_index)
        else {
            self.error_dialog = Some(t!("object.paste_target_required").to_string());
            cx.notify();
            return;
        };
        let target_has_schemas =
            self.driver_supports(target.connection_index, DriverCapability::Schemas);
        let target_schema = self.resolve_paste_schema(
            target.connection_index,
            target.database_index,
            target.schema,
            cx,
        );
        let source_index = self
            .connections
            .iter()
            .position(|node| node.profile.id == clipboard.connection_id);
        let same_target = source_index == Some(target.connection_index)
            && clipboard.database == target_database
            && (!target_has_schemas || clipboard.schema.eq_ignore_ascii_case(&target_schema));
        if same_target {
            if self.connection_arc(target.connection_index).is_none() {
                self.error_dialog = Some(t!("object.paste_target_not_connected").to_string());
                cx.notify();
                return;
            }
            if clipboard.names.len() > 1 {
                self.copy_tables_confirm = Some(CopyTablesConfirm {
                    connection_index: target.connection_index,
                    database_index: target.database_index,
                    names: clipboard.names,
                    include_data: clipboard.include_data,
                });
                cx.notify();
            } else if let Some(name) = clipboard.names.into_iter().next() {
                self.begin_copy_table(
                    target.connection_index,
                    target.database_index,
                    name,
                    clipboard.include_data,
                    cx,
                );
            }
            return;
        }
        if self.driver_supports(target.connection_index, DriverCapability::KeyValue)
            || self.driver_supports(target.connection_index, DriverCapability::Documents)
        {
            self.error_dialog = Some(t!("object.paste_unsupported_target").to_string());
            cx.notify();
            return;
        }
        if self.connection_arc(target.connection_index).is_none() {
            self.error_dialog = Some(t!("object.paste_target_not_connected").to_string());
            cx.notify();
            return;
        }
        if self
            .connections
            .get(target.connection_index)
            .is_some_and(|node| node.profile.settings.read_only)
        {
            self.error_dialog = Some(t!("object.paste_target_read_only").to_string());
            cx.notify();
            return;
        }
        let Some(source_index) = source_index else {
            self.error_dialog = Some(t!("object.paste_source_missing").to_string());
            cx.notify();
            return;
        };
        if self.connection_arc(source_index).is_none() {
            self.error_dialog = Some(t!("object.paste_source_not_connected").to_string());
            cx.notify();
            return;
        }
        let source_connection_name = self
            .connections
            .get(source_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let target_connection_name = self
            .connections
            .get(target.connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let source_dialect = self.driver_dialect(source_index);
        let target_dialect = self.driver_dialect(target.connection_index);
        self.paste_table_dialog = Some(PasteTableDialog {
            connection_id: clipboard.connection_id,
            source_connection_name,
            source_database: clipboard.database,
            source_schema: clipboard.schema,
            names: clipboard.names,
            target_connection_index: target.connection_index,
            target_database_index: target.database_index,
            target_connection_name,
            target_database,
            target_schema,
            target_has_schemas,
            source_engine: self.paste_engine_name(source_index),
            target_engine: self.paste_engine_name(target.connection_index),
            same_engine: source_dialect == target_dialect,
            content: if clipboard.include_data {
                CopyContent::StructureAndData
            } else {
                CopyContent::StructureOnly
            },
            conflict: ExistingConflict::Rename,
        });
        cx.notify();
    }

    /// Close the cross-database paste confirmation dialog without copying.
    pub(super) fn cancel_paste_table_dialog(&mut self, cx: &mut Context<'_, Self>) {
        self.paste_table_dialog = None;
        cx.notify();
    }

    /// Pick the copy content in the cross-database paste dialog.
    pub(super) fn paste_dialog_set_content(
        &mut self,
        content: CopyContent,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(dialog) = self.paste_table_dialog.as_mut() {
            dialog.content = content;
        }
        cx.notify();
    }

    /// Pick the existing-table policy in the cross-database paste dialog.
    pub(super) fn paste_dialog_set_conflict(
        &mut self,
        conflict: ExistingConflict,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(dialog) = self.paste_table_dialog.as_mut() {
            dialog.conflict = conflict;
        }
        cx.notify();
    }

    /// Confirm the cross-database paste dialog and start the transfer job.
    pub(super) fn confirm_paste_table_dialog(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.paste_table_dialog.take() else {
            return;
        };
        let Some(source_index) = self
            .connections
            .iter()
            .position(|node| node.profile.id == dialog.connection_id)
        else {
            self.error_dialog = Some(t!("object.paste_source_missing").to_string());
            cx.notify();
            return;
        };
        let (Some(source_connection), Some(target_connection)) = (
            self.connection_arc(source_index),
            self.connection_arc(dialog.target_connection_index),
        ) else {
            self.error_dialog = Some(t!("object.paste_target_not_connected").to_string());
            cx.notify();
            return;
        };
        let Some(target_database) =
            self.database_name(dialog.target_connection_index, dialog.target_database_index)
        else {
            self.error_dialog = Some(t!("object.paste_target_required").to_string());
            cx.notify();
            return;
        };
        let Some(target_connection_id) = self
            .connections
            .get(dialog.target_connection_index)
            .map(|node| node.profile.id.clone())
        else {
            self.error_dialog = Some(t!("object.paste_target_not_connected").to_string());
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let runtime = self.runtime.clone();
        let spec = PasteJobSpec {
            source: source_connection,
            source_database: dialog.source_database.clone(),
            source_names: dialog.names.clone(),
            source_dialect: self.driver_dialect(source_index),
            target: target_connection,
            target_database: target_database.clone(),
            target_schema: dialog.target_schema.clone(),
            target_has_schemas: dialog.target_has_schemas,
            target_dialect: self.driver_dialect(dialog.target_connection_index),
            content: dialog.content,
            conflict: dialog.conflict,
            cancel: cancel.clone(),
        };
        let total = spec.source_names.len();
        self.paste_tables_progress = Some(PasteTablesProgress {
            done: 0,
            total,
            current: String::new(),
            cancel,
            cancelling: false,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut on_progress = |progress: PasteProgress| {
                let _ = this.update(cx, |view, cx| {
                    if let Some(state) = view.paste_tables_progress.as_mut() {
                        state.done = progress.done;
                        state.total = progress.total;
                        state.current = progress.table;
                    }
                    cx.notify();
                });
            };
            let report = run_paste_tables(&runtime, spec, &mut on_progress).await;
            let _ = this.update(cx, |view, cx| {
                view.paste_tables_progress = None;
                if let Some(connection_index) = view
                    .connections
                    .iter()
                    .position(|node| node.profile.id == target_connection_id)
                    && let Some(database_index) =
                        view.database_index_by_name(connection_index, &target_database)
                    && report.fatal.is_none()
                {
                    view.reload_tables(connection_index, database_index, cx);
                }
                view.finish_paste_tables(report, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask the running paste job to stop after the current page; the progress dialog shows the
    /// cancelling state until the job returns.
    pub(super) fn cancel_paste_tables(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(progress) = self.paste_tables_progress.as_mut() {
            progress.cancelling = true;
            progress.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// Report a finished paste job: an error dialog with every failed table, or a toast summary.
    fn finish_paste_tables(&mut self, report: PasteReport, cx: &mut Context<'_, Self>) {
        if let Some(fatal) = report.fatal {
            self.error_dialog = Some(fatal);
            return;
        }
        let copied = report.copied.len();
        let skipped = report.skipped.len();
        if !report.failed.is_empty() {
            let mut message = t!(
                "object.paste_result_failed",
                copied = copied,
                skipped = skipped,
                failed = report.failed.len()
            )
            .to_string();
            for (name, error) in &report.failed {
                message.push('\n');
                message.push_str(&format!("{}: {}", object_display(name), error));
            }
            if report.cancelled {
                message.push('\n');
                message.push_str(t!("object.paste_cancelled").as_ref());
            }
            self.error_dialog = Some(message);
            return;
        }
        if report.cancelled {
            self.toast(
                ToastKind::Info,
                t!("object.paste_cancelled_copied", copied = copied).to_string(),
                cx,
            );
        } else if skipped > 0 {
            self.toast(
                ToastKind::Success,
                t!(
                    "object.paste_done_skipped",
                    copied = copied,
                    skipped = skipped
                )
                .to_string(),
                cx,
            );
        } else {
            self.toast(
                ToastKind::Success,
                t!("object.paste_done", copied = copied).to_string(),
                cx,
            );
        }
    }
}
