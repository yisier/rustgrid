//! One framed SSH bridge per distinct remote target, reconciled on connection lifecycle changes.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::Context;
use rustgrid_core::{ConnectionOptions, RemoteOptions};
use rustgrid_remote::bridge::{Frame, read_frame, write_frame};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
    task::JoinSet,
};

use super::host::{AgentHandle, AgentState};
use crate::{app::AppView, runtime::Runtime, session::ConnectionStatus};

const AGENT_STREAM_BYTES: usize = 256 * 1024;
const AGENT_QUEUE: usize = 32;
const BRIDGE_QUEUE: usize = 128;

/// One account on one host. It has a single agent socket, so how it is reached (key, program) does
/// not matter.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct BridgeKey {
    pub(super) host: String,
    pub(super) port: Option<u16>,
    pub(super) username: String,
}

impl BridgeKey {
    pub(super) fn from(options: &RemoteOptions) -> Self {
        Self {
            host: options.host.clone(),
            port: options.port,
            username: options.username.clone(),
        }
    }

    pub(super) fn label(&self) -> String {
        let user = if self.username.is_empty() {
            String::new()
        } else {
            format!("{}@", self.username)
        };
        let port = self.port.map(|port| format!(":{port}")).unwrap_or_default();
        format!("{user}{}{port}", self.host)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum BridgePhase {
    Off,
    Connecting,
    Ready,
    Failed,
}

#[derive(Clone, Debug)]
pub(super) struct BridgeInfo {
    pub key: BridgeKey,
    pub phase: BridgePhase,
    pub error: Option<String>,
    pub agents: usize,
}

struct BridgeEntry {
    options: RemoteOptions,
    phase: BridgePhase,
    error: Option<String>,
    agents: usize,
    generation: u64,
    cancel: Option<oneshot::Sender<()>>,
    suppressed: bool,
}

pub(super) struct Event {
    key: BridgeKey,
    generation: u64,
    phase: BridgePhase,
    error: Option<String>,
    agents: usize,
}

#[derive(Default)]
pub(super) struct BridgeManager {
    entries: HashMap<BridgeKey, BridgeEntry>,
    event_tx: Option<mpsc::UnboundedSender<Event>>,
    event_rx: Option<mpsc::UnboundedReceiver<Event>>,
    next_generation: u64,
    pub panel_open: bool,
}

impl BridgeManager {
    fn channel(&mut self) -> mpsc::UnboundedSender<Event> {
        if let Some(tx) = &self.event_tx {
            return tx.clone();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        self.event_tx = Some(tx.clone());
        self.event_rx = Some(rx);
        tx
    }

    pub fn start(&mut self, cx: &mut Context<'_, AppView>) {
        let _ = self.channel();
        let Some(mut events) = self.event_rx.take() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let _ = this.update(cx, |view, cx| {
                    if let Some(entry) = view.mcp.bridges.entries.get_mut(&event.key)
                        && entry.generation == event.generation
                    {
                        entry.phase = event.phase;
                        entry.error = event.error;
                        entry.agents = event.agents;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn reconcile(
        &mut self,
        connections: &[(ConnectionOptions, bool)],
        runtime: &Runtime,
        handler: AgentHandle,
    ) {
        let chosen = targets(connections.iter().map(|(settings, open)| (settings, *open)));
        self.entries.retain(|key, entry| {
            if chosen.contains_key(key) {
                true
            } else {
                if let Some(cancel) = entry.cancel.take() {
                    let _ = cancel.send(());
                }
                false
            }
        });
        for (key, options) in chosen {
            match self.entries.get_mut(&key) {
                Some(entry) => entry.options = options.clone(),
                None => {
                    self.entries.insert(
                        key.clone(),
                        BridgeEntry {
                            options: options.clone(),
                            phase: BridgePhase::Off,
                            error: None,
                            agents: 0,
                            generation: 0,
                            cancel: None,
                            suppressed: false,
                        },
                    );
                }
            }
            if self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.cancel.is_none() && !entry.suppressed)
            {
                self.launch(key, options, runtime, handler.clone());
            }
        }
    }

    pub fn retry(&mut self, key: &BridgeKey, runtime: &Runtime, handler: AgentHandle) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.suppressed = false;
            if let Some(cancel) = entry.cancel.take() {
                let _ = cancel.send(());
            }
            let options = entry.options.clone();
            self.launch(key.clone(), options, runtime, handler);
        }
    }

    pub fn disconnect(&mut self, key: &BridgeKey) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.suppressed = true;
            if let Some(cancel) = entry.cancel.take() {
                let _ = cancel.send(());
            }
            entry.phase = BridgePhase::Off;
            entry.error = None;
            entry.agents = 0;
        }
    }

    pub fn infos(&self) -> Vec<BridgeInfo> {
        let mut result: Vec<_> = self
            .entries
            .iter()
            .map(|(key, entry)| BridgeInfo {
                key: key.clone(),
                phase: entry.phase.clone(),
                error: entry.error.clone(),
                agents: entry.agents,
            })
            .collect();
        result.sort_by_key(|info| info.key.label());
        result
    }

    fn launch(
        &mut self,
        key: BridgeKey,
        options: RemoteOptions,
        runtime: &Runtime,
        handler: AgentHandle,
    ) {
        let event_tx = self.channel();
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        let (cancel_tx, cancel_rx) = oneshot::channel();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.generation = generation;
            entry.phase = BridgePhase::Connecting;
            entry.error = None;
            entry.cancel = Some(cancel_tx);
        }
        runtime.spawn(run_bridge(
            key, options, generation, cancel_rx, event_tx, handler,
        ));
    }
}

impl AgentState {
    pub(super) fn reconcile_bridges(
        &mut self,
        connections: &[(ConnectionOptions, bool)],
        runtime: &Runtime,
    ) {
        self.bridges.reconcile(connections, runtime, self.handle());
    }
    pub(super) fn bridge_infos(&self) -> Vec<BridgeInfo> {
        self.bridges.infos()
    }
    pub(super) fn retry_bridge(&mut self, key: &BridgeKey, runtime: &Runtime) {
        self.bridges.retry(key, runtime, self.handle());
    }
    pub(super) fn disconnect_bridge(&mut self, key: &BridgeKey) {
        self.bridges.disconnect(key);
    }
}

impl AppView {
    pub(in crate::app) fn reconcile_mcp_bridges(&mut self) {
        let connections: Vec<_> = self
            .connections
            .iter()
            .filter_map(|node| {
                let open = matches!(node.status, ConnectionStatus::Connected(_));
                let profile = self.resolve_remote(node.profile.clone()).ok()?;
                Some((profile.settings, open))
            })
            .collect();
        self.mcp.reconcile_bridges(&connections, &self.runtime);
    }
}

/// The hosts agents may reach the application from, each with how to connect to it.
fn targets<'a>(
    connections: impl Iterator<Item = (&'a ConnectionOptions, bool)>,
) -> HashMap<BridgeKey, RemoteOptions> {
    let mut targets = HashMap::new();
    for (settings, open) in connections {
        if open && settings.allow_ai_agents && settings.remote.enabled {
            targets
                .entry(BridgeKey::from(&settings.remote))
                .or_insert_with(|| settings.remote.clone());
        }
    }
    targets
}

const RETRY_DELAYS: [u64; 5] = [2, 5, 15, 30, 60];

async fn run_bridge(
    key: BridgeKey,
    options: RemoteOptions,
    generation: u64,
    mut cancel: oneshot::Receiver<()>,
    events: mpsc::UnboundedSender<Event>,
    handler: AgentHandle,
) {
    let report = |phase: BridgePhase, error: Option<String>, agents: usize| {
        let _ = events.send(Event {
            key: key.clone(),
            generation,
            phase,
            error,
            agents,
        });
    };
    let mut attempt = 0;
    // A first failure is not retried: a wrong password would lock the account.
    let mut established = false;
    loop {
        let opened = tokio::select! {
            _ = &mut cancel => return,
            opened = rustgrid_remote::open_bridge(&options, Duration::from_secs(30)) => opened,
        };
        let error = match opened {
            Ok(stream) => {
                established = true;
                let since = Instant::now();
                report(BridgePhase::Ready, None, 0);
                let ended = run_multiplexer(
                    stream.reader,
                    stream.writer,
                    |agents| report(BridgePhase::Ready, None, agents),
                    &mut cancel,
                    &key,
                    handler.clone(),
                )
                .await;
                if ended == Exit::Cancelled {
                    return;
                }
                if since.elapsed() >= Duration::from_secs(60) {
                    attempt = 0;
                }
                // The explanation travels on another pipe than the end of file that got us here.
                tokio::time::sleep(Duration::from_millis(200)).await;
                stream.guard.last_error()
            }
            Err(error) => Some(error.to_string()),
        };
        let replaced = error
            .as_deref()
            .is_some_and(|error| error.contains(rustgrid_remote::bridge::REPLACED));
        if !established || replaced {
            report(BridgePhase::Failed, error, 0);
            return;
        }
        report(BridgePhase::Connecting, error, 0);
        let delay = RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)];
        attempt += 1;
        tokio::select! {
            _ = &mut cancel => return,
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Exit {
    Lost,
    Cancelled,
}

/// Carry the agents of one host over one byte stream until it ends or is cancelled. Leaving drops
/// every agent.
pub(super) async fn run_multiplexer<R, W>(
    reader: R,
    mut writer: W,
    report: impl Fn(usize),
    cancel: &mut oneshot::Receiver<()>,
    host: &BridgeKey,
    handler: AgentHandle,
) -> Exit
where
    R: tokio::io::AsyncRead + Send + Unpin + 'static,
    W: tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (out, mut out_rx) = mpsc::channel::<Frame>(BRIDGE_QUEUE);
    let (in_tx, mut incoming) = mpsc::channel::<Frame>(BRIDGE_QUEUE);
    // Reading and writing a frame cannot be interrupted, so each has its own task.
    let mut pipes = JoinSet::new();
    pipes.spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            if write_frame(&mut writer, &frame).await.is_err() {
                break;
            }
        }
    });
    pipes.spawn(async move {
        let mut reader = BufReader::new(reader);
        while let Ok(Some(frame)) = read_frame(&mut reader).await {
            if in_tx.send(frame).await.is_err() {
                break;
            }
        }
    });
    let mut clients = HashMap::<u32, mpsc::Sender<Vec<u8>>>::new();
    let mut workers = JoinSet::new();
    // The bridge numbers agents upwards; a late message of one that left must not revive it.
    let mut last_id = 0;
    let mut reported = 0;
    loop {
        tokio::select! {
            _ = &mut *cancel => return Exit::Cancelled,
            _ = pipes.join_next() => return Exit::Lost,
            Some(Frame { client_id: id, payload }) = incoming.recv() => {
                if payload.is_empty() {
                    clients.remove(&id);
                } else {
                    if id > last_id {
                        last_id = id;
                        let (queue, messages) = mpsc::channel(AGENT_QUEUE);
                        let (ours, theirs) = tokio::io::duplex(AGENT_STREAM_BYTES);
                        let (read, write) = tokio::io::split(theirs);
                        handler.serve_agent(Some(host.clone()), read, write);
                        let (read, write) = tokio::io::split(ours);
                        let out = out.clone();
                        workers.spawn(async move {
                            agent_worker(id, messages, read, write, out).await;
                            id
                        });
                        clients.insert(id, queue);
                    }
                    // Never wait for one agent here: the others share this loop.
                    if clients.get(&id).is_some_and(|queue| queue.try_send(payload).is_err()) {
                        clients.remove(&id);
                    }
                }
            }
            Some(ended) = workers.join_next(), if !workers.is_empty() => {
                if let Ok(id) = ended {
                    clients.remove(&id);
                }
            }
        }
        if clients.len() != reported {
            reported = clients.len();
            report(reported);
        }
    }
}

