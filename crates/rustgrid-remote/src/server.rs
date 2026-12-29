//! The loop behind `rustgrid-server`: one connection, driven by frames.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use rustgrid_core::*;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc};
use tokio::task::{AbortHandle, block_in_place};

use crate::protocol::{self, WireConfig, WireError, decode, encode, split_call};

const OUTGOING_FRAMES: usize = 16;
const BATCH_ROWS: usize = 256;
const BATCH_BYTES: usize = 1024 * 1024;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// A driver object that several requests address by handle.
type Shared<T> = Arc<AsyncMutex<Box<T>>>;
/// One row's key columns, as [`Connection::delete_rows`] takes them.
type RowKey = Vec<(String, Option<String>)>;

struct Running {
    abort: AbortHandle,
    /// Row batches the client still allows. Closing it stops a stream that is waiting.
    window: Arc<Semaphore>,
}

struct State {
    registry: DriverRegistry,
    connection: OnceLock<Arc<dyn Connection>>,
    running: Mutex<HashMap<u64, Running>>,
    sessions: Mutex<HashMap<u64, Shared<dyn ScriptSession>>>,
    watches: Mutex<HashMap<u64, Shared<dyn Watch>>>,
    outgoing: mpsc::Sender<Vec<u8>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Serve one client until it disconnects. Requests run concurrently; the caller should end the
/// process afterwards.
///
/// Needs a multi-thread runtime: row streams block their worker while the client catches up.
pub async fn serve<R, W>(registry: DriverRegistry, mut reader: R, mut writer: W) -> io::Result<()>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let banner = format!(
        "{}{}\n",
        rustgrid_tunnel::remote::BANNER_PREFIX,
        crate::banner()
    );
    writer.write_all(banner.as_bytes()).await?;
    writer.flush().await?;

    let (outgoing, mut queue) = mpsc::channel::<Vec<u8>>(OUTGOING_FRAMES);
    let mut writing = tokio::spawn(async move {
        while let Some(bytes) = queue.recv().await {
            writer.write_all(&bytes).await?;
            writer.flush().await?;
        }
        io::Result::Ok(())
    });
    let state = Arc::new(State {
        registry,
        connection: OnceLock::new(),
        running: Mutex::default(),
        sessions: Mutex::default(),
        watches: Mutex::default(),
        outgoing,
    });

    let result = loop {
        let frame = tokio::select! {
            frame = protocol::read_frame(&mut reader) => frame,
            written = &mut writing => break written.unwrap_or_else(|error| Err(io::Error::other(error))),
        };
        match frame {
            Ok(Some(frame)) => state.accept(frame),
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        }
    };

    for running in std::mem::take(&mut *lock(&state.running)).into_values() {
        running.window.close();
        running.abort.abort();
    }
    lock(&state.sessions).clear();
    lock(&state.watches).clear();
    if let Some(connection) = state.connection.get() {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, connection.close()).await;
    }
    writing.abort();
    result
}

impl State {
    fn accept(self: &Arc<Self>, frame: protocol::Frame) {
        match frame.kind {
            protocol::OPEN | protocol::CALL => {
                let window = Arc::new(Semaphore::new(protocol::STREAM_WINDOW));
                let state = self.clone();
                let task_window = window.clone();
                // Registered under the lock the task takes to unregister itself, so a request that
                // finishes at once cannot leave its entry behind.
                let mut running = lock(&self.running);
                let id = frame.id;
                let task = tokio::spawn(async move { state.run(frame, task_window).await });
                running.insert(
                    id,
                    Running {
                        abort: task.abort_handle(),
                        window,
                    },
                );
            }
            protocol::CANCEL => {
                if let Some(running) = lock(&self.running).remove(&frame.id) {
                    running.window.close();
                    running.abort.abort();
                }
                lock(&self.sessions).remove(&frame.id);
                lock(&self.watches).remove(&frame.id);
            }
            protocol::ACK => {
                if let Some(running) = lock(&self.running).get(&frame.id) {
                    running.window.add_permits(1);
                }
            }
            kind => tracing::warn!(kind, "unknown message"),
        }
    }

