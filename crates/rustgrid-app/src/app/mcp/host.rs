use std::{
    hash::{Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use gpui::Context;
use tokio::sync::{mpsc, oneshot};

pub(crate) struct HostRequest {
    pub tool: String,
    pub arguments: serde_json::Value,
    pub session_id: String,
    pub answer: oneshot::Sender<Result<serde_json::Value, String>>,
}

#[derive(Clone)]
pub(crate) struct HostClient {
    tx: mpsc::UnboundedSender<HostRequest>,
    pub(crate) connected: Arc<AtomicUsize>,
    session: Arc<SessionLease>,
}

struct SessionLease {
    tx: mpsc::UnboundedSender<HostRequest>,
    session_id: String,
}
impl Drop for SessionLease {
    fn drop(&mut self) {
        let (answer, _rx) = oneshot::channel();
        let _ = self.tx.send(HostRequest {
            tool: "__disconnect".into(),
            arguments: serde_json::Value::Null,
            session_id: self.session_id.clone(),
            answer,
        });
    }
}

impl HostClient {
    pub async fn call(
        &self,
        tool: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let (answer, receiver) = oneshot::channel();
        self.tx
            .send(HostRequest {
                tool: tool.to_string(),
                arguments,
                session_id: self.session.session_id.clone(),
                answer,
            })
            .map_err(|_| "RustGrid application MCP host stopped".to_string())?;
        receiver
            .await
            .map_err(|_| "RustGrid application MCP host stopped".to_string())?
    }
}

pub(crate) struct AgentState {
    tx: mpsc::UnboundedSender<HostRequest>,
    rx: Option<mpsc::UnboundedReceiver<HostRequest>>,
    connected: Arc<AtomicUsize>,
    pub(super) results: super::results::ResultStore,
    pub(super) approvals: super::approval::ApprovalQueue,
}

impl Default for AgentState {
    fn default() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: Some(rx),
            connected: Arc::default(),
            results: super::results::ResultStore::default(),
            approvals: super::approval::ApprovalQueue::default(),
        }
    }
}

impl AgentState {
    #[allow(dead_code)]
    pub(super) fn client(&self) -> HostClient {
        HostClient {
            tx: self.tx.clone(),
            connected: self.connected.clone(),
            session: Arc::new(SessionLease {
                tx: self.tx.clone(),
                session_id: uuid::Uuid::new_v4().to_string(),
            }),
        }
    }
    pub fn take_receiver(&mut self) -> Option<mpsc::UnboundedReceiver<HostRequest>> {
        self.rx.take()
    }
    #[allow(dead_code)]
    pub fn count(&self) -> usize {
        self.connected.load(Ordering::Relaxed)
    }
    pub fn approval(&self) -> Option<(String, super::approval::RunSnapshot)> {
        self.approvals
            .current()
            .map(|item| (item.id.clone(), item.snapshot.clone()))
    }
    pub(in crate::app) fn remove_query_results(&mut self, query_id: &str) {
        self.results.remove_query(query_id);
    }
    #[allow(dead_code)]
    pub fn serve_agent<R, W>(&self, runtime: &crate::runtime::Runtime, read: R, write: W)
    where
        R: tokio::io::AsyncRead + Send + Unpin + 'static,
        W: tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        runtime.spawn(super::server::serve_agent(self.client(), read, write));
    }

    pub fn start(&mut self, cx: &mut Context<'_, super::super::AppView>) {
        let Some(mut rx) = self.take_receiver() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Some(request) = rx.recv().await {
                this.update(cx, |app, cx| app.handle_mcp_request(request, cx))
                    .ok();
            }
        })
        .detach();
    }
}

impl super::super::AppView {
    pub(in crate::app) fn mcp_connection_index(&self, id: &str) -> Option<usize> {
        self.connections.iter().position(|node| {
            node.profile.id == id && connection_enabled(node.profile.settings.allow_ai_agents)
        })
    }

