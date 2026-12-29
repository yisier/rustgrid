//! The local [`Connection`] that forwards every operation to a remote server.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, mpsc as std_mpsc};
use std::time::Duration;

use async_trait::async_trait;
use rustgrid_core::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::link::{Connector, Transport};
use crate::protocol::{self, WireConfig, WireError, decode, encode, encode_call};

/// How long a synchronous method may hold its caller (often the UI thread) for a round trip.
const SYNC_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_ENTRIES: usize = 64;
const CACHE_ENTRY_BYTES: usize = 1024 * 1024;

type Reply = Result<Vec<u8>>;

enum StreamItem {
    Rows(Vec<u8>),
    End(Reply),
}

/// Who is waiting for a request's answer.
enum Waiter {
    Task(oneshot::Sender<Reply>),
    Thread(std_mpsc::Sender<Reply>),
    Stream(mpsc::UnboundedSender<StreamItem>),
}

impl Waiter {
    fn finish(self, reply: Reply) {
        // A receiver that went away no longer cares about the answer.
        match self {
            Waiter::Task(sender) => drop(sender.send(reply)),
            Waiter::Thread(sender) => drop(sender.send(reply)),
            Waiter::Stream(sender) => drop(sender.send(StreamItem::End(reply))),
        }
    }
}

#[derive(Default)]
struct Pending {
    /// Why the link ended. Set once; every later request fails with it.
    dead: Option<String>,
    waiters: HashMap<u64, Waiter>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn fail_all(pending: &Mutex<Pending>, reason: String) {
    let waiters = {
        let mut pending = lock(pending);
        if pending.dead.is_some() {
            return;
        }
        pending.dead = Some(reason.clone());
        std::mem::take(&mut pending.waiters)
    };
    for waiter in waiters.into_values() {
        waiter.finish(Err(Error::Connection(reason.clone())));
    }
}

/// One live server process and the tasks that talk to it. Dropping it ends both tasks, and with
/// them the transport and the process; that needs no runtime, so the UI thread may drop it.
struct Link {
    outgoing: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<Mutex<Pending>>,
    next_id: AtomicU64,
    tasks: [AbortHandle; 2],
}

impl Drop for Link {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        fail_all(&self.pending, "the remote connection was closed".into());
    }
}

impl Link {
    fn start(transport: Transport) -> Arc<Self> {
        let Transport {
            mut reader,
            mut writer,
            last_error,
            ..
        } = transport;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();

        let write_pending = pending.clone();
        let write = tokio::spawn(async move {
            while let Some(bytes) = queue.recv().await {
                let sent = async {
                    writer.write_all(&bytes).await?;
                    writer.flush().await
                };
                if let Err(error) = sent.await {
                    // The reader normally notices first and knows the better reason.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    fail_all(&write_pending, format!("remote link lost: {error}"));
                    return;
                }
            }
        });

        let read_pending = pending.clone();
        let read = tokio::spawn(async move {
            let reason = loop {
                match protocol::read_frame(&mut reader).await {
                    Ok(Some(frame)) => deliver(&read_pending, frame),
                    Ok(None) => break "the remote server ended".to_string(),
                    Err(error) => break error.to_string(),
                }
            };
            // The process's last words arrive on another pipe, usually a moment later.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let reason = last_error().unwrap_or(reason);
            fail_all(&read_pending, format!("remote link lost: {reason}"));
        });

        Arc::new(Self {
            outgoing,
            pending,
            next_id: AtomicU64::new(1),
            tasks: [write.abort_handle(), read.abort_handle()],
        })
    }

    fn is_alive(&self) -> bool {
        lock(&self.pending).dead.is_none()
    }

    fn send(&self, id: u64, kind: u8, payload: &[u8]) -> Result<()> {
        self.outgoing
            .send(protocol::frame(id, kind, payload)?)
            .map_err(|_| Error::Connection("remote link lost".into()))
    }