    async fn run(self: Arc<Self>, frame: protocol::Frame, window: Arc<Semaphore>) {
        let id = frame.id;
        let result = if frame.kind == protocol::OPEN {
            self.open(&frame.payload).await
        } else {
            self.call(id, &frame.payload, &window).await
        };
        let reply = result
            .and_then(|payload| protocol::frame(id, protocol::OK, &payload))
            .or_else(|error| {
                let payload = encode(&WireError::from(error))?;
                protocol::frame(id, protocol::FAILED, &payload)
            });
        match reply {
            Ok(bytes) => drop(self.outgoing.send(bytes).await),
            Err(error) => tracing::error!(%error, "could not encode a reply"),
        }
        lock(&self.running).remove(&id);
    }

    async fn open(&self, payload: &[u8]) -> Result<Vec<u8>> {
        let config = ConnectionConfig::from(decode::<WireConfig>(payload)?);
        let driver = self
            .registry
            .get(&config.driver)
            .ok_or_else(|| Error::DriverNotFound(config.driver.to_string()))?;
        let connection: Arc<dyn Connection> = driver.connect(&config).await?.into();
        let id = connection.driver_id();
        self.connection
            .set(connection)
            .map_err(|_| Error::Connection("the remote connection is already open".into()))?;
        encode(&id)
    }

    async fn call(&self, id: u64, payload: &[u8], window: &Semaphore) -> Result<Vec<u8>> {
        let (method, args) =
            split_call(payload).ok_or_else(|| Error::Connection("malformed remote call".into()))?;
        let connection = self
            .connection
            .get()
            .ok_or_else(|| Error::Connection("the remote connection is not open".into()))?;
        match method {
            "script_session" => {
                let (database,): (Option<String>,) = decode(args)?;
                let session = connection.script_session(database.as_deref()).await?;
                encode(&self.keep_session(id, session))
            }
            "script_session_for" => {
                let (database, schema): (Option<String>, Option<String>) = decode(args)?;
                let session = connection
                    .script_session_for(database.as_deref(), schema.as_deref())
                    .await?;
                encode(&self.keep_session(id, session))
            }
            "session_execute" => {
                let (session, sql): (u64, String) = decode(args)?;
                let session = self.session(session)?;
                let result = session.lock().await.execute(&sql).await?;
                encode(&result)
            }
            "session_execute_many" => {
                let (session, sql): (u64, String) = decode(args)?;
                let session = self.session(session)?;
                let results = session.lock().await.execute_many(&sql).await?;
                encode(&results)
            }
            "watch" => {
                let (database, spec): (Option<String>, WatchSpec) = decode(args)?;
                let watch = connection.watch(database.as_deref(), &spec).await?;
                let opened = watch.is_some();
                if let Some(watch) = watch {
                    lock(&self.watches).insert(id, Arc::new(AsyncMutex::new(watch)));
                }
                encode(&opened)
            }
            "watch_next" => {
                let (watch,): (u64,) = decode(args)?;
                let watch = lock(&self.watches).get(&watch).cloned();
                let watch = watch.ok_or_else(|| Error::Connection("unknown watch".into()))?;
                let event = watch.lock().await.next().await?;
                encode(&event)
            }
            "stream_table_rows" => {
                let (database, table): (String, String) = decode(args)?;
                self.stream(id, connection.as_ref(), &database, &table, window)
                    .await
            }
            "split_statements" => {
                let (sql,): (String,) = decode(args)?;
                encode(&connection.split_statements(&sql))
            }
            "close" => encode(&connection.close().await?),
            _ => dispatch(connection.as_ref(), method, args).await,
        }
    }

    fn keep_session(&self, id: u64, session: Option<Box<dyn ScriptSession>>) -> bool {
        let opened = session.is_some();
        if let Some(session) = session {
            lock(&self.sessions).insert(id, Arc::new(AsyncMutex::new(session)));
        }
        opened
    }

