//! A real MCP client against a real `AppView` with a SQLite file.

use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use gpui::{AppContext, Entity, TestAppContext};
use rmcp::{
    RoleClient, ServiceExt,
    model::CallToolRequestParams,
    service::{Peer, RunningService},
    transport::async_rw::AsyncRwTransport,
};
use rustgrid_config::ConfigStore;
use rustgrid_core::{ConnectionConfig, ConnectionProfile, Driver, DriverId, DriverRegistry};
use rustgrid_sqlite::SqliteDriver;
use serde_json::{Value, json};

use crate::{
    app::AppView,
    runtime::Runtime,
    session::{ConnectionNode, ConnectionStatus, Loadable},
};

struct Fixture {
    app: Entity<AppView>,
    runtime: Arc<Runtime>,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn profile(id: &str, file: &std::path::Path, allowed: bool) -> ConnectionProfile {
    let mut profile = ConnectionProfile {
        id: id.to_string(),
        name: format!("name-{id}"),
        driver: DriverId::new("sqlite"),
        host: String::new(),
        port: 0,
        username: String::new(),
        database: Some(file.to_string_lossy().into_owned()),
        options: Default::default(),
        settings: Default::default(),
    };
    profile.settings.allow_ai_agents = allowed;
    profile
}

/// An application with one connection agents may use (`open`) and one they may not (`hidden`).
fn fixture(cx: &mut TestAppContext) -> Fixture {
    cx.executor().allow_parking();
    let dir = std::env::temp_dir().join(format!(
        "rustgrid-mcp-{}-{}",
        std::process::id(),
        crate::form::now_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("data.db");
    std::fs::File::create(&file).unwrap();
    let runtime = Arc::new(Runtime::new());
    let mut registry = DriverRegistry::new();
    registry.register(Arc::new(SqliteDriver::new()));
    let config = Arc::new(ConfigStore::with_root(dir.join("config")));
    let app = cx.update(|cx| {
        gpui_kit::init(cx);
        let runtime = runtime.clone();
        cx.new(|cx| AppView::new(Arc::new(registry), config, runtime, cx))
    });
    for (id, allowed) in [("open", true), ("hidden", false)] {
        let profile = profile(id, &file, allowed);
        let connection: Arc<dyn rustgrid_core::Connection> = {
            let config = ConnectionConfig {
                driver: profile.driver.clone(),
                host: String::new(),
                port: 0,
                username: String::new(),
                password: None,
                database: profile.database.clone(),
                options: Default::default(),
                settings: Default::default(),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            runtime.spawn(async move {
                let connection = SqliteDriver::new().connect(&config).await.unwrap();
                connection
                    .execute_query_many(
                        None,
                        "CREATE TABLE IF NOT EXISTS t (id INTEGER PRIMARY KEY, note TEXT)",
                    )
                    .await
                    .unwrap();
                tx.send(connection).unwrap();
            });
            rx.recv().unwrap().into()
        };
        app.update(cx, |app, _| {
            app.connections.push(ConnectionNode {
                profile,
                password: None,
                password_saved: false,
                status: ConnectionStatus::Connected(connection),
                databases: Loadable::Idle,
                expanded: false,
            });
        });
    }
    app.update(cx, |app, cx| app.mcp.start(cx));
    Fixture { app, runtime, dir }
}

struct Agent(RunningService<RoleClient, ()>);

impl Fixture {
    fn wait<T: Send + 'static>(
        &self,
        cx: &mut TestAppContext,
        future: impl Future<Output = T> + Send + 'static,
    ) -> T {
        let task = self.runtime.spawn(future);
        self.until(cx, |_| task.is_finished());
        futures_util::FutureExt::now_or_never(task)
            .unwrap()
            .unwrap()
    }

    fn until(&self, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
        let started = std::time::Instant::now();
        while !done(cx) {
            assert!(started.elapsed() < Duration::from_secs(20), "timed out");
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn agent(&self, cx: &mut TestAppContext) -> Agent {
        let (theirs, ours) = tokio::io::duplex(1024 * 1024);
        let (read, write) = tokio::io::split(theirs);
        let handle = self.app.update(cx, |app, _| app.mcp.handle());
        self.runtime
            .spawn(async move { handle.serve_agent(None, read, write) });
        let (read, write) = tokio::io::split(ours);
        Agent(self.wait(cx, async move {
            ().serve(AsyncRwTransport::<RoleClient, _, _>::new(read, write))
                .await
                .unwrap()
        }))
    }

    fn call(&self, cx: &mut TestAppContext, agent: &Agent, tool: &str, args: Value) -> Value {
        let peer = agent.0.peer().clone();
        let tool = tool.to_string();
        self.wait(cx, async move { request(peer, tool, args).await })
    }

    fn approval(&self, cx: &mut TestAppContext) -> Option<(String, String)> {
        self.app.update(cx, |app, _| {
            app.mcp
                .approval()
                .map(|item| (item.run_id.clone(), item.snapshot.sql.clone()))
        })
    }

    /// Ask for SQL that needs approval and return its run id.
    fn ask(&self, cx: &mut TestAppContext, agent: &Agent, sql: &str) -> String {
        let value = self.call(
            cx,
            agent,
            "run_query",
            json!({"connection_id": "open", "sql": sql, "wait_seconds": 0}),
        );
        assert_eq!(value["status"], "awaiting_approval", "{value}");
        value["run_id"].as_str().unwrap().to_string()
    }

    fn answer(&self, cx: &mut TestAppContext, run_id: &str, approve: bool) {
        self.app
            .update(cx, |app, cx| app.answer_agent_approval(run_id, approve, cx));
    }

    fn rows(&self, cx: &mut TestAppContext, agent: &Agent) -> Value {
        self.call(
            cx,
            agent,
            "run_query",
            json!({"connection_id": "open", "sql": "SELECT id, note FROM t ORDER BY id"}),
        )["result"]["rows"]
            .clone()
    }
}

/// The tool's JSON answer, or `{"error": text}`.
async fn request(peer: Peer<RoleClient>, tool: String, args: Value) -> Value {
    let Value::Object(args) = args else { panic!() };
    let result = peer
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await
        .unwrap();
    let text = result.content[0].as_text().unwrap().text.clone();
    if result.is_error.unwrap_or(false) {
        json!({ "error": text })
    } else {
        serde_json::from_str(&text).unwrap()
    }
}

#[gpui_kit::test]
fn a_connection_that_is_not_enabled_does_not_exist_for_agents(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let peer = agent.0.peer().clone();
    let tools = fixture.wait(cx, async move { peer.list_all_tools().await.unwrap() });
    assert_eq!(tools.len(), 13);

    let listed = fixture.call(cx, &agent, "list_connections", json!({}));
    assert_eq!(listed["connections"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains("hidden"));
    // Nor is its file path given away.
    assert!(!listed.to_string().contains("data.db"), "{listed}");
    for (tool, args) in [
        ("list_tables", json!({"database": "main"})),
        ("describe_table", json!({"database": "main", "table": "t"})),
        ("run_query", json!({"sql": "SELECT 1"})),
        ("check_query", json!({"sql": "SELECT 1"})),
        ("create_query", json!({"name": "x", "sql": "SELECT 1"})),
    ] {
        let mut hidden = args.clone();
        hidden["connection_id"] = json!("hidden");
        let mut missing = args;
        missing["connection_id"] = json!("missing");
        let hidden = fixture.call(cx, &agent, tool, hidden);
        assert!(hidden["error"].is_string(), "{tool}: {hidden}");
        assert_eq!(hidden, fixture.call(cx, &agent, tool, missing));
    }
}

#[gpui_kit::test]
fn a_read_runs_at_once_in_a_tab_that_does_not_take_over(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let run = |cx: &mut TestAppContext, sql: &str| {
        fixture.call(
            cx,
            &agent,
            "run_query",
            json!({"connection_id": "open", "sql": sql}),
        )
    };
    let value = run(cx, "SELECT 1 AS a; SELECT 'x' AS b");
    assert_eq!(value["status"], "finished", "{value}");
    assert_eq!(value["result_count"], 2);
    assert_eq!(value["result"]["rows"], json!([[1]]));
    let second = fixture.call(
        cx,
        &agent,
        "read_result",
        json!({"run_id": value["run_id"], "result_index": 1}),
    );
    assert_eq!(second["result"]["rows"], json!([["x"]]));
    fixture.app.update(cx, |app, _| {
        assert_eq!(app.queries.len(), 1);
        assert_eq!(app.active_query, None);
        assert_eq!(app.queries[0].result_grids.len(), 2);
    });

    let failed = run(cx, "SELECT * FROM missing");
    assert!(failed["result"]["error"].is_string(), "{failed}");
    let other = fixture.agent(cx);
    let foreign = fixture.call(
        cx,
        &other,
        "read_result",
        json!({"run_id": value["run_id"]}),
    );
    assert!(foreign["error"].is_string());
    fixture.app.update(cx, |app, _| {
        assert_eq!(app.queries.len(), 1, "the agent's tab is reused");
        assert_eq!(app.mcp.count(), 2);
    });
}

#[gpui_kit::test]
fn a_write_runs_only_when_approved_and_exactly_as_shown(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let first = fixture.ask(cx, &agent, "INSERT INTO t VALUES (1, 'uno')");
    let second = fixture.ask(cx, &agent, "INSERT INTO t VALUES (2, 'dos')");
    assert_eq!(
        fixture.approval(cx),
        Some((first.clone(), "INSERT INTO t VALUES (1, 'uno')".into()))
    );
    // An answer applies to the statement shown for it, wherever the queue is.
    fixture.answer(cx, &second, false);
    let rejected = fixture.call(cx, &agent, "read_result", json!({"run_id": second}));
    assert_eq!(rejected["status"], "rejected");
    assert_eq!(fixture.rows(cx, &agent), json!([]));

    fixture.answer(cx, &first, true);
    // A second click, or the dialog closing after it, changes nothing.
    fixture.answer(cx, &first, false);
    let done = fixture.call(cx, &agent, "read_result", json!({"run_id": first}));
    assert_eq!(done["status"], "finished", "{done}");
    assert_eq!(done["result"]["rows_affected"], 1);
    assert_eq!(fixture.rows(cx, &agent), json!([[1, "uno"]]));
    assert_eq!(fixture.approval(cx), None);
}

#[gpui_kit::test]
fn an_approval_is_void_after_the_permission_or_connection_changes(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let run = fixture.ask(cx, &agent, "INSERT INTO t VALUES (1, 'x')");
    // Reconnected: the same profile, another connection.
    fixture.app.update(cx, |app, _| {
        let ConnectionStatus::Connected(other) = &app.connections[1].status else {
            panic!()
        };
        app.connections[0].status = ConnectionStatus::Connected(other.clone());
    });
    fixture.answer(cx, &run, true);
    let value = fixture.call(cx, &agent, "read_result", json!({"run_id": run}));
    assert_eq!(value["status"], "rejected");

    let run = fixture.ask(cx, &agent, "INSERT INTO t VALUES (2, 'x')");
    fixture.app.update(cx, |app, _| {
        app.connections[0].profile.settings.allow_ai_agents = false
    });
    fixture.answer(cx, &run, true);
    let value = fixture.call(cx, &agent, "read_result", json!({"run_id": run}));
    assert!(value["error"].is_string(), "{value}");
    fixture.app.update(cx, |app, _| {
        app.connections[0].profile.settings.allow_ai_agents = true
    });
    assert_eq!(fixture.rows(cx, &agent), json!([]));
}

#[gpui_kit::test]
fn a_pending_statement_ends_with_its_time_its_cancel_or_its_agent(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let expired = fixture.ask(cx, &agent, "DELETE FROM t");
    let id = expired.clone();
    fixture.app.update(cx, |app, cx| {
        app.handle_agent_call(
            String::new(),
            super::host::Call::ExpireApproval(id),
            tokio::sync::oneshot::channel().0,
            cx,
        )
    });
    let value = fixture.call(cx, &agent, "read_result", json!({"run_id": expired}));
    assert_eq!(value["status"], "rejected");

    let cancelled = fixture.ask(cx, &agent, "DELETE FROM t");
    let value = fixture.call(cx, &agent, "cancel_query", json!({"run_id": cancelled}));
    assert_eq!(value["status"], "stopped");
    assert_eq!(fixture.approval(cx), None);

    for _ in 0..5 {
        fixture.ask(cx, &agent, "DELETE FROM t");
    }
    let refused = fixture.call(
        cx,
        &agent,
        "run_query",
        json!({"connection_id": "open", "sql": "DELETE FROM t"}),
    );
    assert!(refused["error"].is_string());
    drop(agent);
    fixture.until(cx, |cx| fixture.approval(cx).is_none());
    fixture
        .app
        .update(cx, |app, _| assert_eq!(app.mcp.count(), 0));
}

#[gpui_kit::test]
fn a_waiting_agent_hears_of_the_approval(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let peer = agent.0.peer().clone();
    let args = json!({"connection_id": "open", "sql": "INSERT INTO t VALUES (1, 'x')"});
    let waiting = fixture
        .runtime
        .spawn(request(peer, "run_query".into(), args));
    fixture.until(cx, |cx| fixture.approval(cx).is_some());
    let (id, _) = fixture.approval(cx).unwrap();
    fixture.answer(cx, &id, true);
    let value = fixture.wait(cx, async move { waiting.await.unwrap() });
    assert_eq!(value["status"], "finished", "{value}");
}

#[gpui_kit::test]
fn queries_are_never_overwritten_behind_the_user(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let create = json!({"connection_id": "open", "name": "mes", "sql": "SELECT 1"});
    let created = fixture.call(cx, &agent, "create_query", create.clone());
    let id = created["id"].clone();
    assert!(id.is_string(), "{created}");
    let again = fixture.call(cx, &agent, "create_query", create);
    assert!(again["error"].is_string());
    let listed = fixture.call(cx, &agent, "list_queries", json!({}));
    assert_eq!(listed["queries"][0]["id"], id);
    let read = fixture.call(cx, &agent, "read_query", json!({"query_id": id}));
    assert_eq!(read["sql"], "SELECT 1");

    let update =
        |revision: &Value, sql: &str| json!({"query_id": id, "revision": revision, "sql": sql});
    let updated = fixture.call(
        cx,
        &agent,
        "update_query",
        update(&read["revision"], "SELECT 2"),
    );
    assert!(updated["revision"].is_string(), "{updated}");
    fixture
        .app
        .update(cx, |app, _| assert_eq!(app.queries[0].sql, "SELECT 2"));
    let stale = fixture.call(
        cx,
        &agent,
        "update_query",
        update(&read["revision"], "SELECT 3"),
    );
    assert!(stale["error"].is_string());
    fixture
        .app
        .update(cx, |app, _| app.queries[0].sql = "SELECT mine".into());
    let dirty = fixture.call(
        cx,
        &agent,
        "update_query",
        update(&updated["revision"], "SELECT 4"),
    );
    assert!(dirty["error"].is_string());
    let kept = fixture.call(cx, &agent, "read_query", json!({"query_id": id}));
    assert_eq!(kept["sql"], "SELECT 2");
}

#[gpui_kit::test]
fn the_structure_is_listed_and_described(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let agent = fixture.agent(cx);
    let at = json!({"connection_id": "open", "database": "main"});
    let tables = fixture.call(cx, &agent, "list_tables", at.clone());
    assert_eq!(tables["tables"][0]["name"], "t", "{tables}");
    let mut table = at;
    table["table"] = json!("t");
    let described = fixture.call(cx, &agent, "describe_table", table);
    assert_eq!(described["columns"][1]["name"], "note", "{described}");
    let checked = fixture.call(
        cx,
        &agent,
        "check_query",
        json!({"connection_id": "open", "sql": "SELECT 1;\nDELETE FROM t WHERE"}),
    );
    assert_eq!(checked["problems"][0]["line"], 2, "{checked}");
    assert_eq!(checked["needs_approval"], true);
}

#[gpui_kit::test]
fn two_real_agents_share_the_ssh_multiplexer_and_disconnect_independently(cx: &mut TestAppContext) {
    let fixture = fixture(cx);
    let (wire_app, wire_peer) = tokio::io::duplex(2 * 1024 * 1024);
    let (app_read, app_write) = tokio::io::split(wire_app);
    let (mut peer_read, mut peer_write) = tokio::io::split(wire_peer);
    let app_agent = fixture.app.update(cx, |app, _| app.mcp.handle());
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let mux = fixture.runtime.spawn(async move {
        super::bridge::run_multiplexer(
            app_read,
            app_write,
            |_| (),
            &mut cancel_rx,
            &super::bridge::BridgeKey::from(&remote_host()),
            app_agent,
        )
        .await
    });
    let mut routes = std::collections::HashMap::new();
    let mut route_receivers = Vec::new();
    for id in [1_u32, 2] {
        let (tx, rx) = mpsc::channel::<Vec<u8>>(16);
        routes.insert(id, tx);
        route_receivers.push((id, rx));
    }
    let (out_tx, mut out_rx) = mpsc::channel::<rustgrid_remote::bridge::Frame>(16);
    let dispatcher = fixture.runtime.spawn(async move {
        let receive = async {
            while let Some(frame) = rustgrid_remote::bridge::read_frame(&mut peer_read)
                .await
                .unwrap()
            {
                if frame.payload.is_empty() {
                    routes.remove(&frame.client_id);
                } else if let Some(route) = routes.get(&frame.client_id) {
                    let _ = route.send(frame.payload).await;
                }
            }
        };
        let send = async {
            while let Some(frame) = out_rx.recv().await {
                rustgrid_remote::bridge::write_frame(&mut peer_write, &frame)
                    .await
                    .unwrap();
            }
        };
        tokio::join!(receive, send);
    });
    let mut agents = Vec::new();
    for (id, mut incoming) in route_receivers {
        let out = out_tx.clone();
        let (agent_io, relay_io) = tokio::io::duplex(1024 * 1024);
        let (relay_read, mut relay_write) = tokio::io::split(relay_io);
        fixture.runtime.spawn(async move {
            let receive = async {
                while let Some(payload) = incoming.recv().await {
                    relay_write.write_all(&payload).await?;
                    relay_write.write_all(b"\n").await?;
                    relay_write.flush().await?;
                }
                Ok::<_, std::io::Error>(())
            };
            let send = async {
                let mut lines = BufReader::new(relay_read).lines();
                while let Some(line) = lines.next_line().await? {
                    out.send(rustgrid_remote::bridge::Frame {
                        client_id: id,
                        payload: line.into_bytes(),
                    })
                    .await
                    .map_err(|_| std::io::Error::other("test mux closed"))?;
                }
                Ok::<_, std::io::Error>(())
            };
            tokio::select! { _ = receive => {}, _ = send => {} }
            // The real bridge reports whoever leaves.
            let left = rustgrid_remote::bridge::Frame {
                client_id: id,
                payload: Vec::new(),
            };
            let _ = out.send(left).await;
        });
        let (agent_read, agent_write) = tokio::io::split(agent_io);
        let agent = fixture.wait(cx, async move {
            ().serve(AsyncRwTransport::<RoleClient, _, _>::new(
                agent_read,
                agent_write,
            ))
            .await
            .unwrap()
        });
        agents.push(Agent(agent));
    }
    for agent in &agents {
        let peer = agent.0.peer().clone();
        assert!(
            fixture.wait(cx, async move {
                request(peer, "list_workspaces".into(), json!({})).await
            })["workspaces"]
                .is_array()
        );
    }
    drop(agents.remove(0));
    let peer = agents[0].0.peer().clone();
    assert!(
        fixture.wait(cx, async move {
            request(peer, "list_workspaces".into(), json!({})).await
        })["workspaces"]
            .is_array()
    );
    // Agents only reach connections of the host they run on.
    let peer = agents[0].0.peer().clone();
    let none = fixture.wait(
        cx,
        request(peer.clone(), "list_connections".into(), json!({})),
    );
    assert_eq!(none["connections"], json!([]));
    fixture.app.update(cx, |app, _| {
        app.connections[0].profile.settings.remote = remote_host();
    });
    let one = fixture.wait(
        cx,
        request(peer.clone(), "list_connections".into(), json!({})),
    );
    assert_eq!(one["connections"][0]["id"], "open");

    // Large answers and requests at the same time arrive whole and in one piece.
    let calls: Vec<_> = (0..40)
        .map(|index| {
            let sql = format!("SELECT '{}' AS a", format!("{index}").repeat(9_000));
            let args = json!({"connection_id": "open", "sql": sql});
            fixture
                .runtime
                .spawn(request(peer.clone(), "check_query".into(), args))
        })
        .collect();
    for call in calls {
        let value = fixture.wait(cx, async move { call.await.unwrap() });
        assert_eq!(value["needs_approval"], false, "{value}");
    }

    fixture.until(cx, |cx| {
        fixture.app.update(cx, |app, _| app.mcp.count() == 1)
    });
    let _ = cancel_tx.send(());
    let ended = fixture.wait(cx, async move { mux.await.unwrap() });
    assert_eq!(ended, super::bridge::Exit::Cancelled);
    fixture.until(cx, |cx| {
        fixture.app.update(cx, |app, _| app.mcp.count() == 0)
    });
    dispatcher.abort();
}

fn remote_host() -> rustgrid_core::RemoteOptions {
    rustgrid_core::RemoteOptions {
        enabled: true,
        host: "test".into(),
        ..Default::default()
    }
}

/// The whole path through a real `ssh`: RustGrid starts the bridge on `RUSTGRID_SSH_HOST` (an alias
/// that needs no password) and an agent there runs `~/.rustgrid_server/rustgrid-mcp mcp`.
/// `RUSTGRID_SSH_SERVER` is a `rustgrid-server` already on the host.
#[gpui_kit::test]
#[ignore = "needs an SSH host"]
fn an_agent_on_an_ssh_host_reaches_the_application(cx: &mut TestAppContext) {
    let (Ok(host), Ok(server)) = (
        std::env::var("RUSTGRID_SSH_HOST"),
        std::env::var("RUSTGRID_SSH_SERVER"),
    ) else {
        return;
    };
    let fixture = fixture(cx);
    let ready = |fixture: &Fixture, cx: &mut TestAppContext| {
        fixture.until(cx, |cx| {
            fixture.app.update(cx, |app, _| {
                let infos = app.mcp.bridge_infos();
                assert!(
                    infos
                        .iter()
                        .all(|info| info.phase != super::bridge::BridgePhase::Failed),
                    "{infos:?}"
                );
                infos
                    .iter()
                    .any(|info| info.phase == super::bridge::BridgePhase::Ready)
            })
        });
    };
    fixture.app.update(cx, |app, _| {
        app.connections[0].profile.settings.remote = rustgrid_core::RemoteOptions {
            enabled: true,
            host: host.clone(),
            server_path: server,
            ..Default::default()
        };
        app.reconcile_mcp_bridges();
    });
    ready(&fixture, cx);
    let mut child = fixture.wait(cx, async move {
        tokio::process::Command::new("ssh")
            .args([host.as_str(), "~/.rustgrid_server/rustgrid-mcp mcp"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    });
    let (read, write) = (child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let agent = Agent(fixture.wait(cx, async move {
        ().serve(AsyncRwTransport::<RoleClient, _, _>::new(read, write))
            .await
            .unwrap()
    }));
    assert_eq!(fixture.rows(cx, &agent), json!([]));
    let run = fixture.ask(cx, &agent, "INSERT INTO t VALUES (1, 'ñandú')");
    fixture.answer(cx, &run, true);
    fixture.call(cx, &agent, "read_result", json!({"run_id": run}));
    assert_eq!(fixture.rows(cx, &agent), json!([[1, "ñandú"]]));

    // Withdrawing the permission closes the bridge and disconnects the agent.
    fixture.app.update(cx, |app, _| {
        assert_eq!(app.mcp.count(), 1);
        app.connections[0].profile.settings.allow_ai_agents = false;
        app.reconcile_mcp_bridges();
        assert!(app.mcp.bridge_infos().is_empty());
    });
    fixture.until(cx, |cx| {
        fixture.app.update(cx, |app, _| app.mcp.count() == 0)
    });
}