async fn agent_worker<R, W>(
    id: u32,
    mut incoming: mpsc::Receiver<Vec<u8>>,
    reader: R,
    mut writer: W,
    out: mpsc::Sender<Frame>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let receive = async {
        let mut lines = BufReader::new(reader).lines();
        while let Some(line) = lines.next_line().await? {
            out.send(Frame {
                client_id: id,
                payload: line.into_bytes(),
            })
            .await
            .map_err(|_| std::io::Error::other("bridge closed"))?;
        }
        Ok::<_, std::io::Error>(())
    };
    let send = async {
        while let Some(payload) = incoming.recv().await {
            writer.write_all(&payload).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
        Ok::<_, std::io::Error>(())
    };
    tokio::select! { _=receive=>{}, _=send=>{} }
    let _ = out
        .send(Frame {
            client_id: id,
            payload: Vec::new(),
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(host: &str, key_path: &str) -> ConnectionOptions {
        ConnectionOptions {
            allow_ai_agents: true,
            remote: RemoteOptions {
                enabled: true,
                host: host.into(),
                key_path: key_path.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn each_host_with_an_open_enabled_connection_gets_one_bridge() {
        let (first, same, other) = (settings("x", ""), settings("x", "key"), settings("y", ""));
        let forbidden = ConnectionOptions {
            allow_ai_agents: false,
            ..settings("z", "")
        };
        let local = ConnectionOptions {
            remote: Default::default(),
            ..settings("z", "")
        };
        let found = targets(
            [
                (&first, true),
                (&same, true),
                (&other, false),
                (&forbidden, true),
                (&local, true),
            ]
            .into_iter(),
        );
        assert_eq!(found.len(), 1);
        assert!(found.contains_key(&BridgeKey::from(&first.remote)));
    }
}