    /// Register `waiter` and send the request. The guard cancels it unless it is completed.
    fn request(self: &Arc<Self>, kind: u8, payload: &[u8], waiter: Waiter) -> Result<Request> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut pending = lock(&self.pending);
            if let Some(reason) = &pending.dead {
                return Err(Error::Connection(reason.clone()));
            }
            pending.waiters.insert(id, waiter);
        }
        let request = Request {
            link: self.clone(),
            id,
            done: false,
        };
        self.send(id, kind, payload)?;
        Ok(request)
    }

    /// Run a request to its answer; dropping the future cancels it on the server.
    async fn ask(self: &Arc<Self>, kind: u8, payload: &[u8]) -> Result<(u64, Vec<u8>)> {
        let (sender, receiver) = oneshot::channel();
        let mut request = self.request(kind, payload, Waiter::Task(sender))?;
        let reply = receiver.await;
        request.done = true;
        let reply = reply.map_err(|_| Error::Connection("remote link lost".into()))??;
        Ok((request.id, reply))
    }
}

fn deliver(pending: &Mutex<Pending>, frame: protocol::Frame) {
    let mut pending = lock(pending);
    if frame.kind == protocol::ROWS {
        if let Some(Waiter::Stream(sender)) = pending.waiters.get(&frame.id) {
            let _ = sender.send(StreamItem::Rows(frame.payload));
        }
        return;
    }
    // Cancelled requests have no waiter any more; their late answers are dropped here.
    let Some(waiter) = pending.waiters.remove(&frame.id) else {
        return;
    };
    drop(pending);
    waiter.finish(match frame.kind {
        protocol::OK => Ok(frame.payload),
        protocol::FAILED => Err(match decode::<WireError>(&frame.payload) {
            Ok(error) => error.into(),
            Err(error) => error,
        }),
        kind => Err(Error::Connection(format!("unknown remote message {kind}"))),
    });
}

struct Request {
    link: Arc<Link>,
    id: u64,
    done: bool,
}

impl Drop for Request {
    fn drop(&mut self) {
        if !self.done {
            lock(&self.link.pending).waiters.remove(&self.id);
            let _ = self.link.send(self.id, protocol::CANCEL, &[]);
        }
    }
}

/// Answers of synchronous methods. The UI asks for the same SQL preview on every repaint, which
/// must not cost a round trip each time.
#[derive(Default)]
struct Cache {
    entries: VecDeque<(Vec<u8>, Vec<u8>)>,
}

impl Cache {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.entries
            .iter()
            .find(|(entry, _)| entry == key)
            .map(|(_, value)| value.clone())
    }

    fn insert(&mut self, key: Vec<u8>, value: Vec<u8>) {
        if key.len() + value.len() > CACHE_ENTRY_BYTES {
            return;
        }
        if self.entries.len() == CACHE_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }
}

pub(crate) struct RemoteConnection {
    driver: DriverId,
    config: WireConfig,
    connector: Box<dyn Connector>,
    current: Mutex<Option<Arc<Link>>>,
    /// Held while a replacement link opens, so concurrent calls share it.
    opening: tokio::sync::Mutex<()>,
    closed: AtomicBool,
    cache: Mutex<Cache>,
}

impl RemoteConnection {
    pub(crate) async fn open(
        config: &ConnectionConfig,
        connector: Box<dyn Connector>,
    ) -> Result<Self> {
        let config = WireConfig::from(config);
        let (link, driver) = open_link(connector.as_ref(), &config).await?;
        Ok(Self {
            driver,
            config,
            connector,
            current: Mutex::new(Some(link)),
            opening: tokio::sync::Mutex::new(()),
            closed: AtomicBool::new(false),
            cache: Mutex::default(),
        })
    }

    fn live_link(&self) -> Option<Arc<Link>> {
        lock(&self.current)
            .as_ref()
            .filter(|link| link.is_alive())
            .cloned()
    }