    fn session(&self, id: u64) -> Result<Shared<dyn ScriptSession>> {
        lock(&self.sessions)
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::Connection("unknown script session".into()))
    }

    /// Send a table's rows in batches, holding the driver back while the client is behind.
    async fn stream(
        &self,
        id: u64,
        connection: &dyn Connection,
        database: &str,
        table: &str,
        window: &Semaphore,
    ) -> Result<Vec<u8>> {
        let runtime = Handle::current();
        let mut batch: Vec<String> = Vec::new();
        let mut bytes = 0;
        let send = |batch: &[String]| -> Result<()> {
            let frame = protocol::frame(id, protocol::ROWS, &encode(batch)?)?;
            // The driver calls back synchronously, so the wait has to block this worker.
            block_in_place(|| {
                runtime.block_on(async {
                    let stopped = || Error::Connection("the row stream was cancelled".into());
                    window.acquire().await.map_err(|_| stopped())?.forget();
                    self.outgoing.send(frame).await.map_err(|_| stopped())
                })
            })
        };
        let total = connection
            .stream_table_rows(database, table, &mut |row| {
                bytes += row.len();
                batch.push(row.to_owned());
                if batch.len() >= BATCH_ROWS || bytes >= BATCH_BYTES {
                    send(&batch)?;
                    batch.clear();
                    bytes = 0;
                }
                Ok(())
            })
            .await?;
        if !batch.is_empty() {
            send(&batch)?;
        }
        encode(&total)
    }
}

fn routine_ref(routine: &Option<(String, RoutineKind)>) -> Option<(&str, RoutineKind)> {
    routine.as_ref().map(|(name, kind)| (name.as_str(), *kind))
}

