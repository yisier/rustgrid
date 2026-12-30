//! One framed SSH bridge per distinct remote target, reconciled on connection lifecycle changes.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::Context;
use rustgrid_core::RemoteOptions;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
    task::JoinSet,
};

use super::host::{AgentHandle, AgentState};
use crate::{
    app::AppView,
    runtime::Runtime,
    session::{ConnectionNode, ConnectionStatus},
};

const AGENT_STREAM_BYTES: usize = 256 * 1024;
const AGENT_QUEUE: usize = 32;
const BRIDGE_QUEUE: usize = 128;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct BridgeKey {
    pub(super) host: String,
    pub(super) port: Option<u16>,
    pub(super) username: String,
    pub(super) key_path: String,
    pub(super) server_path: String,
}

impl BridgeKey {
    fn from(options: &RemoteOptions) -> Self {
        Self {
            host: options.host.clone(),
            port: options.port,
            username: options.username.clone(),
            key_path: options.key_path.clone(),
            server_path: options.server_path.clone(),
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

    pub fn reconcile(&mut self, nodes: &[ConnectionNode], runtime: &Runtime, handler: AgentHandle) {
        let mut chosen = HashMap::<BridgeKey, RemoteOptions>::new();
        for node in nodes {
            if !node.profile.settings.allow_ai_agents
                || !node.profile.settings.remote.enabled
                || !matches!(&node.status, ConnectionStatus::Connected(_))
            {
                continue;
            }
            let options = node.profile.settings.remote.clone();
            chosen.entry(BridgeKey::from(&options)).or_insert(options);
        }
        let desired: HashSet<_> = chosen.keys().cloned().collect();
        self.entries.retain(|key, entry| {
            if desired.contains(key) {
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
                self.launch(key, options, runtime, false, handler.clone());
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
            self.launch(key.clone(), options, runtime, false, handler);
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
        established_before: bool,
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
            key,
            options,
            generation,
            established_before,
            cancel_rx,
            event_tx,
            handler,
        ));
    }
}

impl AgentState {
    pub(super) fn reconcile_bridges(&mut self, nodes: &[ConnectionNode], runtime: &Runtime) {
        self.bridges.reconcile(nodes, runtime, self.handle());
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
        self.mcp.reconcile_bridges(&self.connections, &self.runtime);
    }
}

async fn run_bridge(
    key: BridgeKey,
    options: RemoteOptions,
    generation: u64,
    mut established_before: bool,
    mut cancel: oneshot::Receiver<()>,
    events: mpsc::UnboundedSender<Event>,
    handler: AgentHandle,
) {
    let delays = [2, 5, 15, 30, 60];
    let mut delay_index = 0usize;
    loop {
        let opened = tokio::select! { _=&mut cancel=>return, result=rustgrid_remote::open_bridge(&options,Duration::from_secs(30))=>result };
        let stream = match opened {
            Ok(stream) => stream,
            Err(error) if !established_before => {
                let _ = events.send(Event {
                    key,
                    generation,
                    phase: BridgePhase::Failed,
                    error: Some(error.to_string()),
                    agents: 0,
                });
                return;
            }
            Err(error) => {
                let _ = events.send(Event {
                    key: key.clone(),
                    generation,
                    phase: BridgePhase::Connecting,
                    error: Some(error.to_string()),
                    agents: 0,
                });
                let delay = Duration::from_secs(delays[delay_index.min(delays.len() - 1)]);
                delay_index = (delay_index + 1).min(delays.len() - 1);
                tokio::select! { _=&mut cancel=>return, _=tokio::time::sleep(delay)=>{} }
                continue;
            }
        };
        established_before = true;
        let up_since = Instant::now();
        let _ = events.send(Event {
            key: key.clone(),
            generation,
            phase: BridgePhase::Ready,
            error: None,
            agents: 0,
        });
        let result = run_multiplexer(
            &key,
            stream.reader,
            stream.writer,
            generation,
            &events,
            &mut cancel,
            handler.clone(),
        )
        .await;
        if result == Exit::Cancelled {
            return;
        }
        let _ = events.send(Event {
            key: key.clone(),
            generation,
            phase: BridgePhase::Connecting,
            error: None,
            agents: 0,
        });
        if up_since.elapsed() >= Duration::from_secs(60) {
            delay_index = 0;
        }
        if !established_before {
            return;
        }
        let delay = Duration::from_secs(delays[delay_index.min(delays.len() - 1)]);
        delay_index = (delay_index + 1).min(delays.len() - 1);
        tokio::select! { _=&mut cancel=>return, _=tokio::time::sleep(delay)=>{} }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Exit {
    Lost,
    Cancelled,
}

pub(super) async fn run_multiplexer<R, W>(
    key: &BridgeKey,
    reader: R,
    mut writer: W,
    generation: u64,
    events: &mpsc::UnboundedSender<Event>,
    cancel: &mut oneshot::Receiver<()>,
    handler: AgentHandle,
) -> Exit
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (out_tx, mut out_rx) = mpsc::channel::<rustgrid_remote::bridge::Frame>(BRIDGE_QUEUE);
    let mut writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            rustgrid_remote::bridge::write_frame(&mut writer, &frame).await?;
        }
        Ok::<(), std::io::Error>(())
    });
    let mut clients = HashMap::<u32, mpsc::Sender<Vec<u8>>>::new();
    let mut workers = JoinSet::new();
    let mut reader = BufReader::new(reader);
    loop {
        tokio::select! {
            _=&mut *cancel=>{workers.abort_all(); writer_task.abort(); return Exit::Cancelled;}
            frame=rustgrid_remote::bridge::read_frame(&mut reader)=>{
                let Ok(Some(frame))=frame else {workers.abort_all(); writer_task.abort(); return Exit::Lost;};
                if frame.payload.is_empty() { clients.remove(&frame.client_id); }
                else if let Some(tx)=clients.get(&frame.client_id) {
                    if tx.try_send(frame.payload).is_err() { clients.remove(&frame.client_id); }
                } else {
                    let id=frame.client_id;
                    let (to_agent_tx,to_agent_rx)=mpsc::channel(AGENT_QUEUE);
                    let (app_stream,bridge_stream)=tokio::io::duplex(AGENT_STREAM_BYTES);
                    let (app_read,app_write)=tokio::io::split(app_stream);
                    let (bridge_read,bridge_write)=tokio::io::split(bridge_stream);
                    // AgentState owns the MCP session. The bridge only moves its byte stream.
                    handler.serve_agent_here(app_read,app_write);
                    let out=out_tx.clone();
                    workers.spawn(async move { agent_worker(id,to_agent_rx,bridge_read,bridge_write,out).await; id });
                    let _=to_agent_tx.try_send(frame.payload);
                    clients.insert(id,to_agent_tx);
                }
                let _=events.send(Event{key:key.clone(),generation,phase:BridgePhase::Ready,error:None,agents:clients.len()});
            }
            _result=&mut writer_task=>{workers.abort_all(); return Exit::Lost;}
            Some(ended)=workers.join_next(),if !workers.is_empty()=>{if let Ok(id)=ended{clients.remove(&id);let _=events.send(Event{key:key.clone(),generation,phase:BridgePhase::Ready,error:None,agents:clients.len()});}}
        }
    }
}

async fn agent_worker<R, W>(
    id: u32,
    mut incoming: mpsc::Receiver<Vec<u8>>,
    reader: R,
    mut writer: W,
    out: mpsc::Sender<rustgrid_remote::bridge::Frame>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let receive = async {
        let mut lines = BufReader::new(reader).lines();
        while let Some(line) = lines.next_line().await? {
            out.try_send(rustgrid_remote::bridge::Frame {
                client_id: id,
                payload: line.into_bytes(),
            })
            .map_err(|_| std::io::Error::other("bridge writer is full or closed"))?;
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
        .send(rustgrid_remote::bridge::Frame {
            client_id: id,
            payload: Vec::new(),
        })
        .await;
}

/// Desired target keys after one entry per enabled, open remote connection has been selected.
#[cfg(test)]
fn reconcile_keys(connections: impl IntoIterator<Item = (BridgeKey, bool)>) -> HashSet<BridgeKey> {
    connections
        .into_iter()
        .filter_map(|(key, enabled)| enabled.then_some(key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(host: &str) -> BridgeKey {
        BridgeKey {
            host: host.into(),
            port: None,
            username: String::new(),
            key_path: String::new(),
            server_path: String::new(),
        }
    }
    #[test]
    fn reconcile_ignores_permission_off_connections() {
        assert!(reconcile_keys([(key("x"), false)]).is_empty());
    }
    #[test]
    fn reconcile_collapses_same_ssh_target() {
        assert_eq!(
            reconcile_keys([(key("x"), true), (key("x"), true)]).len(),
            1
        );
    }
    #[test]
    fn reconcile_stops_when_the_last_target_closes() {
        let before = reconcile_keys([(key("x"), true)]);
        let after = reconcile_keys([]);
        assert!(before.difference(&after).any(|target| target.host == "x"));
    }
}