    /// The live link, replacing a lost one. The call that lost it has already failed; only calls
    /// made afterwards get here, so nothing is ever executed twice.
    async fn link(&self) -> Result<Arc<Link>> {
        if let Some(link) = self.live_link() {
            return Ok(link);
        }
        let _opening = self.opening.lock().await;
        if let Some(link) = self.live_link() {
            return Ok(link);
        }
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Connection("the remote connection is closed".into()));
        }
        let (link, _) = open_link(self.connector.as_ref(), &self.config).await?;
        let mut current = lock(&self.current);
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Connection("the remote connection is closed".into()));
        }
        *current = Some(link.clone());
        Ok(link)
    }

    async fn call<A: Serialize, T: DeserializeOwned>(&self, method: &str, args: &A) -> Result<T> {
        let payload = encode_call(method, args)?;
        let link = self.link().await?;
        let reply = link.ask(protocol::CALL, &payload).await;
        // Whatever ran may have changed what the driver's SQL generators look at.
        lock(&self.cache).entries.clear();
        decode(&reply?.1)
    }

    /// Like [`Self::call`] for the trait's synchronous methods: blocks briefly, never reconnects,
    /// and yields `None` when the server cannot be asked.
    fn call_sync<A: Serialize, T: DeserializeOwned>(&self, method: &str, args: &A) -> Option<T> {
        let answer = || -> Result<T> {
            let payload = encode_call(method, args)?;
            if let Some(reply) = lock(&self.cache).get(&payload) {
                return decode(&reply);
            }
            let link = self
                .live_link()
                .ok_or_else(|| Error::Connection("remote link lost".into()))?;
            let (sender, receiver) = std_mpsc::channel();
            let mut request = link.request(protocol::CALL, &payload, Waiter::Thread(sender))?;
            let reply = blocking(|| receiver.recv_timeout(SYNC_TIMEOUT)).map_err(Error::other)?;
            request.done = true;
            let reply = reply?;
            let value = decode(&reply)?;
            lock(&self.cache).insert(payload, reply);
            Ok(value)
        };
        match answer() {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(method, %error, "remote call failed");
                None
            }
        }
    }

    fn call_names(&self, method: &str) -> Vec<&'static str> {
        let names: Vec<String> = self.call_sync(method, &()).unwrap_or_default();
        names.into_iter().map(intern).collect()
    }

    async fn handle<A: Serialize>(&self, method: &str, args: &A) -> Result<Option<Handle>> {
        let link = self.link().await?;
        let (id, reply) = link
            .ask(protocol::CALL, &encode_call(method, args)?)
            .await?;
        Ok(decode::<bool>(&reply)?.then_some(Handle { link, id }))
    }
}

async fn open_link(
    connector: &dyn Connector,
    config: &WireConfig,
) -> Result<(Arc<Link>, DriverId)> {
    let transport = connector.open().await?;
    let expected = crate::banner();
    if transport.banner != expected {
        return Err(Error::Connection(format!(
            "rustgrid-server mismatch: the remote host runs \"{}\", this app needs \"{expected}\"",
            transport.banner
        )));
    }
    let link = Link::start(transport);
    let (_, driver) = link.ask(protocol::OPEN, &encode(config)?).await?;
    Ok((link, decode(&driver)?))
}

/// Block the current thread. A tokio worker hands its other tasks over first, because one of them
/// may be the very task that delivers the answer.
fn blocking<T>(wait: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(wait)
        }
        _ => wait(),
    }
}

/// The trait returns type and engine names as `&'static str`. Each distinct name is leaked once.
fn intern(name: String) -> &'static str {
    static NAMES: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);
    let mut names = lock(&NAMES);
    if let Some(known) = names.get(name.as_str()) {
        return known;
    }
    let name: &'static str = name.leak();
    names.insert(name);
    name
}

