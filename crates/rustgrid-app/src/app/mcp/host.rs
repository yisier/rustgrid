//! The application side of the MCP service: one channel handled on the GPUI thread.

use std::{
    hash::{Hash, Hasher},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui::Context;
use rustgrid_core::{Connection, DriverCapability, SavedQuery};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use super::{
    access::runs_without_approval,
    approval::{ApprovalQueue, PendingApproval, RunSnapshot},
    bridge::BridgeKey,
    runs::{RESPONSE_LIMIT, Runs, clip},
    server::args,
};
use crate::{
    app::{AppView, sql_diagnostics},
    session::{ConnectionStatus, Loadable, QueryTab, RunScope},
};

/// Without an answer by then, a statement is rejected.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a catalog lookup may take.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(30);
/// What one list or text answer may take, leaving room for the surrounding fields.
const CONTENT_LIMIT: usize = 30_000;
const MAX_SQL_BYTES: usize = 512 * 1024;

type Answer = Result<Value, String>;

pub(super) enum Call {
    ListWorkspaces,
    ListConnections,
    ListSchemas(args::Database),
    ListTables(args::Tables),
    DescribeTable(args::Table),
    ListQueries(args::Page),
    ReadQuery(args::ReadQuery),
    CreateQuery(args::CreateQuery),
    UpdateQuery(args::UpdateQuery),
    CheckQuery(args::CheckQuery),
    RunQuery(args::RunQuery),
    ReadResult(args::ReadResult),
    CancelQuery(args::Run),
    /// The approval's time is over.
    ExpireApproval(String),
    /// The agent left.
    Disconnect,
}

struct HostRequest {
    owner: String,
    /// The SSH host the agent runs on.
    scope: Option<BridgeKey>,
    call: Call,
    answer: oneshot::Sender<Answer>,
}

/// One agent's way to the application. Its runs and approvals end when the last clone is dropped.
#[derive(Clone)]
pub(super) struct HostClient {
    session: Arc<Session>,
    changed: watch::Receiver<()>,
}

struct Session {
    tx: mpsc::UnboundedSender<HostRequest>,
    owner: String,
    scope: Option<BridgeKey>,
    connected: Arc<AtomicUsize>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.connected.fetch_sub(1, Ordering::Relaxed);
        let _ = self.tx.send(HostRequest {
            owner: std::mem::take(&mut self.owner),
            scope: None,
            call: Call::Disconnect,
            answer: oneshot::channel().0,
        });
    }
}

impl HostClient {
    pub async fn call(&self, call: Call) -> Answer {
        let stopped = || "RustGrid stopped answering.".to_string();
        let (answer, receiver) = oneshot::channel();
        self.session
            .tx
            .send(HostRequest {
                owner: self.session.owner.clone(),
                scope: self.session.scope.clone(),
                call,
                answer,
            })
            .map_err(|_| stopped())?;
        receiver.await.map_err(|_| stopped())?
    }

    /// Read a run's result, waiting up to `wait` for it to be approved and to finish.
    pub async fn read_when_done(&self, args: args::ReadResult, wait: Duration) -> Answer {
        let deadline = tokio::time::Instant::now() + wait;
        let mut changed = self.changed.clone();
        loop {
            changed.borrow_and_update();
            let value = self.call(Call::ReadResult(args.clone())).await?;
            let pending = matches!(
                value["status"].as_str(),
                Some("awaiting_approval" | "running")
            );
            if !pending
                || !matches!(
                    tokio::time::timeout_at(deadline, changed.changed()).await,
                    Ok(Ok(()))
                )
            {
                return Ok(value);
            }
        }
    }
}