    fn handle_mcp_request(&mut self, request: HostRequest, cx: &mut Context<'_, Self>) {
        let HostRequest {
            tool,
            arguments: args,
            session_id,
            answer,
        } = request;
        let string = |key: &str| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        };
        let connection_id = string("connection_id");
        let send = |answer: oneshot::Sender<Result<serde_json::Value, String>>, value| {
            let _ = answer.send(value);
        };
        match tool.as_str() {
            "list_workspaces" => {
                let enabled: Vec<String> = self
                    .connections
                    .iter()
                    .filter(|c| connection_enabled(c.profile.settings.allow_ai_agents))
                    .map(|c| c.profile.id.clone())
                    .collect();
                let workspace = self.active_workspace().map(|workspace| serde_json::json!({"id":workspace.id,"name":workspace.name,"connections":workspace.connection_ids.iter().filter(|id| enabled.contains(id)).collect::<Vec<_>>() }));
                send(
                    answer,
                    Ok(serde_json::json!({"active_workspace":workspace,"connections":enabled})),
                );
            }
            "list_connections" => {
                let items: Vec<_> = self
                    .connections
                    .iter()
                    .filter(|node| connection_enabled(node.profile.settings.allow_ai_agents))
                    .map(|node| serde_json::json!({"id":node.profile.id,"name":node.profile.name}))
                    .collect();
                send(answer, Ok(serde_json::json!({"connections":items})));
            }
            "list_schemas" | "list_tables" | "describe_table" => {
                let Some(index) = connection_id
                    .as_deref()
                    .and_then(|id| self.mcp_connection_index(id))
                else {
                    send(answer, Err("Unknown connection".into()));
                    return;
                };
                let Some(connection) = self.connection_arc(index) else {
                    send(answer, Err("Connection is not open".into()));
                    return;
                };
                let database = string("database")
                    .or_else(|| self.connections[index].profile.database.clone())
                    .unwrap_or_default();
                let schema = string("schema");
                let table = string("table");
                let tool_name = tool.clone();
                drop(self.runtime.spawn(async move {
                    let value = match tool_name.as_str() {
                        "list_schemas" => connection.list_schemas(&database).await.map(|schemas| serde_json::json!({"schemas":schemas})),
                        "list_tables" => connection.list_tables(&database).await.map(|tables| serde_json::json!({"tables":tables})),
                        _ => match table {
                            Some(table) => connection.table_schema(&database, &table).await.map(|definition| serde_json::json!({"table":table,"schema":schema,"definition":definition})),
                            None => return Err("table is required".to_string()),
                        },
                    }.map_err(|error| error.to_string());
                    let _ = answer.send(value);
                    Ok::<(), String>(())
                }));
            }
            "list_queries" => {
                let queries: Vec<_> = self.query_files.iter().filter(|query| {
                    query.connection_id.is_empty() || self.mcp_connection_index(&query.connection_id).is_some()
                }).filter(|query| self.active_workspace().is_none_or(|workspace| query.workspace_id.as_deref() == Some(workspace.id.as_str()) || query.workspace_id.is_none()))
                .map(|query| serde_json::json!({"id":query_id(&query.path),"name":query.name,"connection_id":query.connection_id,"database":query.database,"schema":query.schema})).collect();
                send(answer, Ok(serde_json::json!({"queries":queries})));
            }
            "read_query" => {
                let Some(id) = string("query_id") else {
                    send(answer, Err("query_id is required".into()));
                    return;
                };
                let Some(file) = self
                    .query_files
                    .iter()
                    .find(|file| query_id(&file.path) == id)
                else {
                    send(answer, Err("Unknown query".into()));
                    return;
                };
                if !file.connection_id.is_empty()
                    && self.mcp_connection_index(&file.connection_id).is_none()
                {
                    send(answer, Err("Unknown query".into()));
                    return;
                }
                match std::fs::read_to_string(&file.path) {
                    Ok(sql) => send(
                        answer,
                        Ok(
                            serde_json::json!({"id":id,"name":file.name,"sql":sql,"revision":revision(&sql)}),
                        ),
                    ),
                    Err(error) => send(answer, Err(error.to_string())),
                }
            }
            "create_query" => {
                let Some(connection_id) = connection_id else {
                    send(answer, Err("connection_id is required".into()));
                    return;
                };
                let Some(index) = self.mcp_connection_index(&connection_id) else {
                    send(answer, Err("Unknown connection".into()));
                    return;
                };
                let (Some(name), Some(sql)) = (string("name"), string("sql")) else {
                    send(answer, Err("name and sql are required".into()));
                    return;
                };
                let database = string("database")
                    .or_else(|| self.connections[index].profile.database.clone())
                    .unwrap_or_default();
                let schema = string("schema");
                let saved = rustgrid_core::SavedQuery {
                    name: name.clone(),
                    sql: sql.clone(),
                    connection_id: connection_id.clone(),
                    group_id: None,
                    workspace_id: self
                        .active_workspace()
                        .map(|workspace| workspace.id.clone()),
                    database: database.clone(),
                    schema: schema.clone(),
                };
                match self.config.save_query_file(&saved) {
                    Ok(path) => {
                        self.open_query_with(Some(index), Some(database), schema, cx);
                        if let Some(tab) = self.active_query.and_then(|i| self.queries.get_mut(i)) {
                            tab.sql = sql.clone();
                            tab.baseline = sql.clone();
                            tab.name = Some(name);
                            tab.saved_path = Some(path.clone());
                        }
                        self.refresh_query_files(cx);
                        cx.notify();
                        send(
                            answer,
                            Ok(serde_json::json!({"id":query_id(&path),"revision":revision(&sql)})),
                        );
                    }
                    Err(error) => send(answer, Err(error.to_string())),
                }
            }
            "update_query" => {
                let (Some(id), Some(expected), Some(sql)) =
                    (string("query_id"), string("revision"), string("sql"))
                else {
                    send(
                        answer,
                        Err("query_id, revision and sql are required".into()),
                    );
                    return;
                };
                let Some(file_index) = self
                    .query_files
                    .iter()
                    .position(|file| query_id(&file.path) == id)
                else {
                    send(answer, Err("Unknown query".into()));
                    return;
                };
                let file = &self.query_files[file_index];
                if !file.connection_id.is_empty()
                    && self.mcp_connection_index(&file.connection_id).is_none()
                {
                    send(answer, Err("Unknown query".into()));
                    return;
                }
                let previous = match std::fs::read_to_string(&file.path) {
                    Ok(previous) => previous,
                    Err(error) => {
                        send(answer, Err(error.to_string()));
                        return;
                    }
                };
                if revision(&previous) != expected {
                    send(answer, Err("Query file changed since read_query".into()));
                    return;
                }
                let tab = self
                    .queries
                    .iter()
                    .position(|tab| tab.saved_path.as_ref() == Some(&file.path));
                if tab.is_some_and(|index| self.queries[index].is_dirty()) {
                    send(answer, Err("Query tab has unsaved edits".into()));
                    return;
                }
                let saved = rustgrid_core::SavedQuery {
                    name: file.name.clone(),
                    sql: sql.clone(),
                    connection_id: file.connection_id.clone(),
                    group_id: file.group_id,
                    workspace_id: file.workspace_id.clone(),
                    database: file.database.clone(),
                    schema: file.schema.clone(),
                };
                match self.config.save_query_file(&saved) {
                    Ok(_) => {
                        if let Some(index) = tab {
                            self.queries[index].sql = sql.clone();
                            self.queries[index].baseline = sql.clone();
                        }
                        self.refresh_query_files(cx);
                        cx.notify();
                        send(answer, Ok(serde_json::json!({"revision":revision(&sql)})));
                    }
                    Err(error) => send(answer, Err(error.to_string())),
                }
            }
            "read_result" => {
                let Some(id) = string("result_id") else {
                    send(answer, Err("result_id is required".into()));
                    return;
                };
                let offset = args
                    .get("offset")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as usize;
                let page = args
                    .get("page_size")
                    .and_then(serde_json::Value::as_u64)
                    .map(|v| v as usize);
                let result = self
                    .mcp
                    .results
                    .read(&session_id, &id, offset, page)
                    .ok_or_else(|| "Unknown result".to_string());
                send(answer, result);
            }
            "__disconnect" => {
                self.mcp.results.remove_owner(&session_id);
                self.mcp.approvals.reject_session(&session_id);
                self.opened_dialog = None;
                send(answer, Ok(serde_json::json!({"disconnected":true})));
            }
            "__approval_timeout" => {
                if let Some(id) = string("id") {
                    self.mcp.approvals.reject_id(&id);
                }
                self.opened_dialog = None;
                cx.notify();
                send(answer, Ok(serde_json::json!({"timed_out":true})));
            }
            "run_query" => {
                let Some(connection_id) = connection_id else {
                    send(answer, Err("connection_id is required".into()));
                    return;
                };
                let Some(index) = self.mcp_connection_index(&connection_id) else {
                    send(answer, Err("Unknown connection".into()));
                    return;
                };
                let Some(sql) = string("sql") else {
                    send(answer, Err("sql is required".into()));
                    return;
                };
                let database =
                    string("database").or_else(|| self.connections[index].profile.database.clone());
                let schema = string("schema");
                let dialect = self.driver_dialect(index);
                let timeout_ms = args
                    .get("timeout_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(30_000)
                    .clamp(1, 120_000);
                let snapshot = super::approval::RunSnapshot {
                    sql,
                    connection_index: index,
                    connection_id,
                    database,
                    schema,
                    timeout_ms,
                };
                if rustgrid_core::read_only::sql_is_read_only(&snapshot.sql, dialect) {
                    self.run_agent_snapshot(session_id, snapshot, answer, cx);
                } else {
                    let approval_id = uuid::Uuid::new_v4().to_string();
                    let timeout_tx = self.mcp.tx.clone();
                    let timeout_session = session_id.clone();
                    self.mcp.approvals.push(super::approval::PendingApproval {
                        id: approval_id.clone(),
                        session_id,
                        snapshot,
                        answer,
                    });
                    self.runtime.spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                        let (answer, _rx) = oneshot::channel();
                        let _ = timeout_tx.send(HostRequest {
                            tool: "__approval_timeout".into(),
                            arguments: serde_json::json!({"id":approval_id}),
                            session_id: timeout_session,
                            answer,
                        });
                    });
                    cx.notify();
                }
            }
            "cancel_query" => {
                let Some(id) = string("result_id") else {
                    send(answer, Err("result_id is required".into()));
                    return;
                };
                let query_id = self
                    .mcp
                    .results
                    .query_for(&session_id, &id)
                    .and_then(|id| id.parse::<u64>().ok());
                if let Some(tab) =
                    query_id.and_then(|id| self.queries.iter_mut().find(|tab| tab.id == id))
                {
                    if let Some(cancel) = tab.run_cancel.take() {
                        cancel.store(true, Ordering::Relaxed);
                        send(answer, Ok(serde_json::json!({"cancelled":true})));
                    } else {
                        send(answer, Err("Query is not running".into()));
                    }
                } else {
                    send(answer, Err("Unknown query".into()));
                }
            }
            "check_query" => {
                let Some(sql) = string("sql") else {
                    send(answer, Err("sql is required".into()));
                    return;
                };
                let dialect = if let Some(id) = connection_id.as_deref() {
                    let Some(index) = self.mcp_connection_index(id) else {
                        send(answer, Err("Unknown connection".into()));
                        return;
                    };
                    self.driver_dialect(index)
                } else {
                    Default::default()
                };
                let diagnostics = super::super::sql_diagnostics::diagnose(
                    &sql,
                    dialect,
                    &Default::default(),
                    &Default::default(),
                    sql.len(),
                );
                send(
                    answer,
                    Ok(
                        serde_json::json!({"diagnostics":diagnostics.iter().map(|diagnostic| serde_json::json!({"severity":format!("{:?}",diagnostic.severity),"message":diagnostic.message,"start":diagnostic.range.start,"end":diagnostic.range.end})).collect::<Vec<_>>()}),
                    ),
                );
            }
            _ => send(answer, Err(format!("Tool {tool} is not available yet"))),
        }
    }

    fn run_agent_snapshot(
        &mut self,
        session_id: String,
        snapshot: super::approval::RunSnapshot,
        answer: oneshot::Sender<Result<serde_json::Value, String>>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(index) = self.mcp_connection_index(&snapshot.connection_id) else {
            let _ = answer.send(Err("Unknown connection".into()));
            return;
        };
        if index != snapshot.connection_index {
            let _ = answer.send(Err("Connection changed while awaiting approval".into()));
            return;
        }
        let Some(connection) = self.connection_arc(index) else {
            let _ = answer.send(Err("Connection is not open".into()));
            return;
        };
        self.open_query_with(
            Some(index),
            snapshot.database.clone(),
            snapshot.schema.clone(),
            cx,
        );
        let tab_index = self
            .active_query
            .expect("open_query_with activates its new tab");
        if let Some(tab) = self.queries.get_mut(tab_index) {
            tab.sql = snapshot.sql.clone();
            tab.baseline = snapshot.sql.clone();
            tab.running = true;
            tab.run_generation = tab.run_generation.wrapping_add(1);
            tab.run_cancel = Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
        }
        cx.notify();
        let database = snapshot.database.clone();
        let schema = snapshot.schema.clone();
        let sql = snapshot.sql.clone();
        let saved_sql = sql.clone();
        let runtime = self.runtime.clone();
        let tx = self.mcp.tx.clone();
        let session = session_id.clone();
        let tab_id = self.queries[tab_index].id;
        cx.spawn(async move |this,cx| {
            let timeout=std::time::Duration::from_millis(snapshot.timeout_ms);
            let result=runtime.spawn(async move {
                tokio::time::timeout(timeout,async {
                    let mut opened=connection.script_session_for(database.as_deref(),schema.as_deref()).await?;
                    let results=if let Some(session)=opened.as_mut() { session.execute_many(&sql).await } else { Err(rustgrid_core::Error::other(std::io::Error::other("This connection does not support query sessions"))) };
                    drop(opened);
                    results
                }).await.map_err(|_|rustgrid_core::Error::other(std::io::Error::other("Query timed out")))?
            }).await.map_err(|error| error.to_string()).and_then(|r|r.map_err(|e|e.to_string()));
            let _=this.update(cx,|app,cx| {
                match result {
                    Ok(results) => {
                        let result_ids: Vec<String> = results.iter().cloned().map(|result|app.mcp.results.insert(&session,&tab_id.to_string(),result)).collect();
                        let result_id=result_ids.first().cloned();
                        if let Some(tab)=app.queries.iter_mut().find(|tab|tab.id==tab_id) { tab.running=false; tab.run_cancel=None; tab.results.clear(); tab.result_error=None; }
                        let (tx_answer,_rx)=oneshot::channel();
                        let _=tx.send(HostRequest{tool:"__run_complete".into(),arguments:serde_json::json!({"result_ids":result_ids,"query_id":tab_id}),session_id:session.clone(),answer:tx_answer});
                        let _=answer.send(Ok(serde_json::json!({"result_id":result_id,"result_ids":result_ids,"query_id":tab_id,"result_count":results.len()})));
                    }
                    Err(error)=>{
                        if let Some(tab)=app.queries.iter_mut().find(|tab|tab.id==tab_id) {
                            tab.running=false;
                            tab.run_cancel=None;
                            tab.result_error=Some(error.clone());
                            tab.last_sql=saved_sql.clone();
                        }
                        let _=answer.send(Err(error));
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(in crate::app) fn answer_mcp_approval(
        &mut self,
        approve: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(item) = self.mcp.approvals.take() else {
            return;
        };
        if approve {
            self.run_agent_snapshot(item.session_id, item.snapshot, item.answer, cx);
        } else {
            let _ = item.answer.send(Err("Approval rejected by user".into()));
        }
        self.opened_dialog = None;
        cx.notify();
    }
    pub(in crate::app) fn reject_mcp_approval(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        self.mcp.approvals.reject_id(id);
        self.opened_dialog = None;
        cx.notify();
    }
}

pub(super) fn connection_enabled(allow_ai_agents: bool) -> bool {
    allow_ai_agents
}

fn query_id(path: &std::path::Path) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    format!("q-{:016x}", hasher.finish())
}

fn revision(sql: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    sql.hash(&mut hasher);
    format!("r-{:016x}", hasher.finish())
}