/// A script session or watch living on the server, bound to the link that created it.
struct Handle {
    link: Arc<Link>,
    id: u64,
}

impl Handle {
    async fn call<A: Serialize, T: DeserializeOwned>(&self, method: &str, args: &A) -> Result<T> {
        let payload = encode_call(method, args)?;
        decode(&self.link.ask(protocol::CALL, &payload).await?.1)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.link.send(self.id, protocol::CANCEL, &[]);
    }
}

#[async_trait]
impl ScriptSession for Handle {
    async fn execute(&mut self, sql: &str) -> Result<QueryResult> {
        self.call("session_execute", &(self.id, sql)).await
    }

    async fn execute_many(&mut self, sql: &str) -> Result<Vec<QueryResult>> {
        self.call("session_execute_many", &(self.id, sql)).await
    }
}

#[async_trait]
impl Watch for Handle {
    async fn next(&mut self) -> Result<Option<WatchEvent>> {
        self.call("watch_next", &(self.id,)).await
    }
}

/// Every method of the trait must be forwarded, defaulted ones included: a missing one would
/// silently lose the engine's behaviour. `every_trait_method_is_forwarded` checks it.
#[async_trait]
impl Connection for RemoteConnection {
    fn driver_id(&self) -> DriverId {
        self.driver.clone()
    }

    fn split_statements(&self, sql: &str) -> Vec<String> {
        self.call_sync("split_statements", &(sql,))
            .unwrap_or_else(|| split::split_statements(sql))
    }

    async fn script_session(
        &self,
        database: Option<&str>,
    ) -> Result<Option<Box<dyn ScriptSession>>> {
        let handle = self.handle("script_session", &(database,)).await?;
        Ok(handle.map(|handle| Box::new(handle) as _))
    }

    async fn script_session_for(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
    ) -> Result<Option<Box<dyn ScriptSession>>> {
        let handle = self
            .handle("script_session_for", &(database, schema))
            .await?;
        Ok(handle.map(|handle| Box::new(handle) as _))
    }

    async fn watch(
        &self,
        database: Option<&str>,
        spec: &WatchSpec,
    ) -> Result<Option<Box<dyn Watch>>> {
        let handle = self.handle("watch", &(database, spec)).await?;
        Ok(handle.map(|handle| Box::new(handle) as _))
    }