pub(crate) struct AgentState {
    tx: mpsc::UnboundedSender<HostRequest>,
    rx: Option<mpsc::UnboundedReceiver<HostRequest>>,
    connected: Arc<AtomicUsize>,
    /// Signalled whenever a run changes state, for the agents waiting on one.
    changed: watch::Sender<()>,
    runs: Runs,
    approvals: ApprovalQueue,
    /// The tab each agent runs loose SQL in, reused so a session does not fill the tab strip.
    tabs: Vec<(String, u64)>,
    pub(super) bridges: super::bridge::BridgeManager,
    /// The host of the agent whose call is being handled.
    scope: Option<BridgeKey>,
}

#[derive(Clone)]
pub(super) struct AgentHandle {
    tx: mpsc::UnboundedSender<HostRequest>,
    connected: Arc<AtomicUsize>,
    changed: watch::Sender<()>,
}

impl AgentHandle {
    fn client(&self, scope: Option<BridgeKey>) -> HostClient {
        self.connected.fetch_add(1, Ordering::Relaxed);
        HostClient {
            session: Arc::new(Session {
                tx: self.tx.clone(),
                owner: uuid::Uuid::new_v4().to_string(),
                scope,
                connected: self.connected.clone(),
            }),
            changed: self.changed.subscribe(),
        }
    }

    /// Serve one agent until it leaves. It only sees connections of the host it runs on; `None`
    /// leaves that limit out. Must be called on the runtime.
    pub fn serve_agent<R, W>(&self, scope: Option<BridgeKey>, read: R, write: W)
    where
        R: tokio::io::AsyncRead + Send + Unpin + 'static,
        W: tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        tokio::spawn(super::server::serve_agent(self.client(scope), read, write));
    }
}

impl Default for AgentState {
    fn default() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: Some(rx),
            connected: Arc::default(),
            changed: watch::Sender::new(()),
            runs: Runs::default(),
            approvals: ApprovalQueue::default(),
            tabs: Vec::new(),
            bridges: super::bridge::BridgeManager::default(),
            scope: None,
        }
    }
}

impl AgentState {
    pub(super) fn handle(&self) -> AgentHandle {
        AgentHandle {
            tx: self.tx.clone(),
            connected: self.connected.clone(),
            changed: self.changed.clone(),
        }
    }

    /// How many agents are connected.
    pub fn count(&self) -> usize {
        self.connected.load(Ordering::Relaxed)
    }

    /// The statement to show the user.
    pub fn approval(&self) -> Option<&PendingApproval> {
        self.approvals.current()
    }

    /// A query tab finished a run. Ignored unless an agent started it.
    pub fn run_finished(
        &mut self,
        tab_id: u64,
        generation: u64,
        entries: &[crate::session::RunEntry],
        skipped: usize,
    ) {
        self.runs.finish(tab_id, generation, entries, skipped);
        self.changed.send_replace(());
    }

    pub fn run_stopped(&mut self, tab_id: u64) {
        self.runs.stopped(tab_id);
        self.changed.send_replace(());
    }

    pub fn tab_closed(&mut self, tab_id: u64) {
        self.runs.tab_closed(tab_id);
        self.tabs.retain(|(_, tab)| *tab != tab_id);
        self.changed.send_replace(());
    }

    fn end_run(&mut self, run_id: &str, status: &'static str, message: impl Into<String>) {
        self.runs.end(run_id, status, message);
        self.changed.send_replace(());
    }