/// The plain request/response methods of [`Connection`].
async fn dispatch(connection: &dyn Connection, method: &str, args: &[u8]) -> Result<Vec<u8>> {
    match method {
        "list_databases" => encode(&connection.list_databases().await?),
        "list_tables" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_tables(&database).await?)
        }
        "fetch_page" => {
            let (database, table, page): (String, String, PageRequest) = decode(args)?;
            encode(&connection.fetch_page(&database, &table, page).await?)
        }
        "columns" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.columns(&database, &table).await?)
        }
        "page_display_query" => {
            let (database, table, filters, order_by, columns, offset, page_size): (
                String,
                String,
                Vec<FilterNode>,
                Vec<SortColumn>,
                Vec<ColumnInfo>,
                u64,
                u64,
            ) = decode(args)?;
            encode(&connection.page_display_query(
                &database, &table, &filters, &order_by, &columns, offset, page_size,
            ))
        }
        "count_rows" => {
            let (database, table, filter): (String, String, Vec<FilterNode>) = decode(args)?;
            encode(&connection.count_rows(&database, &table, &filter).await?)
        }
        "update_rows" => {
            let (database, table, updates): (String, String, Vec<RowUpdate>) = decode(args)?;
            encode(&connection.update_rows(&database, &table, &updates).await?)
        }
        "insert_rows" => {
            let (database, table, rows): (String, String, Vec<RowInsert>) = decode(args)?;
            encode(&connection.insert_rows(&database, &table, &rows).await?)
        }
        "import_rows" => {
            let (database, table, rows): (String, String, Vec<RowInsert>) = decode(args)?;
            encode(&connection.import_rows(&database, &table, &rows).await?)
        }
        "delete_rows" => {
            let (database, table, keys): (String, String, Vec<RowKey>) = decode(args)?;
            encode(&connection.delete_rows(&database, &table, &keys).await?)
        }
        "row_document" => {
            let (database, table, keys): (String, String, Vec<(String, Option<String>)>) =
                decode(args)?;
            encode(&connection.row_document(&database, &table, &keys).await?)
        }
        "replace_row_document" => {
            let (database, table, keys, document): (
                String,
                String,
                Vec<(String, Option<String>)>,
                String,
            ) = decode(args)?;
            encode(
                &connection
                    .replace_row_document(&database, &table, &keys, &document)
                    .await?,
            )
        }
        "page_documents" => {
            let (database, table, page): (String, String, PageRequest) = decode(args)?;
            encode(&connection.page_documents(&database, &table, page).await?)
        }
        "execute_query" => {
            let (database, sql): (Option<String>, String) = decode(args)?;
            encode(&connection.execute_query(database.as_deref(), &sql).await?)
        }
        "execute_query_many" => {
            let (database, sql): (Option<String>, String) = decode(args)?;
            encode(
                &connection
                    .execute_query_many(database.as_deref(), &sql)
                    .await?,
            )
        }
        "create_database" => {
            let (name, options): (String, DatabaseOptions) = decode(args)?;
            encode(&connection.create_database(&name, &options).await?)
        }
        "create_database_sql" => {
            let (name, options): (String, DatabaseOptions) = decode(args)?;
            encode(&connection.create_database_sql(&name, &options))
        }
        "drop_database" => {
            let (name,): (String,) = decode(args)?;
            encode(&connection.drop_database(&name).await?)
        }
        "drop_table" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.drop_table(&database, &table).await?)
        }
        "empty_table" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.empty_table(&database, &table).await?)
        }
        "truncate_table" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.truncate_table(&database, &table).await?)
        }
        "rename_table" => {
            let (database, table, new_name): (String, String, String) = decode(args)?;
            encode(
                &connection
                    .rename_table(&database, &table, &new_name)
                    .await?,
            )
        }
        "copy_table" => {
            let (database, table, new_name, include_data): (String, String, String, bool) =
                decode(args)?;
            encode(
                &connection
                    .copy_table(&database, &table, &new_name, include_data)
                    .await?,
            )
        }
        "database_options" => {
            let (name,): (String,) = decode(args)?;
            encode(&connection.database_options(&name).await?)
        }
        "database_owners" => encode(&connection.database_owners().await?),
        "server_version" => encode(&connection.server_version().await?),
        "session_count" => encode(&connection.session_count().await?),
        "table_status" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.table_status(&database, &table).await?)
        }
        "table_statuses" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.table_statuses(&database).await?)
        }
        "object_ddl" => {
            let (database, name, is_view): (String, String, bool) = decode(args)?;
            encode(&connection.object_ddl(&database, &name, is_view).await?)
        }
        "list_objects_page" => {
            let (database, cursor, pattern): (String, Option<String>, Option<String>) =
                decode(args)?;
            encode(
                &connection
                    .list_objects_page(&database, cursor.as_deref(), pattern.as_deref())
                    .await?,
            )
        }
        "list_namespaces" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_namespaces(&database).await?)
        }
        "create_object" => {
            let (database, name, spec): (String, String, ObjectCreate) = decode(args)?;
            encode(&connection.create_object(&database, &name, &spec).await?)
        }
        "object_ttl" => {
            let (database, name): (String, String) = decode(args)?;
            encode(&connection.object_ttl(&database, &name).await?)
        }
        "set_object_ttl" => {
            let (database, name, ttl): (String, String, Option<i64>) = decode(args)?;
            encode(&connection.set_object_ttl(&database, &name, ttl).await?)
        }
        "character_sets" => encode(&connection.character_sets().await?),
        "collations" => encode(&connection.collations().await?),
        "alter_database_options" => {
            let (name, original, modified): (String, DatabaseOptions, DatabaseOptions) =
                decode(args)?;
            encode(
                &connection
                    .alter_database_options(&name, &original, &modified)
                    .await?,
            )
        }
        "alter_database_sql" => {
            let (name, original, modified): (String, DatabaseOptions, DatabaseOptions) =
                decode(args)?;
            encode(&connection.alter_database_sql(&name, &original, &modified))
        }
        "list_schemas" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_schemas(&database).await?)
        }
        "create_schema" => {
            let (database, schema): (String, String) = decode(args)?;
            encode(&connection.create_schema(&database, &schema).await?)
        }
        "drop_schema" => {
            let (database, schema): (String, String) = decode(args)?;
            encode(&connection.drop_schema(&database, &schema).await?)
        }
        "column_types" => encode(&connection.column_types()),
        "list_routines" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_routines(&database).await?)
        }
        "list_events" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_events(&database).await?)
        }
        "list_sequences" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_sequences(&database).await?)
        }
        "sequence_details" => {
            let (database, name): (String, String) = decode(args)?;
            encode(&connection.sequence_details(&database, &name).await?)
        }
        "sequence_update_sql" => {
            let (database, original, modified, reset): (String, SequenceInfo, SequenceInfo, bool) =
                decode(args)?;
            encode(&connection.sequence_update_sql(&database, &original, &modified, reset))
        }
        "save_sequence" => {
            let (database, original, modified, reset): (String, SequenceInfo, SequenceInfo, bool) =
                decode(args)?;
            encode(
                &connection
                    .save_sequence(&database, &original, &modified, reset)
                    .await?,
            )
        }
        "backup_object_metadata" => {
            let (database, kind, name): (String, BackupObjectKind, String) = decode(args)?;
            encode(
                &connection
                    .backup_object_metadata(&database, kind, &name)
                    .await?,
            )
        }
        "restore_object" => {
            let (database, object): (String, ObjectDump) = decode(args)?;
            encode(&connection.restore_object(&database, &object).await?)
        }
        "storage_engines" => encode(&connection.storage_engines()),
        "collection_definition" => {
            let (database, collection): (String, String) = decode(args)?;
            encode(
                &connection
                    .collection_definition(&database, &collection)
                    .await?,
            )
        }
        "create_collection" => {
            let (database, definition): (String, CollectionDefinition) = decode(args)?;
            encode(&connection.create_collection(&database, &definition).await?)
        }
        "alter_collection" => {
            let (database, original, definition): (String, String, CollectionDefinition) =
                decode(args)?;
            encode(
                &connection
                    .alter_collection(&database, &original, &definition)
                    .await?,
            )
        }
        "table_schema" => {
            let (database, table): (String, String) = decode(args)?;
            encode(&connection.table_schema(&database, &table).await?)
        }
        "table_schema_sql" => {
            let (database, table, original, modified): (
                String,
                String,
                Option<TableSchema>,
                TableSchema,
            ) = decode(args)?;
            encode(&connection.table_schema_sql(&database, &table, original.as_ref(), &modified))
        }
        "table_schema_trigger_sql" => {
            let (database, table, original, modified): (
                String,
                String,
                Option<TableSchema>,
                TableSchema,
            ) = decode(args)?;
            encode(&connection.table_schema_trigger_sql(
                &database,
                &table,
                original.as_ref(),
                &modified,
            ))
        }
        "table_schema_script" => {
            let (database, table, original, modified): (
                String,
                String,
                Option<TableSchema>,
                TableSchema,
            ) = decode(args)?;
            encode(&connection.table_schema_script(&database, &table, original.as_ref(), &modified))
        }
        "save_table_schema" => {
            let (database, table, original, modified): (
                String,
                String,
                Option<TableSchema>,
                TableSchema,
            ) = decode(args)?;
            encode(
                &connection
                    .save_table_schema(&database, &table, original.as_ref(), &modified)
                    .await?,
            )
        }
        "list_users" => encode(&connection.list_users().await?),
        "roles_supported" => encode(&connection.roles_supported().await),
        "privilege_catalog" => encode(&connection.privilege_catalog()),
        "user_details" => {
            let (user, host): (String, String) = decode(args)?;
            encode(&connection.user_details(&user, &host).await?)
        }
        "user_mappings" => {
            let (user, host): (String, String) = decode(args)?;
            encode(&connection.user_mappings(&user, &host).await?)
        }
        "user_securables" => {
            let (user, host): (String, String) = decode(args)?;
            encode(&connection.user_securables(&user, &host).await?)
        }
        "login_types" => encode(&connection.login_types()),
        "user_edit_sql" => {
            let (edit,): (UserEdit,) = decode(args)?;
            encode(&connection.user_edit_sql(&edit))
        }
        "user_edit_groups" => {
            let (edit,): (UserEdit,) = decode(args)?;
            encode(&connection.user_edit_groups(&edit))
        }
        "save_user" => {
            let (edit,): (UserEdit,) = decode(args)?;
            encode(&connection.save_user(&edit).await?)
        }
        "drop_user" => {
            let (user, host): (String, String) = decode(args)?;
            encode(&connection.drop_user(&user, &host).await?)
        }
        "rename_user" => {
            let (user, host, new_user, new_host): (String, String, String, String) = decode(args)?;
            encode(
                &connection
                    .rename_user(&user, &host, &new_user, &new_host)
                    .await?,
            )
        }
        "authentication_plugins" => encode(&connection.authentication_plugins()),
        "ssl_types" => encode(&connection.ssl_types()),
        "default_privilege_schemas" => encode(&connection.default_privilege_schemas().await?),
        "object_privilege_matrix" => {
            let (database, name): (String, String) = decode(args)?;
            encode(&connection.object_privilege_matrix(&database, &name).await?)
        }
        "set_object_privileges" => {
            let (database, name, rows): (String, String, Vec<ObjectPrivilegeRow>) = decode(args)?;
            encode(
                &connection
                    .set_object_privileges(&database, &name, &rows)
                    .await?,
            )
        }
        "object_privileges_sql" => {
            let (database, name, original, rows): (
                String,
                String,
                Vec<ObjectPrivilegeRow>,
                Vec<ObjectPrivilegeRow>,
            ) = decode(args)?;
            encode(&connection.object_privileges_sql(&database, &name, &original, &rows))
        }
        "list_routine_infos" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_routine_infos(&database).await?)
        }
        "routine_details" => {
            let (database, kind, name): (String, RoutineKind, String) = decode(args)?;
            encode(&connection.routine_details(&database, kind, &name).await?)
        }
        "routine_sql" => {
            let (database, original, edit): (String, Option<(String, RoutineKind)>, RoutineEdit) =
                decode(args)?;
            encode(&connection.routine_sql(&database, routine_ref(&original), &edit))
        }
        "save_routine" => {
            let (database, original, edit): (String, Option<(String, RoutineKind)>, RoutineEdit) =
                decode(args)?;
            encode(
                &connection
                    .save_routine(&database, routine_ref(&original), &edit)
                    .await?,
            )
        }
        "drop_routine" => {
            let (database, kind, name): (String, RoutineKind, String) = decode(args)?;
            encode(&connection.drop_routine(&database, kind, &name).await?)
        }
        "view_details" => {
            let (database, name): (String, String) = decode(args)?;
            encode(&connection.view_details(&database, &name).await?)
        }
        "view_sql" => {
            let (database, original, edit): (String, Option<String>, ViewEdit) = decode(args)?;
            encode(&connection.view_sql(&database, original.as_deref(), &edit))
        }
        "save_view" => {
            let (database, original, edit): (String, Option<String>, ViewEdit) = decode(args)?;
            encode(
                &connection
                    .save_view(&database, original.as_deref(), &edit)
                    .await?,
            )
        }
        "drop_view" => {
            let (database, name): (String, String) = decode(args)?;
            encode(&connection.drop_view(&database, &name).await?)
        }
        "list_extensions" => {
            let (database,): (String,) = decode(args)?;
            encode(&connection.list_extensions(&database).await?)
        }
        "apply_extension" => {
            let (database, change): (String, ExtensionChange) = decode(args)?;
            encode(&connection.apply_extension(&database, &change).await?)
        }
        "extension_sql" => {
            let (database, change): (String, ExtensionChange) = decode(args)?;
            encode(&connection.extension_sql(&database, &change))
        }
        "supports_extension_cascade" => encode(&connection.supports_extension_cascade()),
        _ => Err(Error::Connection(format!("unknown remote method {method}"))),
    }
}