    async fn stream_table_rows(
        &self,
        database: &str,
        table: &str,
        on_row: &mut (dyn for<'a> FnMut(&'a str) -> Result<()> + Send),
    ) -> Result<u64> {
        let link = self.link().await?;
        let (sender, mut items) = mpsc::unbounded_channel();
        let payload = encode_call("stream_table_rows", &(database, table))?;
        let mut request = link.request(protocol::CALL, &payload, Waiter::Stream(sender))?;
        while let Some(item) = items.recv().await {
            match item {
                StreamItem::Rows(rows) => {
                    for row in decode::<Vec<String>>(&rows)? {
                        on_row(&row)?;
                    }
                    link.send(request.id, protocol::ACK, &[])?;
                }
                StreamItem::End(reply) => {
                    request.done = true;
                    return decode(&reply?);
                }
            }
        }
        Err(Error::Connection("remote link lost".into()))
    }

    async fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        let Some(link) = lock(&self.current).take() else {
            return Ok(());
        };
        if !link.is_alive() {
            return Ok(());
        }
        let payload = encode_call("close", &())?;
        match tokio::time::timeout(CLOSE_TIMEOUT, link.ask(protocol::CALL, &payload)).await {
            Ok(reply) => reply.map(drop),
            // The process is killed with the link either way.
            Err(_) => Ok(()),
        }
    }

    async fn list_databases(&self) -> Result<Vec<DatabaseInfo>> {
        self.call("list_databases", &()).await
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>> {
        self.call("list_tables", &(database,)).await
    }

    async fn fetch_page(
        &self,
        database: &str,
        table: &str,
        page: PageRequest,
    ) -> Result<TablePage> {
        self.call("fetch_page", &(database, table, page)).await
    }

    async fn columns(&self, database: &str, table: &str) -> Result<Vec<ColumnInfo>> {
        self.call("columns", &(database, table)).await
    }

    #[allow(clippy::too_many_arguments)]
    fn page_display_query(
        &self,
        database: &str,
        table: &str,
        filters: &[FilterNode],
        order_by: &[SortColumn],
        columns: &[ColumnInfo],
        offset: u64,
        page_size: u64,
    ) -> Option<String> {
        self.call_sync(
            "page_display_query",
            &(
                database, table, filters, order_by, columns, offset, page_size,
            ),
        )
        .unwrap_or_default()
    }

    async fn count_rows(
        &self,
        database: &str,
        table: &str,
        filter: &[FilterNode],
    ) -> Result<Option<u64>> {
        self.call("count_rows", &(database, table, filter)).await
    }

    async fn update_rows(&self, database: &str, table: &str, updates: &[RowUpdate]) -> Result<()> {
        self.call("update_rows", &(database, table, updates)).await
    }

    async fn insert_rows(&self, database: &str, table: &str, rows: &[RowInsert]) -> Result<()> {
        self.call("insert_rows", &(database, table, rows)).await
    }

    async fn import_rows(
        &self,
        database: &str,
        table: &str,
        rows: &[RowInsert],
    ) -> Result<(usize, usize)> {
        self.call("import_rows", &(database, table, rows)).await
    }

    async fn delete_rows(
        &self,
        database: &str,
        table: &str,
        keys: &[Vec<(String, Option<String>)>],
    ) -> Result<()> {
        self.call("delete_rows", &(database, table, keys)).await
    }

    async fn row_document(
        &self,
        database: &str,
        table: &str,
        keys: &[(String, Option<String>)],
    ) -> Result<Option<String>> {
        self.call("row_document", &(database, table, keys)).await
    }

    async fn replace_row_document(
        &self,
        database: &str,
        table: &str,
        keys: &[(String, Option<String>)],
        document: &str,
    ) -> Result<()> {
        self.call("replace_row_document", &(database, table, keys, document))
            .await
    }

    async fn page_documents(
        &self,
        database: &str,
        table: &str,
        page: PageRequest,
    ) -> Result<Option<Vec<String>>> {
        self.call("page_documents", &(database, table, page)).await
    }

    async fn execute_query(&self, database: Option<&str>, sql: &str) -> Result<QueryResult> {
        self.call("execute_query", &(database, sql)).await
    }

    async fn execute_query_many(
        &self,
        database: Option<&str>,
        sql: &str,
    ) -> Result<Vec<QueryResult>> {
        self.call("execute_query_many", &(database, sql)).await
    }

    async fn create_database(&self, name: &str, options: &DatabaseOptions) -> Result<()> {
        self.call("create_database", &(name, options)).await
    }

    fn create_database_sql(&self, name: &str, options: &DatabaseOptions) -> String {
        self.call_sync("create_database_sql", &(name, options))
            .unwrap_or_default()
    }

    async fn drop_database(&self, name: &str) -> Result<()> {
        self.call("drop_database", &(name,)).await
    }

    async fn drop_table(&self, database: &str, table: &str) -> Result<()> {
        self.call("drop_table", &(database, table)).await
    }

    async fn empty_table(&self, database: &str, table: &str) -> Result<()> {
        self.call("empty_table", &(database, table)).await
    }

    async fn truncate_table(&self, database: &str, table: &str) -> Result<()> {
        self.call("truncate_table", &(database, table)).await
    }

    async fn rename_table(&self, database: &str, table: &str, new_name: &str) -> Result<()> {
        self.call("rename_table", &(database, table, new_name))
            .await
    }

    async fn copy_table(
        &self,
        database: &str,
        table: &str,
        new_name: &str,
        include_data: bool,
    ) -> Result<()> {
        self.call("copy_table", &(database, table, new_name, include_data))
            .await
    }

    async fn database_options(&self, name: &str) -> Result<DatabaseOptions> {
        self.call("database_options", &(name,)).await
    }

    async fn database_owners(&self) -> Result<Vec<String>> {
        self.call("database_owners", &()).await
    }

    async fn server_version(&self) -> Result<String> {
        self.call("server_version", &()).await
    }

    async fn session_count(&self) -> Result<u64> {
        self.call("session_count", &()).await
    }

    async fn table_status(&self, database: &str, table: &str) -> Result<TableStatus> {
        self.call("table_status", &(database, table)).await
    }

    async fn table_statuses(&self, database: &str) -> Result<Vec<(String, TableStatus)>> {
        self.call("table_statuses", &(database,)).await
    }

    async fn object_ddl(
        &self,
        database: &str,
        name: &str,
        is_view: bool,
    ) -> Result<Option<String>> {
        self.call("object_ddl", &(database, name, is_view)).await
    }

    async fn list_objects_page(
        &self,
        database: &str,
        cursor: Option<&str>,
        pattern: Option<&str>,
    ) -> Result<(Vec<TableInfo>, Option<String>)> {
        self.call("list_objects_page", &(database, cursor, pattern))
            .await
    }

    async fn list_namespaces(&self, database: &str) -> Result<Vec<ObjectNamespace>> {
        self.call("list_namespaces", &(database,)).await
    }

    async fn create_object(&self, database: &str, name: &str, spec: &ObjectCreate) -> Result<()> {
        self.call("create_object", &(database, name, spec)).await
    }

    async fn object_ttl(&self, database: &str, name: &str) -> Result<Option<i64>> {
        self.call("object_ttl", &(database, name)).await
    }

    async fn set_object_ttl(&self, database: &str, name: &str, ttl: Option<i64>) -> Result<()> {
        self.call("set_object_ttl", &(database, name, ttl)).await
    }

    async fn character_sets(&self) -> Result<Vec<String>> {
        self.call("character_sets", &()).await
    }

    async fn collations(&self) -> Result<Vec<String>> {
        self.call("collations", &()).await
    }

    async fn alter_database_options(
        &self,
        name: &str,
        original: &DatabaseOptions,
        modified: &DatabaseOptions,
    ) -> Result<()> {
        self.call("alter_database_options", &(name, original, modified))
            .await
    }

    fn alter_database_sql(
        &self,
        name: &str,
        original: &DatabaseOptions,
        modified: &DatabaseOptions,
    ) -> String {
        self.call_sync("alter_database_sql", &(name, original, modified))
            .unwrap_or_default()
    }

    async fn list_schemas(&self, database: &str) -> Result<Vec<String>> {
        self.call("list_schemas", &(database,)).await
    }

    async fn create_schema(&self, database: &str, schema: &str) -> Result<()> {
        self.call("create_schema", &(database, schema)).await
    }

    async fn drop_schema(&self, database: &str, schema: &str) -> Result<()> {
        self.call("drop_schema", &(database, schema)).await
    }

    fn column_types(&self) -> Vec<&'static str> {
        self.call_names("column_types")
    }

    async fn list_routines(&self, database: &str) -> Result<Vec<String>> {
        self.call("list_routines", &(database,)).await
    }

    async fn list_events(&self, database: &str) -> Result<Vec<String>> {
        self.call("list_events", &(database,)).await
    }

    async fn list_sequences(&self, database: &str) -> Result<Vec<SequenceInfo>> {
        self.call("list_sequences", &(database,)).await
    }

    async fn sequence_details(&self, database: &str, name: &str) -> Result<SequenceInfo> {
        self.call("sequence_details", &(database, name)).await
    }

    fn sequence_update_sql(
        &self,
        database: &str,
        original: &SequenceInfo,
        modified: &SequenceInfo,
        reset: bool,
    ) -> Vec<String> {
        self.call_sync(
            "sequence_update_sql",
            &(database, original, modified, reset),
        )
        .unwrap_or_default()
    }

    async fn save_sequence(
        &self,
        database: &str,
        original: &SequenceInfo,
        modified: &SequenceInfo,
        reset: bool,
    ) -> Result<()> {
        self.call("save_sequence", &(database, original, modified, reset))
            .await
    }

    async fn backup_object_metadata(
        &self,
        database: &str,
        kind: BackupObjectKind,
        name: &str,
    ) -> Result<ObjectDump> {
        self.call("backup_object_metadata", &(database, kind, name))
            .await
    }

    async fn restore_object(&self, database: &str, object: &ObjectDump) -> Result<()> {
        self.call("restore_object", &(database, object)).await
    }

    fn storage_engines(&self) -> Vec<&'static str> {
        self.call_names("storage_engines")
    }

    async fn collection_definition(
        &self,
        database: &str,
        collection: &str,
    ) -> Result<Option<CollectionDefinition>> {
        self.call("collection_definition", &(database, collection))
            .await
    }

    async fn create_collection(
        &self,
        database: &str,
        definition: &CollectionDefinition,
    ) -> Result<()> {
        self.call("create_collection", &(database, definition))
            .await
    }

    async fn alter_collection(
        &self,
        database: &str,
        original: &str,
        definition: &CollectionDefinition,
    ) -> Result<()> {
        self.call("alter_collection", &(database, original, definition))
            .await
    }

    async fn table_schema(&self, database: &str, table: &str) -> Result<TableSchema> {
        self.call("table_schema", &(database, table)).await
    }

    fn table_schema_sql(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> String {
        self.call_sync("table_schema_sql", &(database, table, original, modified))
            .unwrap_or_default()
    }

    fn table_schema_trigger_sql(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> Vec<String> {
        self.call_sync(
            "table_schema_trigger_sql",
            &(database, table, original, modified),
        )
        .unwrap_or_default()
    }

    fn table_schema_script(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> String {
        self.call_sync(
            "table_schema_script",
            &(database, table, original, modified),
        )
        .unwrap_or_default()
    }

    async fn save_table_schema(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> Result<()> {
        self.call("save_table_schema", &(database, table, original, modified))
            .await
    }

    async fn list_users(&self) -> Result<Vec<UserAccount>> {
        self.call("list_users", &()).await
    }

    async fn roles_supported(&self) -> bool {
        self.call("roles_supported", &()).await.unwrap_or(true)
    }

    fn privilege_catalog(&self) -> PrivilegeCatalog {
        self.call_sync("privilege_catalog", &()).unwrap_or_default()
    }

    async fn user_details(&self, user: &str, host: &str) -> Result<UserDetails> {
        self.call("user_details", &(user, host)).await
    }

    async fn user_mappings(&self, user: &str, host: &str) -> Result<Vec<UserMapping>> {
        self.call("user_mappings", &(user, host)).await
    }

    async fn user_securables(&self, user: &str, host: &str) -> Result<Vec<ServerSecurableGrant>> {
        self.call("user_securables", &(user, host)).await
    }

    fn login_types(&self) -> Vec<&'static str> {
        self.call_names("login_types")
    }

    fn user_edit_sql(&self, edit: &UserEdit) -> String {
        self.call_sync("user_edit_sql", &(edit,))
            .unwrap_or_default()
    }

    fn user_edit_groups(&self, edit: &UserEdit) -> Vec<(UserEditSection, Vec<String>)> {
        self.call_sync("user_edit_groups", &(edit,))
            .unwrap_or_default()
    }

    async fn save_user(&self, edit: &UserEdit) -> Result<()> {
        self.call("save_user", &(edit,)).await
    }

    async fn drop_user(&self, user: &str, host: &str) -> Result<()> {
        self.call("drop_user", &(user, host)).await
    }

    async fn rename_user(
        &self,
        user: &str,
        host: &str,
        new_user: &str,
        new_host: &str,
    ) -> Result<()> {
        self.call("rename_user", &(user, host, new_user, new_host))
            .await
    }

    fn authentication_plugins(&self) -> Vec<&'static str> {
        self.call_names("authentication_plugins")
    }

    fn ssl_types(&self) -> Vec<&'static str> {
        self.call_names("ssl_types")
    }

    async fn default_privilege_schemas(&self) -> Result<Vec<String>> {
        self.call("default_privilege_schemas", &()).await
    }

    async fn object_privilege_matrix(
        &self,
        database: &str,
        name: &str,
    ) -> Result<Vec<ObjectPrivilegeRow>> {
        self.call("object_privilege_matrix", &(database, name))
            .await
    }

    async fn set_object_privileges(
        &self,
        database: &str,
        name: &str,
        rows: &[ObjectPrivilegeRow],
    ) -> Result<()> {
        self.call("set_object_privileges", &(database, name, rows))
            .await
    }

    fn object_privileges_sql(
        &self,
        database: &str,
        name: &str,
        original: &[ObjectPrivilegeRow],
        rows: &[ObjectPrivilegeRow],
    ) -> String {
        self.call_sync("object_privileges_sql", &(database, name, original, rows))
            .unwrap_or_default()
    }

    async fn list_routine_infos(&self, database: &str) -> Result<Vec<RoutineInfo>> {
        self.call("list_routine_infos", &(database,)).await
    }

    async fn routine_details(
        &self,
        database: &str,
        kind: RoutineKind,
        name: &str,
    ) -> Result<RoutineDetails> {
        self.call("routine_details", &(database, kind, name)).await
    }

    fn routine_sql(
        &self,
        database: &str,
        original: Option<(&str, RoutineKind)>,
        edit: &RoutineEdit,
    ) -> String {
        self.call_sync("routine_sql", &(database, original, edit))
            .unwrap_or_default()
    }

    async fn save_routine(
        &self,
        database: &str,
        original: Option<(&str, RoutineKind)>,
        edit: &RoutineEdit,
    ) -> Result<()> {
        self.call("save_routine", &(database, original, edit)).await
    }

    async fn drop_routine(&self, database: &str, kind: RoutineKind, name: &str) -> Result<()> {
        self.call("drop_routine", &(database, kind, name)).await
    }

    async fn view_details(&self, database: &str, name: &str) -> Result<ViewDetails> {
        self.call("view_details", &(database, name)).await
    }

    fn view_sql(&self, database: &str, original: Option<&str>, edit: &ViewEdit) -> String {
        self.call_sync("view_sql", &(database, original, edit))
            .unwrap_or_default()
    }

    async fn save_view(
        &self,
        database: &str,
        original: Option<&str>,
        edit: &ViewEdit,
    ) -> Result<()> {
        self.call("save_view", &(database, original, edit)).await
    }

    async fn drop_view(&self, database: &str, name: &str) -> Result<()> {
        self.call("drop_view", &(database, name)).await
    }

    async fn list_extensions(&self, database: &str) -> Result<Vec<ExtensionInfo>> {
        self.call("list_extensions", &(database,)).await
    }

    async fn apply_extension(&self, database: &str, change: &ExtensionChange) -> Result<()> {
        self.call("apply_extension", &(database, change)).await
    }

    fn extension_sql(&self, database: &str, change: &ExtensionChange) -> String {
        self.call_sync("extension_sql", &(database, change))
            .unwrap_or_default()
    }

    fn supports_extension_cascade(&self) -> bool {
        self.call_sync("supports_extension_cascade", &())
            .unwrap_or_default()
    }
}