    pub fn start(&mut self, cx: &mut Context<'_, AppView>) {
        self.bridges.start(cx);
        let Some(mut rx) = self.rx.take() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Some(request) = rx.recv().await {
                let handled = this.update(cx, |app, cx| {
                    app.mcp.scope = request.scope;
                    app.handle_agent_call(request.owner, request.call, request.answer, cx);
                    app.mcp.scope = None;
                });
                if handled.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

impl AppView {
    fn agent_may_use(&self, profile: &rustgrid_core::ConnectionProfile) -> bool {
        profile.settings.allow_ai_agents
            && self.mcp.scope.as_ref().is_none_or(|host| {
                self.resolve_remote(profile.clone()).is_ok_and(|profile| {
                    let remote = &profile.settings.remote;
                    remote.enabled && BridgeKey::from(remote) == *host
                })
            })
    }

    /// The connection `id` names, when agents may use it. Every tool resolves connections here.
    fn agent_connection(&self, id: &str) -> Result<usize, String> {
        self.connections
            .iter()
            .position(|node| node.profile.id == id && self.agent_may_use(&node.profile))
            .ok_or_else(|| "Unknown connection. Call list_connections.".to_string())
    }

    fn agent_open_connection(&self, id: &str) -> Result<(usize, Arc<dyn Connection>), String> {
        let index = self.agent_connection(id)?;
        let connection = self.connection_arc(index).ok_or_else(|| {
            "This connection is closed. Ask the user to open it in RustGrid.".to_string()
        })?;
        Ok((index, connection))
    }

    /// The database a call works in: the one asked for, else the connection's only choice.
    fn agent_database(&self, index: usize, asked: Option<String>) -> Option<String> {
        let node = &self.connections[index];
        asked
            .filter(|name| !name.is_empty())
            .or_else(|| {
                node.profile
                    .database
                    .clone()
                    .filter(|name| !name.is_empty() && !self.is_file_connection(index))
            })
            .or_else(|| match &node.databases {
                Loadable::Loaded(databases) if databases.len() == 1 => {
                    Some(databases[0].name.clone())
                }
                _ => None,
            })
    }

    /// Whether the profile's `database` is a file path instead of a database name.
    fn is_file_connection(&self, index: usize) -> bool {
        self.registry
            .get(&self.connections[index].profile.driver)
            .is_some_and(|driver| {
                driver.descriptor().connection_form.home == rustgrid_core::ConnectionHomePage::File
            })
    }

    pub(super) fn handle_agent_call(
        &mut self,
        owner: String,
        call: Call,
        answer: oneshot::Sender<Answer>,
        cx: &mut Context<'_, Self>,
    ) {
        let value = match call {
            Call::ListWorkspaces => Ok(self.agent_workspaces()),
            Call::ListConnections => Ok(self.agent_connections()),
            Call::ListSchemas(args) => {
                return self.agent_catalog(
                    args.connection_id,
                    args.database,
                    answer,
                    move |connection, database, _| async move {
                        let schemas = connection.list_schemas(&database).await?;
                        Ok(page_of("schemas", schemas.into_iter().map(Value::from), 0))
                    },
                );
            }
            Call::ListTables(args) => {
                return self.agent_catalog(
                    args.connection_id,
                    args.database,
                    answer,
                    move |connection, database, _| async move {
                        let prefix = args
                            .schema
                            .map(|schema| format!("{schema}.").to_lowercase());
                        let search = args.search.unwrap_or_default().to_lowercase();
                        let tables = connection.list_tables(&database).await?;
                        Ok(page_of(
                            "tables",
                            tables
                                .into_iter()
                                .filter(|table| {
                                    let name = table.name.to_lowercase();
                                    prefix
                                        .as_ref()
                                        .is_none_or(|prefix| name.starts_with(prefix))
                                        && name.contains(&search)
                                })
                                .map(|table| json!({"name": table.name, "kind": table.kind})),
                            args.offset.unwrap_or(0),
                        ))
                    },
                );
            }
            Call::DescribeTable(args) => {
                return self.agent_catalog(
                    args.connection_id,
                    args.database,
                    answer,
                    move |connection, database, schemas| async move {
                        let table = match args.schema.filter(|schema| !schema.is_empty()) {
                            Some(schema) if schemas && !args.table.contains('.') => {
                                format!("{schema}.{}", args.table)
                            }
                            _ => args.table,
                        };
                        let definition = connection.table_schema(&database, &table).await?;
                        Ok(describe(&table, &definition))
                    },
                );
            }
            Call::ListQueries(args) => Ok(self.agent_queries(args.offset.unwrap_or(0))),
            Call::ReadQuery(args) => self.agent_read_query(args),
            Call::CreateQuery(args) => self.agent_create_query(args, cx),
            Call::UpdateQuery(args) => self.agent_update_query(args, cx),
            Call::CheckQuery(args) => self.agent_check_query(args),
            Call::RunQuery(args) => self.agent_run_query(&owner, args, cx),
            Call::ReadResult(args) => self.agent_run_visible(&owner, &args.run_id).and_then(|()| {
                self.mcp
                    .runs
                    .read(
                        &owner,
                        &args.run_id,
                        args.result_index.unwrap_or(0),
                        args.offset.unwrap_or(0),
                        args.page_size,
                    )
                    .ok_or_else(unknown_run)
            }),
            Call::CancelQuery(args) => self.agent_cancel(&owner, &args.run_id, cx),
            Call::ExpireApproval(run_id) => {
                if self.mcp.approvals.take(&run_id).is_some() {
                    self.mcp.end_run(
                        &run_id,
                        "rejected",
                        "Nobody approved this SQL in time, so it did not run.",
                    );
                    cx.notify();
                }
                return;
            }
            Call::Disconnect => {
                self.mcp.runs.remove_owner(&owner);
                self.mcp.approvals.remove_owner(&owner);
                self.mcp.tabs.retain(|(tab_owner, _)| *tab_owner != owner);
                cx.notify();
                return;
            }
        };
        let _ = answer.send(value);
    }

    /// Run a catalog lookup on the runtime and answer with its result.
    fn agent_catalog<F, Fut>(
        &self,
        connection_id: String,
        database: Option<String>,
        answer: oneshot::Sender<Answer>,
        lookup: F,
    ) where
        F: FnOnce(Arc<dyn Connection>, String, bool) -> Fut,
        Fut: Future<Output = rustgrid_core::Result<Value>> + Send + 'static,
    {
        let resolved =
            self.agent_open_connection(&connection_id)
                .and_then(|(index, connection)| {
                    let database = self.agent_database(index, database).ok_or_else(|| {
                        "database is required: this connection has several. See list_connections."
                            .to_string()
                    })?;
                    Ok((index, connection, database))
                });
        let (index, connection, database) = match resolved {
            Ok(resolved) => resolved,
            Err(error) => {
                let _ = answer.send(Err(error));
                return;
            }
        };
        let schemas = self.driver_supports(index, DriverCapability::Schemas);
        let lookup = lookup(connection, database, schemas);
        self.runtime.spawn(async move {
            let value = match tokio::time::timeout(CATALOG_TIMEOUT, lookup).await {
                Ok(value) => value.map_err(|error| clip(&error.to_string(), 4_000).0),
                Err(_) => Err("The server did not answer in time.".to_string()),
            };
            let _ = answer.send(value);
        });
    }

    fn agent_workspaces(&self) -> Value {
        let active = self.workspaces.active_workspace_id.as_deref();
        let items = self.workspaces.workspaces.iter().map(|workspace| {
            json!({
                "id": workspace.id,
                "name": workspace.name,
                "active": active == Some(workspace.id.as_str()),
                "connection_ids": workspace
                    .connection_ids
                    .iter()
                    .filter(|id| self.agent_connection(id).is_ok())
                    .collect::<Vec<_>>(),
            })
        });
        page_of("workspaces", items, 0)
    }

    fn agent_connections(&self) -> Value {
        let items = self
            .connections
            .iter()
            .enumerate()
            .filter(|(_, node)| self.agent_may_use(&node.profile))
            .map(|(index, node)| {
                let databases: Vec<&str> = match &node.databases {
                    Loadable::Loaded(databases) => databases
                        .iter()
                        .take(200)
                        .map(|database| database.name.as_str())
                        .collect(),
                    _ => Vec::new(),
                };
                json!({
                    "id": node.profile.id,
                    "name": node.profile.name,
                    "engine": node.profile.driver,
                    "open": matches!(node.status, ConnectionStatus::Connected(_)),
                    "read_only": node.profile.settings.read_only,
                    "default_database": self.agent_database(index, None),
                    "databases": databases,
                })
            });
        page_of("connections", items, 0)
    }

    /// Whether agents may see a saved query: its connection must be enabled. A group's queries run
    /// on several connections, so they stay out.
    fn agent_sees_query(&self, file: &crate::app::QueryFileInfo) -> bool {
        file.group_id.is_none()
            && if file.connection_id.is_empty() {
                file.workspace_id.is_some()
            } else {
                self.agent_connection(&file.connection_id).is_ok()
            }
    }

    fn agent_queries(&self, offset: usize) -> Value {
        let items = self
            .query_files
            .iter()
            .filter(|file| self.agent_sees_query(file))
            .map(|file| {
                json!({
                    "id": query_id(&file.path),
                    "name": file.name,
                    "connection_id": file.connection_id,
                    "database": file.database,
                    "schema": file.schema,
                    "workspace_id": file.workspace_id,
                })
            });
        page_of("queries", items, offset)
    }

    fn agent_query_file(&self, id: &str) -> Result<&crate::app::QueryFileInfo, String> {
        self.query_files
            .iter()
            .find(|file| query_id(&file.path) == id && self.agent_sees_query(file))
            .ok_or_else(|| "Unknown query. Call list_queries.".to_string())
    }

    fn agent_read_query(&self, args: args::ReadQuery) -> Answer {
        let file = self.agent_query_file(&args.query_id)?;
        let sql = std::fs::read_to_string(&file.path).map_err(|error| error.to_string())?;
        let offset = args.offset.unwrap_or(0);
        // Line breaks and quotes take two characters once encoded.
        let text: String = sql.chars().skip(offset).take(CONTENT_LIMIT / 2).collect();
        let next = offset + text.chars().count();
        Ok(json!({
            "id": args.query_id,
            "name": file.name,
            "connection_id": file.connection_id,
            "database": file.database,
            "schema": file.schema,
            "sql": text,
            "next_offset": (next < sql.chars().count()).then_some(next),
            "revision": revision(&sql),
        }))
    }

    fn agent_create_query(
        &mut self,
        args: args::CreateQuery,
        cx: &mut Context<'_, Self>,
    ) -> Answer {
        let index = self.agent_connection(&args.connection_id)?;
        check_sql(&args.sql)?;
        let name = args.name.trim().to_string();
        if name.is_empty() || name.chars().count() > 120 {
            return Err("name must have between 1 and 120 characters.".into());
        }
        let database = self.agent_database(index, args.database);
        let schema = args.schema.filter(|schema| !schema.is_empty());
        let workspace_id = self
            .active_workspace()
            .filter(|workspace| workspace.connection_ids.contains(&args.connection_id))
            .map(|workspace| workspace.id.clone());
        let folder = database.clone().unwrap_or_default();
        let path = match &workspace_id {
            Some(id) => self.config.workspace_query_file_path(id, &name),
            None => {
                self.config
                    .query_file_path(&args.connection_id, &folder, schema.as_deref(), &name)
            }
        };
        if path.exists() {
            return Err(
                "A query with this name already exists. Use another name, or read_query \
                        and update_query."
                    .into(),
            );
        }
        let path = self
            .config
            .save_query_file(&SavedQuery {
                name: name.clone(),
                sql: args.sql.clone(),
                connection_id: args.connection_id,
                group_id: None,
                workspace_id,
                database: folder,
                schema: schema.clone(),
            })
            .map_err(|error| error.to_string())?;
        let mut tab = QueryTab::new(self.next_query_id);
        tab.name = Some(name);
        tab.saved_path = Some(path.clone());
        self.push_agent_tab(tab, index, database, schema, &args.sql, cx);
        self.refresh_query_files(cx);
        Ok(json!({"id": query_id(&path), "revision": revision(&args.sql)}))
    }

    fn agent_update_query(
        &mut self,
        args: args::UpdateQuery,
        cx: &mut Context<'_, Self>,
    ) -> Answer {
        check_sql(&args.sql)?;
        let path = self.agent_query_file(&args.query_id)?.path.clone();
        let previous = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        if revision(&previous) != args.revision {
            return Err("The query changed since you read it. Call read_query again.".into());
        }
        let tabs: Vec<usize> = (0..self.queries.len())
            .filter(|index| self.queries[*index].saved_path.as_ref() == Some(&path))
            .collect();
        if tabs.iter().any(|index| self.agent_tab_edited(*index, cx)) {
            return Err(
                "The user has unsaved changes in this query. Ask before replacing it.".into(),
            );
        }
        std::fs::write(&path, &args.sql).map_err(|error| error.to_string())?;
        for index in tabs {
            self.set_agent_tab_text(index, &args.sql, cx);
        }
        self.refresh_query_files(cx);
        Ok(json!({"id": args.query_id, "revision": revision(&args.sql)}))
    }

    fn agent_check_query(&self, args: args::CheckQuery) -> Answer {
        let index = self.agent_connection(&args.connection_id)?;
        check_sql(&args.sql)?;
        let dialect = self.driver_dialect(index);
        let problems = sql_diagnostics::diagnose(
            &args.sql,
            dialect,
            &Default::default(),
            &Default::default(),
            // Nobody is typing: report unfinished statements too.
            0,
        );
        let items = problems.iter().map(|problem| {
            let before = args.sql.get(..problem.range.start).unwrap_or(&args.sql);
            json!({
                "severity": format!("{:?}", problem.severity).to_lowercase(),
                "message": problem.message,
                "line": before.matches('\n').count() + 1,
                "column": before.chars().rev().take_while(|c| *c != '\n').count() + 1,
            })
        });
        let mut value = page_of("problems", items, 0);
        value["needs_approval"] = json!(!runs_without_approval(&args.sql, dialect));
        Ok(value)
    }

    fn agent_run_query(
        &mut self,
        owner: &str,
        args: args::RunQuery,
        cx: &mut Context<'_, Self>,
    ) -> Answer {
        let (index, connection) = self.agent_open_connection(&args.connection_id)?;
        check_sql(&args.sql)?;
        let snapshot = RunSnapshot {
            sql: args.sql,
            connection,
            database: self.agent_database(index, args.database),
            schema: args.schema.filter(|schema| !schema.is_empty()),
            connection_id: args.connection_id,
        };
        let unattended = runs_without_approval(&snapshot.sql, self.driver_dialect(index));
        if !unattended && !self.mcp.approvals.has_room(owner) {
            return Err("Too many statements are already waiting for approval.".into());
        }
        let run_id = self.mcp.runs.add(owner, &snapshot.connection_id);
        if unattended {
            self.start_agent_run(owner, &run_id, snapshot, cx);
        } else {
            self.mcp
                .approvals
                .push(run_id.clone(), owner.to_owned(), snapshot);
            let tx = self.mcp.tx.clone();
            let expired = run_id.clone();
            self.runtime.spawn(async move {
                tokio::time::sleep(APPROVAL_TIMEOUT).await;
                let _ = tx.send(HostRequest {
                    owner: String::new(),
                    scope: None,
                    call: Call::ExpireApproval(expired),
                    answer: oneshot::channel().0,
                });
            });
            cx.notify();
        }
        Ok(json!({"run_id": run_id}))
    }

    /// Run a snapshot in a visible tab, through the same action as the Run button.
    fn start_agent_run(
        &mut self,
        owner: &str,
        run_id: &str,
        snapshot: RunSnapshot,
        cx: &mut Context<'_, Self>,
    ) {
        // Permission, connection and server may all have changed while it waited for approval.
        let index = match self.agent_open_connection(&snapshot.connection_id) {
            Ok((index, connection)) if Arc::ptr_eq(&connection, &snapshot.connection) => index,
            _ => {
                self.mcp.end_run(
                    run_id,
                    "rejected",
                    "The connection changed before this SQL could run.",
                );
                return;
            }
        };
        let reused = self
            .mcp
            .tabs
            .iter()
            .find(|(tab_owner, _)| tab_owner == owner)
            .and_then(|(_, id)| self.queries.iter().position(|tab| tab.id == *id))
            .filter(|tab| {
                self.active_query != Some(*tab)
                    && !self.queries[*tab].running
                    && self.queries[*tab].saved_path.is_none()
                    && !self.agent_tab_edited(*tab, cx)
            });
        let tab = match reused {
            Some(tab) => {
                self.queries[tab].connection_index = Some(index);
                self.queries[tab].database = snapshot.database;
                self.queries[tab].schema = snapshot.schema;
                self.set_agent_tab_text(tab, &snapshot.sql, cx);
                tab
            }
            None => {
                let tab = QueryTab::new(self.next_query_id);
                self.mcp.tabs.retain(|(tab_owner, _)| tab_owner != owner);
                self.mcp.tabs.push((owner.to_owned(), tab.id));
                self.push_agent_tab(
                    tab,
                    index,
                    snapshot.database,
                    snapshot.schema,
                    &snapshot.sql,
                    cx,
                )
            }
        };
        // `run_query` works on the active tab; the user's own view comes back right after.
        let shown = self.active_query.replace(tab);
        self.run_query(RunScope::All, cx);
        self.active_query = shown;
        let tab = &self.queries[tab];
        if tab.running {
            self.mcp.runs.start(run_id, tab.id, tab.run_generation);
            self.mcp.changed.send_replace(());
        } else {
            self.mcp
                .end_run(run_id, "failed", "There is no statement to run.");
        }
    }

    /// Add a tab without taking the user away from what they are doing.
    fn push_agent_tab(
        &mut self,
        mut tab: QueryTab,
        index: usize,
        database: Option<String>,
        schema: Option<String>,
        sql: &str,
        cx: &mut Context<'_, Self>,
    ) -> usize {
        self.next_query_id += 1;
        tab.connection_index = Some(index);
        tab.database = database;
        tab.schema = schema;
        tab.sql = sql.to_owned();
        tab.baseline = sql.to_owned();
        self.queries.push(tab);
        cx.notify();
        self.queries.len() - 1
    }

    fn set_agent_tab_text(&mut self, index: usize, sql: &str, cx: &mut Context<'_, Self>) {
        let tab = &mut self.queries[index];
        tab.sql = sql.to_owned();
        tab.baseline = sql.to_owned();
        tab.caret = 0;
        tab.anchor = 0;
        self.sync_query_editor_text(index, cx);
        cx.notify();
    }

    /// Whether the user changed a tab's text, asking its editor: the tab's copy can lag behind.
    fn agent_tab_edited(&self, index: usize, cx: &Context<'_, Self>) -> bool {
        let tab = &self.queries[index];
        tab.is_dirty()
            || self
                .query_editors
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|editor| {
                    let text = editor.read(cx).live_text(cx);
                    text.replace("\r\n", "\n") != tab.baseline.replace("\r\n", "\n")
                })
    }

    /// Turning a connection's permission off also hides what was already run on it.
    fn agent_run_visible(&self, owner: &str, run_id: &str) -> Result<(), String> {
        self.mcp
            .runs
            .connection_of(owner, run_id)
            .filter(|id| self.agent_connection(id).is_ok())
            .map(|_| ())
            .ok_or_else(unknown_run)
    }

    fn agent_cancel(&mut self, owner: &str, run_id: &str, cx: &mut Context<'_, Self>) -> Answer {
        self.mcp
            .runs
            .connection_of(owner, run_id)
            .ok_or_else(unknown_run)?;
        if self.mcp.runs.awaits_approval(owner, run_id) {
            self.mcp.approvals.take(run_id);
            self.mcp
                .end_run(run_id, "stopped", "Cancelled before it was approved.");
            cx.notify();
        } else if let Some(tab) = self.mcp.runs.running_tab(owner, run_id)
            && let Some(index) = self.queries.iter().position(|query| query.id == tab)
        {
            self.stop_query_at(index, cx);
        }
        self.mcp
            .runs
            .read(owner, run_id, 0, 0, Some(1))
            .map(|value| json!({"run_id": run_id, "status": value["status"]}))
            .ok_or_else(unknown_run)
    }

    /// The user's answer to the statement shown for `run_id`. Closing the dialog rejects it.
    pub(in crate::app) fn answer_agent_approval(
        &mut self,
        run_id: &str,
        approve: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(item) = self.mcp.approvals.take(run_id) else {
            return;
        };
        if approve {
            self.start_agent_run(&item.owner, run_id, item.snapshot, cx);
        } else {
            self.mcp
                .end_run(run_id, "rejected", "The user rejected this SQL.");
        }
        cx.notify();
    }
}

fn unknown_run() -> String {
    "Unknown run: it belongs to another agent, or its tab was closed.".into()
}

fn check_sql(sql: &str) -> Result<(), String> {
    if sql.trim().is_empty() {
        return Err("sql is empty.".into());
    }
    if sql.len() > MAX_SQL_BYTES {
        return Err("sql is too long.".into());
    }
    // These make the SQL shown for approval read differently from what runs.
    let misleading = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    if sql.contains(misleading) {
        return Err("sql has invisible or text-direction characters. Remove them.".into());
    }
    Ok(())
}

/// As many items as fit one answer, starting at `offset`.
fn page_of(key: &str, items: impl Iterator<Item = Value>, offset: usize) -> Value {
    let mut kept = Vec::new();
    let mut used = 0;
    let mut next = None;
    for item in items.skip(offset) {
        used += item.to_string().chars().count() + 1;
        if used > CONTENT_LIMIT && !kept.is_empty() {
            next = Some(offset + kept.len());
            break;
        }
        kept.push(item);
    }
    let mut value = json!({});
    value[key] = Value::Array(kept);
    if let Some(next) = next {
        value["next_offset"] = json!(next);
    }
    value
}

fn describe(table: &str, schema: &rustgrid_core::TableSchema) -> Value {
    let columns = schema.columns.iter().map(|column| {
        let mut data_type = column.data_type.clone();
        if !column.length.is_empty() && column.length != "0" {
            data_type.push_str(&match column.decimals.as_str() {
                "" | "0" => format!("({})", column.length),
                decimals => format!("({},{decimals})", column.length),
            });
        }
        let mut value = json!({
            "name": column.name,
            "type": data_type,
            "nullable": column.nullable,
        });
        if column.primary_key {
            value["primary_key"] = json!(true);
        }
        if !column.default.is_empty() {
            value["default"] = json!(clip(&column.default, 200).0);
        }
        if !column.comment.is_empty() {
            value["comment"] = json!(clip(&column.comment, 300).0);
        }
        value
    });
    let mut value = page_of("columns", columns, 0);
    value["table"] = json!(table);
    // Keys and indexes explain the joins; they are left out when the columns fill the answer.
    let details = json!({"indexes": schema.indexes, "foreign_keys": schema.foreign_keys});
    let length = value.to_string().len() + details.to_string().len();
    if length < RESPONSE_LIMIT {
        value["indexes"] = details["indexes"].clone();
        value["foreign_keys"] = details["foreign_keys"].clone();
    } else {
        value["details_cut"] = json!(true);
    }
    value
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Opaque on purpose: an agent never sees or chooses a path.
fn query_id(path: &Path) -> String {
    format!("q{:016x}", hash(path))
}

fn revision(sql: &str) -> String {
    format!("r{:016x}", hash(sql))
}
