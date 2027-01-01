use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use futures_util::TryStreamExt;
use rustgrid_core::{
    BackupObjectKind, CellValue, CheckDef, ColumnDef, ColumnInfo, Connection, DatabaseInfo,
    DatabaseOptions, DriverId, ErModel, Error, FilterCondition, FilterConjunction, FilterNode,
    FilterOperator, ForeignKeyDef, IndexColumnDef, IndexDef, ObjectDump, ObjectKind,
    ObjectPrivilegeRow, PageRequest, PrivilegeCatalog, QueryResult, Result, RoutineDetails,
    RoutineEdit, RoutineInfo, RoutineKind, RowInsert, RowUpdate, ScriptSession, SequenceInfo,
    TableInfo, TableOptions, TablePage, TableSchema, TableStatus, TriggerDef, UserAccount,
    UserDetails, UserEdit, ViewDetails, ViewEdit, format_member_list, is_member_list_type,
    is_numeric_literal, is_numeric_type, parse_member_list,
};
use sqlx::mysql::{MySqlColumn, MySqlRow};
use sqlx::{
    Acquire, AssertSqlSafe, Column, Either, Executor, Row, SqlSafeStr, Statement, TypeInfo,
    ValueRef,
};
use sqlx::{MySql, MySqlConnection, MySqlPool, pool::PoolConnection};

use crate::driver::is_unknown_system_variable;
use crate::engine::Engine;

pub struct MysqlConnection {
    pub(crate) pool: MySqlPool,
    /// Which MySQL-protocol engine (MySQL, MariaDB or StarRocks) this connection targets.
    pub(crate) engine: Engine,
    /// Whether `INFORMATION_SCHEMA.COLUMNS` has `GENERATION_EXPRESSION` (MySQL 5.7.6+ / MariaDB
    /// 10.2+). Older servers reject the whole column query with `1054`, so the first failure flips
    /// this off and later schema loads leave the column out instead of failing again.
    generation_expression: AtomicBool,
    /// Whether `INFORMATION_SCHEMA.REFERENTIAL_CONSTRAINTS` exists (MySQL 5.1.10+). Older servers
    /// reject the foreign-key query with `1109`, so the first failure flips this off and later
    /// schema loads read the keys from `KEY_COLUMN_USAGE` and their rules from the DDL.
    pub(crate) referential_constraints: AtomicBool,
    /// `true` once a catalog query was rejected with `1047 ER_UNKNOWN_COM_ERROR`. MySQL-protocol
    /// middlewares (UDAL/TeleDB DBProxy, MyCAT, ...) run their own SQL parser and can refuse
    /// server-side prepares altogether, so this session then runs every generated statement
    /// through the text protocol (and reads the catalog with the classic `SHOW` statements).
    text_protocol: Arc<AtomicBool>,
    /// `true` once a statement was rejected with `1046 ER_NO_DB_ERROR` ("No database selected").
    /// MySQL-protocol middlewares (UDAL/TeleDB DBProxy) parse and route each statement themselves
    /// and refuse it while their session has no current database — even a fully qualified
    /// `information_schema` query. Once seen, every database-scoped statement selects its
    /// database on the session first (`USE`).
    needs_database: Arc<AtomicBool>,
    /// `true` once the server was identified as MyCat: SQL sent on the connection is rewritten
    /// to avoid MyCat's DDL table-name parser and schema-qualifier limitations (issue #160).
    mycat: Arc<AtomicBool>,
    /// `true` once a catalog query was rejected because the server (or the account) has no usable
    /// `INFORMATION_SCHEMA`: MySQL-compatible middlewares such as OceanBase/MyCat and a few
    /// restricted cloud accounts answer `1049 Unknown database 'information_schema'` (issue #91).
    /// Every catalog read then uses the classic `SHOW` statements, exactly as Navicat browses the
    /// same server. It is independent of [`Self::text_protocol`]: such a server still accepts
    /// prepared statements for user tables.
    catalog_via_show: AtomicBool,
    /// `true` on servers whose `INFORMATION_SCHEMA` predates MySQL 8.0's data dictionary (MySQL
    /// 5.x and MariaDB). There the optimizer only restricts a catalog read to one schema when the
    /// schema name is a literal in the statement; a prepared `WHERE table_schema = ?` opens every
    /// schema on the server, which on an instance with thousands of schemas looks like an endless
    /// load (issue #139). Catalog reads on these servers therefore use the text protocol with
    /// literal names, or the classic `SHOW` statements, exactly as Navicat does.
    legacy_catalog: Arc<AtomicBool>,
    /// The tunnel forwarding this connection, kept alive for as long as the connection is.
    _tunnel: Option<rustgrid_tunnel::Tunnel>,
    /// The configured per-statement timeout in seconds, when the session applied one. A full-table
    /// backup suspends it while streaming rows, so the server does not cut the dump off mid-stream.
    query_timeout: Option<u64>,
}

impl MysqlConnection {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: MySqlPool,
        engine: Engine,
        tunnel: Option<rustgrid_tunnel::Tunnel>,
        text_protocol: Arc<AtomicBool>,
        needs_database: Arc<AtomicBool>,
        mycat: Arc<AtomicBool>,
        legacy_catalog: Arc<AtomicBool>,
        query_timeout: Option<u64>,
    ) -> Self {
        Self {
            pool,
            engine,
            generation_expression: AtomicBool::new(true),
            referential_constraints: AtomicBool::new(true),
            text_protocol,
            needs_database,
            mycat,
            catalog_via_show: AtomicBool::new(false),
            legacy_catalog,
            _tunnel: tunnel,
            query_timeout,
        }
    }

    /// Whether this session already met a server that rejects server-side prepares (a
    /// MySQL-protocol proxy): every generated statement is rendered for the text protocol instead.
    pub(crate) fn text_protocol(&self) -> bool {
        self.text_protocol.load(Ordering::Relaxed)
    }

    /// Which MySQL-protocol engine (MySQL, MariaDB or StarRocks) this connection reaches.
    pub(crate) fn engine_kind(&self) -> Engine {
        self.engine
    }

    /// Mark the pool for the text protocol after a prepared catalog query failed. A proxy that
    /// rejects server-side prepares also insists on a current database before it routes a catalog
    /// statement, so it gets the current-database treatment too; a server that only lacks
    /// prepared statements (OceanBase with `_ob_enable_prepared_statement` off) keeps normal
    /// qualified names. MyCat 1.5.x rejects every prepare with `1047 Prepare unsupported!` but
    /// still acts as a proxy: without a current database it answers `3000 No MyCAT Database
    /// selected` to metadata and DDL statements.
    fn mark_text_protocol_for(&self, error: &sqlx::Error) {
        self.text_protocol.store(true, Ordering::Relaxed);
        if is_mycat_prepare_unsupported(error) {
            self.mark_mycat();
        } else if !is_prepare_unsupported_error(error) {
            self.mark_needs_database();
        }
    }

    /// Whether the server is MyCat (detected from its greeting/version or from its
    /// `Prepare unsupported!` reply).
    fn mycat(&self) -> bool {
        self.mycat.load(Ordering::Relaxed)
    }

    fn mark_mycat(&self) {
        self.mycat.store(true, Ordering::Relaxed);
        self.needs_database.store(true, Ordering::Relaxed);
        self.text_protocol.store(true, Ordering::Relaxed);
    }

    /// Rewrite SQL for MyCat's parser: collapse whitespace outside literals/comments and drop
    /// the selected logical schema qualifier. Every path that sends user-visible SQL or DDL
    /// passes through this when [`Self::mycat`] is set.
    fn sql_for_server(&self, database: Option<&str>, sql: &str) -> String {
        if self.mycat() {
            mycat_sql(sql, database)
        } else {
            sql.to_string()
        }
    }

    /// Whether this session already met a middleware that rejects statements while it has no
    /// current database: every database-scoped operation then selects its database first.
    fn needs_database(&self) -> bool {
        self.needs_database.load(Ordering::Relaxed)
    }

    fn mark_needs_database(&self) {
        self.needs_database.store(true, Ordering::Relaxed);
    }

    /// Whether this session already met a server that cannot read `INFORMATION_SCHEMA` for the
    /// logged-in account: every catalog read then uses `SHOW` (issue #91).
    pub(crate) fn catalog_via_show(&self) -> bool {
        self.catalog_via_show.load(Ordering::Relaxed)
    }

    fn mark_catalog_via_show(&self) {
        self.catalog_via_show.store(true, Ordering::Relaxed);
    }

    /// Whether the server's `INFORMATION_SCHEMA` needs literal schema names to stay restricted
    /// to the requested schema (MySQL before 8.0, MariaDB), rather than prepared `?` binds.
    fn legacy_catalog(&self) -> bool {
        self.legacy_catalog.load(Ordering::Relaxed)
    }

    /// Remember a rejected `information_schema` catalog query and report whether the caller should
    /// retry it with a `SHOW` statement.
    fn note_information_schema_error(&self, error: &sqlx::Error) -> bool {
        if is_information_schema_error(error) {
            self.mark_catalog_via_show();
            true
        } else {
            false
        }
    }

    /// Acquire one pooled connection for an operation on `database`, selecting the database first
    /// when a middleware already demanded one (see [`Self::needs_database`]).
    pub(crate) async fn database_connection(
        &self,
        database: &str,
    ) -> Result<PoolConnection<MySql>> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;
        if self.needs_database() {
            connection
                .select_database(database)
                .await
                .map_err(map_query_error)?;
        }
        Ok(connection)
    }

    /// A pooled connection for server-level metadata (`SHOW CHARACTER SET` / `SHOW COLLATION`).
    /// MySQL-protocol proxies such as MyCat require a current schema even for these statements
    /// and otherwise answer `3000 No MyCAT Database selected`, so when the session needs a
    /// database select any visible logical schema first.
    async fn metadata_connection(&self) -> Result<PoolConnection<MySql>> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;
        if self.needs_database() {
            let databases = sqlx::raw_sql("SHOW DATABASES")
                .fetch_all(&mut *connection)
                .await
                .map_err(map_query_error)?;
            let database = databases.into_iter().find_map(|row| {
                row.try_get::<String, _>(0)
                    .ok()
                    .filter(|name| !name.is_empty())
            });
            if let Some(database) = database {
                connection
                    .select_database(&database)
                    .await
                    .map_err(map_query_error)?;
            }
        }
        Ok(connection)
    }

    /// The table's columns for encoding edits (a `BIT` value cannot be bound as a string), or an
    /// empty list when the catalog read fails: a write still goes through as before instead of
    /// being refused by an optional metadata lookup.
    async fn write_columns(&self, database: &str, table: &str) -> Vec<ColumnInfo> {
        self.columns(database, table).await.unwrap_or_default()
    }

    /// The table reference to use in a generated statement.
    ///
    /// A proxy that routes every statement itself (UDAL) maps the **unqualified** table name
    /// through the selected logical schema. A qualified `<logical-schema>.<table>` is treated as
    /// a physical database name and bypasses that mapping — `TEST.users` reads the backend
    /// `TEST` database instead of the schema's real `UDAL_TEST`. Once such a proxy selected the
    /// database on the session ([`Self::needs_database`]), generated statements therefore keep
    /// the table unqualified, exactly like Navicat.
    fn table_ref(&self, database: &str, table: &str) -> String {
        if self.needs_database() {
            quote_identifier(table)
        } else {
            format!("{}.{}", quote_identifier(database), quote_identifier(table))
        }
    }

    /// The table designer's model for a proxy that maps **unqualified** names through the logical
    /// schema. `INFORMATION_SCHEMA` filtered by the logical name inspects the physical database
    /// of that name — or nothing at all when the shards are named differently — so read the
    /// logical table with `SHOW FULL COLUMNS`, `SHOW INDEX` and `SHOW TABLE STATUS` instead.
    ///
    /// Foreign keys, checks and triggers stay empty: the open-source DBProxy forbids DDL and does
    /// not expose the logical catalog for them, and the designer cannot save there anyway.
    async fn table_schema_via_show(&self, database: &str, table: &str) -> Result<TableSchema> {
        let qualified = quote_identifier(table);

        let column_result = self
            .execute_query(
                Some(database),
                &format!("SHOW FULL COLUMNS FROM {qualified}"),
            )
            .await?;
        let mut columns = Vec::with_capacity(column_result.rows.len());
        for row in &column_result.rows {
            let name = show_text(row, 0).unwrap_or_default();
            let raw_type = show_text(row, 1).unwrap_or_default();
            let collation = show_text(row, 2).unwrap_or_default();
            let nullable = show_text(row, 3).is_some_and(|value| value.eq_ignore_ascii_case("YES"));
            let key = show_text(row, 4).unwrap_or_default();
            let default = match row.get(5) {
                Some(CellValue::Text(value)) if value.is_empty() => "''".to_string(),
                Some(CellValue::Text(value)) => value.clone(),
                _ => String::new(),
            };
            let extra = show_text(row, 6).unwrap_or_default();
            let comment = show_text(row, 8).unwrap_or_default();

            let (data_type, length, decimals, unsigned, zerofill) =
                parse_show_column_type(&raw_type);
            let extra_lower = extra.to_ascii_lowercase();
            let on_update = extra_lower
                .find("on update")
                .map(|index| extra[index..].trim().to_string())
                .unwrap_or_default();
            let charset = collation
                .split_once('_')
                .map(|(charset, _)| charset.to_string())
                .unwrap_or_default();

            columns.push(ColumnDef {
                name,
                data_type,
                length,
                decimals,
                nullable,
                default,
                primary_key: key.eq_ignore_ascii_case("PRI"),
                auto_increment: extra_lower.contains("auto_increment"),
                identity: String::new(),
                identity_start: String::new(),
                identity_increment: String::new(),
                unsigned,
                zerofill,
                sparse: false,
                comment,
                charset,
                collation,
                extra: on_update,
                generated: String::new(),
                stored: extra_lower.contains("stored"),
            });
        }

        let index_result = self
            .execute_query(Some(database), &format!("SHOW INDEX FROM {qualified}"))
            .await?;
        let mut indexes: Vec<IndexDef> = Vec::new();
        for row in &index_result.rows {
            let name = show_text(row, 2).unwrap_or_default();
            let non_unique = show_text(row, 1).unwrap_or_else(|| "1".to_string());
            let index_column = show_text(row, 4).map(|column| IndexColumnDef {
                name: column,
                descending: show_text(row, 5).is_some_and(|value| value.eq_ignore_ascii_case("D")),
                prefix_length: show_text(row, 7).unwrap_or_default(),
            });
            if let Some(existing) = indexes.iter_mut().find(|index| index.name == name) {
                if let Some(column) = index_column {
                    existing.columns.push(column);
                }
            } else {
                indexes.push(IndexDef {
                    name: name.clone(),
                    columns: index_column.into_iter().collect(),
                    unique: non_unique == "0",
                    primary: name.eq_ignore_ascii_case("PRIMARY"),
                    index_type: show_text(row, 10).unwrap_or_default(),
                    comment: show_text(row, 12)
                        .or_else(|| show_text(row, 11))
                        .unwrap_or_default(),
                });
            }
        }

        let status = self.table_status(database, table).await.unwrap_or_default();
        let collation = status.collation.unwrap_or_default();
        let charset = collation
            .split_once('_')
            .map(|(charset, _)| charset.to_string())
            .unwrap_or_default();
        let options = TableOptions {
            engine: status.engine.unwrap_or_default(),
            charset,
            collation,
            comment: status.comment.unwrap_or_default(),
            auto_increment: status
                .auto_increment
                .map(|value| value.to_string())
                .unwrap_or_default(),
        };

        Ok(TableSchema {
            columns,
            indexes,
            unique_keys: Vec::new(),
            checks: Vec::new(),
            foreign_keys: Vec::new(),
            triggers: Vec::new(),
            options,
        })
    }

    /// Run a prepared query on `connection`. A middleware that answers `1046 ER_NO_DB_ERROR`
    /// ("No database selected") gets the database selected on that session and the statement
    /// retried once; the middleware is remembered, so later operations select the database up
    /// front instead of paying for a failed attempt first.
    async fn prepared_rows(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        sql: &str,
        binds: &[&str],
        retry: bool,
    ) -> std::result::Result<Vec<MySqlRow>, sqlx::Error> {
        let build = || {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()));
            for bind in binds {
                query = query.bind(*bind);
            }
            query
        };

        let rows = build().fetch_all(&mut *connection).await;

        // A server may reject server-side prepares (OceanBase 3.x keeps
        // `_ob_enable_prepared_statement` off by default). Retry the same statement as text on
        // the pinned connection and keep the pool on the text protocol (issue #62).
        if let Err(error) = &rows
            && is_prepare_unsupported_error(error)
        {
            self.text_protocol.store(true, Ordering::Relaxed);
            if is_mycat_prepare_unsupported(error) {
                // MyCat is a proxy: select the database on this pinned session before the text
                // retry, and remember it for later checkouts (otherwise metadata/DDL answers
                // `3000 No MyCAT Database selected`).
                self.mark_mycat();
                connection.select_database(database).await?;
            }
            let values: Vec<BoundValue> = binds.iter().map(|bind| BoundValue::Text(bind)).collect();
            let sql = text_statement(sql, &values);
            return sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .fetch_all(&mut *connection)
                .await;
        }

        if matches!(&rows, Err(error) if is_no_database_error(error)) {
            self.mark_needs_database();
            if retry {
                connection.select_database(database).await?;
                return build().fetch_all(&mut *connection).await;
            }
        }
        rows
    }

    /// Run a text statement on `connection`. A middleware that answers `1046 ER_NO_DB_ERROR`
    /// ("No database selected") — even to a `SHOW` — gets the database selected and the statement
    /// retried once, like [`Self::prepared_rows`].
    async fn text_rows(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        sql: String,
    ) -> Result<Vec<MySqlRow>> {
        let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
            .fetch_all(&mut *connection)
            .await;
        let rows = match rows {
            Err(error) if is_no_database_error(&error) => {
                self.mark_needs_database();
                connection
                    .select_database(database)
                    .await
                    .map_err(map_query_error)?;
                sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                    .fetch_all(&mut *connection)
                    .await
            }
            rows => rows,
        };
        rows.map_err(map_query_error)
    }

    /// Run one metadata query with the protocol the session has settled on. A MySQL-protocol
    /// proxy (UDAL) accepts text statements after the database is selected but rewrites some
    /// prepared catalog queries; Navicat and DBX read all table metadata over the text protocol.
    pub(crate) async fn metadata_rows(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        sql: &str,
        binds: &[&str],
    ) -> Result<Vec<MySqlRow>> {
        if self.needs_database() || self.text_protocol() || self.legacy_catalog() {
            let values: Vec<BoundValue> = binds.iter().map(|bind| BoundValue::Text(bind)).collect();
            let sql = text_statement(sql, &values);
            self.text_rows(connection, database, sql).await
        } else {
            let rows = self
                .prepared_rows(connection, database, sql, binds, true)
                .await;
            match rows {
                Err(error) if is_prepare_unsupported_error(&error) => {
                    // A server that only lacks server-side prepares (OceanBase 3.x) keeps normal
                    // qualified names; retry this catalog read over the text protocol and use it
                    // for the rest of the pool (issue #62). MyCat needs a current database first.
                    self.text_protocol.store(true, Ordering::Relaxed);
                    if is_mycat_prepare_unsupported(&error) {
                        self.mark_mycat();
                        connection
                            .select_database(database)
                            .await
                            .map_err(map_query_error)?;
                    }
                    let values: Vec<BoundValue> =
                        binds.iter().map(|bind| BoundValue::Text(bind)).collect();
                    let sql = text_statement(sql, &values);
                    self.text_rows(connection, database, sql).await
                }
                rows => rows.map_err(map_query_error),
            }
        }
    }

    /// The `INFORMATION_SCHEMA.COLUMNS` rows of one table, ordered by position. `with_generation`
    /// adds `generation_expression`, which only MySQL 5.7.6+ and MariaDB 10.2+ report.
    async fn schema_column_rows(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        table: &str,
        with_generation: bool,
    ) -> Result<Vec<MySqlRow>> {
        let expression = if with_generation {
            ", generation_expression"
        } else {
            ""
        };
        let sql = format!(
            "SELECT column_name, data_type, column_type, is_nullable, column_default, extra, \
                    column_key, column_comment, character_set_name, collation_name, \
                    character_maximum_length, numeric_precision, numeric_scale{expression} \
             FROM information_schema.columns \
             WHERE table_schema = ? AND table_name = ? \
             ORDER BY ordinal_position"
        );
        self.metadata_rows(connection, database, &sql, &[database, table])
            .await
    }

    async fn scalar_u64(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        sql: String,
        binds: &[BoundValue<'_>],
    ) -> Result<u64> {
        let row = if self.text_protocol() {
            // A proxy that rejected the catalog's prepared statements rejects every
            // COM_STMT_PREPARE, so the count runs as one text statement.
            let sql = text_statement(&sql, binds);
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .fetch_one(&mut *connection)
                .await
                .map_err(map_query_error)?
        } else {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
            for bind in binds {
                match bind {
                    BoundValue::Text(value) | BoundValue::Numeric(value) => {
                        query = query.bind(*value);
                    }
                    BoundValue::Unsigned(value) => query = query.bind(*value),
                    BoundValue::Number(value) => query = query.bind(*value),
                }
            }
            let result = query.fetch_one(&mut *connection).await;
            match result {
                // See `fetch_page`: a server that answers `COM_STMT_PREPARE` with MyCat's
                // `1047 - Prepare unsupported!` gets the statement re-run as text.
                Err(error) if is_prepare_unsupported_error(&error) => {
                    self.text_protocol.store(true, Ordering::Relaxed);
                    if is_mycat_prepare_unsupported(&error) {
                        self.mark_mycat();
                        if !database.is_empty() {
                            connection
                                .select_database(database)
                                .await
                                .map_err(map_query_error)?;
                        }
                    }
                    let sql = text_statement(&sql, binds);
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                        .fetch_one(&mut *connection)
                        .await
                }
                result => result,
            }
            .map_err(map_query_error)?
        };

        if let Ok(value) = row.try_get::<i64, _>(0) {
            return Ok(value.max(0) as u64);
        }

        if let Ok(value) = row.try_get::<u64, _>(0) {
            return Ok(value);
        }

        Err(Error::Query("unexpected COUNT result".to_string()))
    }

    /// Run a table-scoped DDL statement (`DROP TABLE` / `TRUNCATE TABLE`) through the text
    /// protocol, which MySQL requires for DDL.
    async fn run_table_ddl(&self, verb: &str, database: &str, table: &str) -> Result<()> {
        let sql = format!("{verb} {}", self.table_ref(database, table));
        let mut connection = self.database_connection(database).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *connection)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    /// The `CREATE` statement an engine's `SHOW CREATE <verb>` reports, e.g. `SHOW CREATE TABLE`.
    /// The DDL lives in the result column whose name starts with "Create" (or contains
    /// "Statement" for `SHOW CREATE TRIGGER`).
    async fn show_create(&self, database: &str, name: &str, verb: &str) -> Result<String> {
        let sql = format!("SHOW CREATE {verb} {}", self.table_ref(database, name));
        let result = self.execute_query(Some(database), &sql).await?;
        let index = result
            .columns
            .iter()
            .position(|column| {
                let name = column.name.to_ascii_lowercase();
                name.contains("create") || name.contains("statement")
            })
            .unwrap_or_else(|| usize::from(result.columns.len() > 1));
        let row = result.rows.into_iter().next().unwrap_or_default();
        match row.into_iter().nth(index) {
            Some(CellValue::Text(text)) => Ok(text),
            Some(other) => Ok(other.as_display()),
            None => Err(Error::Query(format!(
                "SHOW CREATE {verb} returned no result"
            ))),
        }
    }

    /// The metadata of a table for a backup: `CREATE TABLE`, column names and trigger DDL. Its
    /// rows are streamed separately by `stream_table_rows`.
    async fn table_metadata(&self, database: &str, table: &str) -> Result<ObjectDump> {
        let ddl = self.show_create(database, table, "TABLE").await?;
        let fields: Vec<String> = self
            .columns(database, table)
            .await?
            .into_iter()
            .map(|column| column.name)
            .collect();

        let mut trigger_ddl = Vec::new();
        let mut references = Vec::new();
        if let Ok(schema) = self.table_schema(database, table).await {
            for foreign_key in &schema.foreign_keys {
                references.push(if foreign_key.referenced_schema.trim().is_empty() {
                    foreign_key.referenced_table.clone()
                } else {
                    format!(
                        "{}.{}",
                        foreign_key.referenced_schema.trim(),
                        foreign_key.referenced_table
                    )
                });
            }
            for trigger in &schema.triggers {
                if let Ok(ddl) = self.show_create(database, &trigger.name, "TRIGGER").await {
                    trigger_ddl.push(ddl);
                }
            }
        }

        Ok(ObjectDump {
            name: table.to_string(),
            kind: BackupObjectKind::Table,
            ddl,
            drop_ddl: format!("DROP TABLE IF EXISTS {}", quote_identifier(table)),
            references,
            fields,
            trigger_ddl,
            rows: Vec::new(),
        })
    }

    /// The table list through `SHOW FULL TABLES`, which MySQL-protocol proxies translate without
    /// touching `INFORMATION_SCHEMA`. A view's updatability only exists in
    /// `INFORMATION_SCHEMA.VIEWS` (rejected by those proxies), so it stays `false` here.
    async fn list_tables_via_show(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
    ) -> Result<Vec<TableInfo>> {
        // MyCat keeps the qualified form used before the early MyCat detection was added:
        // an unqualified SHOW FULL TABLES broadcasts across its dataNodes and can return the
        // same table more than once. The duplicate filter below remains as a fallback.
        let sql = if self.needs_database() && !self.mycat() {
            "SHOW FULL TABLES".to_string()
        } else {
            format!("SHOW FULL TABLES FROM {}", quote_identifier(database))
        };
        let rows = self.text_rows(connection, database, sql).await?;

        let mut tables = Vec::with_capacity(rows.len());
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            // MyCat can route `SHOW FULL TABLES` to several dataNodes and return the same table
            // row more than once; the tree lists objects by name, so keep the first occurrence.
            if !seen.insert(name.clone()) {
                continue;
            }
            let table_type: String = row.try_get(1).map_err(map_query_error)?;
            let kind = if table_type.eq_ignore_ascii_case("VIEW") {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            tables.push(TableInfo {
                name,
                kind,
                updatable: false,
            });
        }
        tables.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(tables)
    }

    /// The pre-8.0 catalog path: `SHOW FULL TABLES` reads only the one database (MySQL 5.7's
    /// `INFORMATION_SCHEMA` join is catastrophic on an instance with thousands of schemas), and
    /// the views' updatability comes from a text `information_schema.views` read whose schema
    /// name is a literal, so the optimizer still restricts it to that database.
    async fn list_tables_legacy(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
    ) -> Result<Vec<TableInfo>> {
        let mut tables = self.list_tables_via_show(connection, database).await?;
        if !tables.iter().any(|table| table.kind == ObjectKind::View) {
            return Ok(tables);
        }
        let sql = text_statement(
            "SELECT table_name, is_updatable FROM information_schema.views \
             WHERE table_schema = ?",
            &[BoundValue::Text(database)],
        );
        let rows = match self.text_rows(connection, database, sql).await {
            Ok(rows) => rows,
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                return Ok(tables);
            }
            // Updatability is optional detail for the view list; never fail the listing over it.
            Err(_) => return Ok(tables),
        };
        for table in &mut tables {
            if table.kind != ObjectKind::View {
                continue;
            }
            let updatable = rows.iter().any(|row| {
                let name: Option<String> = row.try_get(0).ok();
                let updatable: Option<String> = row.try_get(1).ok().flatten();
                name.as_deref() == Some(table.name.as_str())
                    && updatable.is_some_and(|value| value.eq_ignore_ascii_case("YES"))
            });
            table.updatable = updatable;
        }
        Ok(tables)
    }

    /// The columns through `SHOW FULL COLUMNS`, the form proxies translate themselves. Its `Type`
    /// is `column_type` (length/unsigned included), and `Extra` carries the auto-increment and
    /// generated markers the catalog query reads from `EXTRA`.
    async fn columns_via_show(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
        table: &str,
    ) -> Result<Vec<ColumnInfo>> {
        let sql = if self.needs_database() {
            format!("SHOW FULL COLUMNS FROM {}", quote_identifier(table))
        } else {
            format!(
                "SHOW FULL COLUMNS FROM {}.{}",
                quote_identifier(database),
                quote_identifier(table)
            )
        };
        let rows = self.text_rows(connection, database, sql).await?;

        let mut columns = Vec::with_capacity(rows.len());
        for row in rows {
            let cell = |name: &str| -> Option<String> {
                row.columns()
                    .iter()
                    .position(|column| column.name().eq_ignore_ascii_case(name))
                    .and_then(|index| row.try_get::<Option<String>, _>(index).ok().flatten())
            };
            let extra = cell("Extra").unwrap_or_default().to_ascii_lowercase();
            let tokens: Vec<&str> = extra.split_whitespace().collect();
            columns.push(ColumnInfo {
                name: cell("Field").unwrap_or_default(),
                data_type: cell("Type").unwrap_or_default(),
                nullable: cell("Null").is_some_and(|value| value.eq_ignore_ascii_case("YES")),
                primary_key: cell("Key").is_some_and(|value| value.eq_ignore_ascii_case("PRI")),
                auto_increment: tokens.contains(&"auto_increment"),
                generated: tokens
                    .iter()
                    .any(|token| matches!(*token, "virtual" | "stored" | "persistent")),
                comment: cell("Comment").unwrap_or_default(),
            });
        }
        Ok(columns)
    }

    /// The `INFORMATION_SCHEMA.TABLES` overview used when the server answers that catalog.
    async fn table_statuses_from_catalog(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
    ) -> std::result::Result<Vec<(String, TableStatus)>, sqlx::Error> {
        let rows = self
            .prepared_rows(
                connection,
                database,
                "SELECT table_name, engine, table_rows, auto_increment, update_time, data_length, \
                        table_comment \
                 FROM information_schema.tables \
                 WHERE table_schema = ? AND table_type <> 'VIEW' \
                 ORDER BY table_name",
                &[database],
                false,
            )
            .await?;

        let mut statuses = Vec::with_capacity(rows.len());
        for row in &rows {
            let name: String = row.try_get(0)?;
            let engine: Option<String> = row.try_get(1).unwrap_or(None);
            let updated = row
                .try_get::<Option<DateTime<Utc>>, _>(4)
                .ok()
                .flatten()
                .map(|value| value.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string());
            statuses.push((
                name,
                TableStatus {
                    engine,
                    // `information_schema.tables.table_rows` is a catalog estimate. It is never
                    // turned into a real `COUNT(*)`: an all-tables count is one long statement
                    // that holds shared metadata locks and makes concurrent DDL (rename/drop)
                    // wait for the scan to finish.
                    rows: optional_u64(row, 2),
                    auto_increment: optional_u64(row, 3),
                    updated,
                    data_length: optional_u64(row, 5),
                    comment: row.try_get(6).unwrap_or(None),
                    ..TableStatus::default()
                },
            ));
        }
        Ok(statuses)
    }

    /// The same overview through `SHOW TABLE STATUS`, which proxies translate themselves. A proxy
    /// may route it to one shard, so the names are matched against the object list by name.
    async fn table_statuses_via_show(
        &self,
        connection: &mut MySqlConnection,
        database: &str,
    ) -> Result<Vec<(String, TableStatus)>> {
        let sql = if self.needs_database() {
            "SHOW TABLE STATUS".to_string()
        } else {
            format!("SHOW TABLE STATUS FROM {}", quote_identifier(database))
        };
        let rows = self.text_rows(connection, database, sql).await?;
        let mut statuses = Vec::with_capacity(rows.len());
        let mut seen = std::collections::HashSet::new();
        for row in &rows {
            let columns = columns_from_row(row);
            let values: Vec<CellValue> = (0..columns.len())
                .map(|index| decode_cell(row, index))
                .collect();
            let Some(name) = columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case("Name"))
                .and_then(|index| values.get(index))
                .and_then(text_value)
            else {
                continue;
            };
            if !seen.insert(name.clone()) {
                continue;
            }
            statuses.push((name, table_status_from(&columns, &values)));
        }
        Ok(statuses)
    }

    /// One single-column name catalog (`information_schema.routines` / `.events`). A server that
    /// rejected prepares gets a plain text query without `ORDER BY` — some proxies reject sorting
    /// `INFORMATION_SCHEMA` — and the names are ordered here instead.
    async fn catalog_names(
        &self,
        sql: &str,
        order_by: &str,
        database: &str,
    ) -> Result<Vec<String>> {
        let mut connection = self.database_connection(database).await?;
        let mut names: Vec<String> = if self.text_protocol() || self.legacy_catalog() {
            let sql = text_statement(sql, &[BoundValue::Text(database)]);
            let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .fetch_all(&mut *connection)
                .await
                .map_err(map_query_error)?;
            rows.iter()
                .map(|row| row.try_get(0).map_err(map_query_error))
                .collect::<Result<Vec<_>>>()?
        } else {
            let sql = format!("{sql} ORDER BY {order_by}");
            let rows = self
                .prepared_rows(&mut connection, database, &sql, &[database], true)
                .await
                .map_err(map_query_error)?;
            rows.iter()
                .map(|row| row.try_get(0).map_err(map_query_error))
                .collect::<Result<Vec<_>>>()?
        };
        if self.text_protocol() {
            names.sort_by_key(|name| name.to_lowercase());
        }
        Ok(names)
    }

    /// The `Name` column of a `SHOW FUNCTION STATUS` / `SHOW PROCEDURE STATUS` / `SHOW EVENTS`
    /// result.
    async fn show_status_names(&self, sql: &str, database: &str) -> Result<Vec<String>> {
        let mut connection = self.database_connection(database).await?;
        let rows = self
            .text_rows(&mut connection, database, sql.to_string())
            .await?;
        let Some(first) = rows.first() else {
            return Ok(Vec::new());
        };
        let index = first
            .columns()
            .iter()
            .position(|column| {
                column.name().eq_ignore_ascii_case("Name")
                    || column.name().eq_ignore_ascii_case("Event")
            })
            .unwrap_or(1);
        Ok(rows
            .iter()
            .filter_map(|row| row.try_get::<Option<String>, _>(index).ok().flatten())
            .collect())
    }

    /// The text-only database settings metadata a proxy understands. Navicat reads the
    /// `information_schema.SCHEMATA` row; a proxy that rewrites catalog names falls back to
    /// `SHOW CREATE DATABASE`, whose DDL names both settings.
    async fn database_options_via_text(
        &self,
        connection: &mut MySqlConnection,
        name: &str,
    ) -> Result<DatabaseOptions> {
        let sql = text_statement(
            "SELECT default_character_set_name, default_collation_name \
             FROM information_schema.schemata \
             WHERE schema_name = ?",
            &[BoundValue::Text(name)],
        );
        if let Ok(rows) = self.text_rows(connection, name, sql).await
            && let Some(row) = rows.first()
        {
            let charset: String = row.try_get(0).map_err(map_query_error)?;
            let collation: String = row.try_get(1).map_err(map_query_error)?;
            return Ok(DatabaseOptions {
                charset,
                collation,
                ..Default::default()
            });
        }

        self.database_options_via_show(connection, name).await
    }

    /// The settings through `SHOW CREATE DATABASE`, the only catalog-free source for them.
    async fn database_options_via_show(
        &self,
        connection: &mut MySqlConnection,
        name: &str,
    ) -> Result<DatabaseOptions> {
        let sql = format!("SHOW CREATE DATABASE {}", quote_identifier(name));
        let rows = self.text_rows(connection, name, sql).await?;
        let Some(row) = rows.first() else {
            return Err(Error::Query(format!("database {name} does not exist")));
        };
        let ddl = column_text(row, &["Create Database", "Create database"]).unwrap_or_default();
        Ok(database_options_from_ddl(&ddl))
    }

    /// The session count through `SHOW PROCESSLIST`, which a server without a usable
    /// `INFORMATION_SCHEMA` still answers.
    async fn session_count_via_show(&self, connection: &mut MySqlConnection) -> Result<u64> {
        let rows = sqlx::raw_sql("SHOW PROCESSLIST")
            .fetch_all(&mut *connection)
            .await
            .map_err(map_query_error)?;
        Ok(rows.len() as u64)
    }

    /// The character-set names through `SHOW CHARACTER SET` (no `INFORMATION_SCHEMA` needed).
    async fn character_sets_via_show(&self) -> Result<Vec<String>> {
        let mut connection = self.metadata_connection().await?;
        let rows = sqlx::raw_sql("SHOW CHARACTER SET")
            .fetch_all(&mut *connection)
            .await
            .map_err(map_query_error)?;
        let mut names: Vec<String> = rows
            .iter()
            .filter_map(|row| row.try_get::<String, _>(0).ok())
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        Ok(names)
    }

    /// The collation names through `SHOW COLLATION` (no `INFORMATION_SCHEMA` needed).
    async fn collations_via_show(&self) -> Result<Vec<String>> {
        let mut connection = self.metadata_connection().await?;
        let rows = sqlx::raw_sql("SHOW COLLATION")
            .fetch_all(&mut *connection)
            .await
            .map_err(map_query_error)?;
        let mut names: Vec<String> = rows
            .iter()
            .filter_map(|row| row.try_get::<String, _>(0).ok())
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        Ok(names)
    }

    /// Routine names through the `SHOW ... STATUS` commands, which proxies and servers without a
    /// usable `INFORMATION_SCHEMA` still answer (Navicat's identifier cache uses them too).
    async fn routine_names_via_show(&self, database: &str) -> Result<Vec<String>> {
        let mut names = self
            .show_status_names(
                &format!(
                    "SHOW FUNCTION STATUS WHERE Db = {}",
                    quote_literal(database)
                ),
                database,
            )
            .await?;
        names.extend(
            self.show_status_names(
                &format!(
                    "SHOW PROCEDURE STATUS WHERE Db = {}",
                    quote_literal(database)
                ),
                database,
            )
            .await?,
        );
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        Ok(names)
    }
}

/// A pinned MySQL session for running a script statement by statement (see
/// [`rustgrid_core::ScriptSession`]). Holding the `PoolConnection` keeps `SET` statements and
/// `USE` in effect for every statement in the run.
struct MySqlScriptSession {
    connection: PoolConnection<MySql>,
    mycat: bool,
    schema: Option<String>,
}

impl MySqlScriptSession {
    fn sql_for_server(&self, sql: &str) -> String {
        if self.mycat {
            mycat_sql(sql, self.schema.as_deref())
        } else {
            sql.to_string()
        }
    }
}

#[async_trait]
impl ScriptSession for MySqlScriptSession {
    async fn execute(&mut self, sql: &str) -> Result<QueryResult> {
        let sql = self.sql_for_server(sql);
        execute_one(&mut self.connection, &sql).await
    }

    async fn execute_many(&mut self, sql: &str) -> Result<Vec<QueryResult>> {
        let sql = self.sql_for_server(sql);
        fetch_results(&mut self.connection, &sql).await
    }
}

#[async_trait]
impl Connection for MysqlConnection {
    fn driver_id(&self) -> DriverId {
        DriverId::new(self.engine.driver_id())
    }

    /// MySQL's own scanner: top-level semicolons, honouring `'`/`"`/`` ` `` literals, `--`/`#`
    /// line comments and `/* */` block comments.
    fn split_statements(&self, sql: &str) -> Vec<String> {
        split_statements(sql)
    }

    /// Pin one pooled connection for the whole script, so `SET` statements (e.g.
    /// `SET FOREIGN_KEY_CHECKS=0`) and `USE` apply to every statement the caller runs.
    async fn script_session(
        &self,
        database: Option<&str>,
    ) -> Result<Option<Box<dyn ScriptSession>>> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;
        if let Some(database) = database {
            connection
                .select_database(database)
                .await
                .map_err(map_query_error)?;
        }
        Ok(Some(Box::new(MySqlScriptSession {
            connection,
            mycat: self.mycat(),
            schema: database.map(str::to_string),
        })))
    }

    async fn list_databases(&self) -> Result<Vec<DatabaseInfo>> {
        // SHOW is not preparable on every MySQL-protocol server (e.g. StarRocks).
        let rows = sqlx::raw_sql("SHOW DATABASES")
            .fetch_all(&self.pool)
            .await
            .map_err(map_query_error)?;

        let mut databases = Vec::with_capacity(rows.len());
        for row in rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            databases.push(DatabaseInfo { name });
        }
        Ok(databases)
    }

    async fn list_tables(&self, database: &str) -> Result<Vec<TableInfo>> {
        let mut connection = self.database_connection(database).await?;
        if self.text_protocol() || self.catalog_via_show() {
            return self.list_tables_via_show(&mut connection, database).await;
        }
        if self.legacy_catalog() {
            return self.list_tables_legacy(&mut connection, database).await;
        }

        let rows = self
            .prepared_rows(
                &mut connection,
                database,
                "SELECT t.table_name, t.table_type, v.is_updatable \
                 FROM information_schema.tables AS t \
                 LEFT JOIN information_schema.views AS v \
                   ON v.table_schema = t.table_schema AND v.table_name = t.table_name \
                 WHERE t.table_schema = ? \
                 ORDER BY t.table_name",
                &[database],
                false,
            )
            .await;
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) if self.note_information_schema_error(&error) => {
                return self.list_tables_via_show(&mut connection, database).await;
            }
            Err(error) if is_prepare_fallback_error(&error) => {
                self.mark_text_protocol_for(&error);
                connection
                    .select_database(database)
                    .await
                    .map_err(map_query_error)?;
                return self.list_tables_via_show(&mut connection, database).await;
            }
            Err(error) => return Err(map_query_error(error)),
        };

        let mut tables = Vec::with_capacity(rows.len());
        for row in rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            let table_type: String = row.try_get(1).map_err(map_query_error)?;
            let updatable: Option<String> = row.try_get(2).unwrap_or(None);
            let kind = if table_type.eq_ignore_ascii_case("VIEW") {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            tables.push(TableInfo {
                name,
                kind,
                updatable: updatable.is_some_and(|value| value.eq_ignore_ascii_case("YES")),
            });
        }
        Ok(tables)
    }

    async fn columns(&self, database: &str, table: &str) -> Result<Vec<ColumnInfo>> {
        let mut connection = self.database_connection(database).await?;
        if self.text_protocol() || self.catalog_via_show() || self.legacy_catalog() {
            return self
                .columns_via_show(&mut connection, database, table)
                .await;
        }

        // `EXTRA` is a MySQL/MariaDB column. StarRocks' information_schema is only a subset, so it
        // keeps the plain catalog query (it has no auto-increment/generated columns to report).
        let starrocks = self.engine == Engine::StarRocks;
        let sql = if starrocks {
            "SELECT column_name, column_type, is_nullable, column_key, column_comment \
             FROM information_schema.columns \
             WHERE table_schema = ? AND table_name = ? \
             ORDER BY ordinal_position"
        } else {
            "SELECT column_name, column_type, is_nullable, column_key, column_comment, extra \
             FROM information_schema.columns \
             WHERE table_schema = ? AND table_name = ? \
             ORDER BY ordinal_position"
        };
        let rows = self
            .prepared_rows(&mut connection, database, sql, &[database, table], false)
            .await;
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) if self.note_information_schema_error(&error) => {
                return self
                    .columns_via_show(&mut connection, database, table)
                    .await;
            }
            Err(error) if is_prepare_fallback_error(&error) => {
                self.mark_text_protocol_for(&error);
                connection
                    .select_database(database)
                    .await
                    .map_err(map_query_error)?;
                return self
                    .columns_via_show(&mut connection, database, table)
                    .await;
            }
            Err(error) => return Err(map_query_error(error)),
        };

        let mut columns = Vec::with_capacity(rows.len());
        for row in rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            let data_type: String = row.try_get(1).map_err(map_query_error)?;
            let nullable: String = row.try_get(2).map_err(map_query_error)?;
            let key: String = row.try_get(3).map_err(map_query_error)?;
            let comment: String = row.try_get(4).unwrap_or_default();
            let extra = if starrocks {
                String::new()
            } else {
                row.try_get(5).unwrap_or_default()
            };
            let extra = extra.to_ascii_lowercase();
            let tokens: Vec<&str> = extra.split_whitespace().collect();
            columns.push(ColumnInfo {
                name,
                data_type,
                nullable: nullable.eq_ignore_ascii_case("YES"),
                primary_key: key.eq_ignore_ascii_case("PRI"),
                // `AUTO_INCREMENT`; MariaDB reports it in the same `EXTRA` column.
                auto_increment: tokens.contains(&"auto_increment"),
                // Generated columns read `VIRTUAL GENERATED` / `STORED GENERATED` (MariaDB up to
                // 10.1: `VIRTUAL` / `PERSISTENT`). A default expression is `DEFAULT_GENERATED`,
                // one underscore-separated token, so it never matches.
                generated: tokens
                    .iter()
                    .any(|token| matches!(*token, "virtual" | "stored" | "persistent")),
                comment,
            });
        }
        Ok(columns)
    }

    async fn fetch_page(
        &self,
        database: &str,
        table: &str,
        page: PageRequest,
    ) -> Result<TablePage> {
        let columns = self.columns(database, table).await?;
        let mut connection = self.database_connection(database).await?;
        let qualified = self.table_ref(database, table);

        let (where_clause, binds) = filter_clause_with(&page.filter, &columns);
        let count_values: Vec<BoundValue> = binds.iter().map(FilterBind::bound).collect();

        let total_rows = if page.skip_total {
            None
        } else {
            self.scalar_u64(
                &mut connection,
                database,
                format!("SELECT COUNT(*) FROM {qualified}{where_clause}"),
                &count_values,
            )
            .await
            .ok()
        };

        // A page with no sort of its own is ordered by the primary key: MySQL does not promise
        // any order without `ORDER BY`, and a reload after a write (or a new row's insert) then
        // shows the same rows in a different order — "the sorting got shuffled".
        let order = if page.order_by.is_empty() {
            default_order_clause(&columns)
        } else {
            order_clause(&page)
        };
        // StarRocks rejects a bound parameter in LIMIT/OFFSET ("using parameter(?) as limit or
        // offset not supported"). The values are internal page numbers, never user SQL, so write
        // them into the statement for that engine; MySQL/MariaDB keep the prepared form.
        let starrocks = self.engine == Engine::StarRocks;
        let page_sql = if starrocks {
            format!(
                "SELECT * FROM {qualified}{where_clause}{order} LIMIT {} OFFSET {}",
                page.page_size,
                page.offset()
            )
        } else {
            format!("SELECT * FROM {qualified}{where_clause}{order} LIMIT ? OFFSET ?")
        };
        let rows = if self.text_protocol() {
            // The same proxy restriction: every bound statement becomes one text statement with
            // the page's filter values and LIMIT/OFFSET inlined.
            let mut values: Vec<BoundValue> = binds.iter().map(FilterBind::bound).collect();
            if !starrocks {
                values.push(BoundValue::Number(page.page_size as i64));
                values.push(BoundValue::Number(page.offset() as i64));
            }
            let sql = text_statement(&page_sql, &values);
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .fetch_all(&mut *connection)
                .await
                .map_err(map_query_error)?
        } else {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(page_sql.clone()));
            for bind in &binds {
                query = if let Some(bits) = bind.bit {
                    query.bind(bits)
                } else {
                    query.bind(bind.value.clone())
                };
            }
            if !starrocks {
                query = query.bind(page.page_size as i64).bind(page.offset() as i64);
            }
            let result = query.fetch_all(&mut *connection).await;
            match result {
                // MyCat rejects `COM_STMT_PREPARE` with `1047 - Prepare unsupported!` (issue
                // #160). Switch the pool to the text protocol and run this page as one text
                // statement, just like the proxy path above.
                Err(error) if is_prepare_unsupported_error(&error) => {
                    self.text_protocol.store(true, Ordering::Relaxed);
                    if is_mycat_prepare_unsupported(&error) {
                        self.mark_mycat();
                        connection
                            .select_database(database)
                            .await
                            .map_err(map_query_error)?;
                    }
                    let mut values: Vec<BoundValue> = binds.iter().map(FilterBind::bound).collect();
                    if !starrocks {
                        values.push(BoundValue::Number(page.page_size as i64));
                        values.push(BoundValue::Number(page.offset() as i64));
                    }
                    let sql = text_statement(&page_sql, &values);
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                        .fetch_all(&mut *connection)
                        .await
                }
                result => result,
            }
            .map_err(map_query_error)?
        };

        let kinds = rows.first().map(cell_kinds).unwrap_or_default();
        let mut decoded = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut values = Vec::with_capacity(columns.len());
            for index in 0..columns.len() {
                values.push(decode_cell_typed(
                    row,
                    index,
                    kinds.get(index).copied().unwrap_or(CellKind::Raw),
                ));
            }
            decoded.push(values);
        }

        Ok(TablePage {
            columns,
            rows: decoded,
            page: page.page,
            page_size: page.page_size,
            total_rows,
        })
    }

    async fn count_rows(
        &self,
        database: &str,
        table: &str,
        filter: &[FilterNode],
    ) -> Result<Option<u64>> {
        let qualified = self.table_ref(database, table);
        let (where_clause, binds) = if filter.is_empty() {
            (String::new(), Vec::new())
        } else {
            let columns = self.columns(database, table).await?;
            filter_clause_with(filter, &columns)
        };
        let values: Vec<BoundValue> = binds.iter().map(FilterBind::bound).collect();
        let mut connection = self.database_connection(database).await?;
        let total = self
            .scalar_u64(
                &mut connection,
                database,
                format!("SELECT COUNT(*) FROM {qualified}{where_clause}"),
                &values,
            )
            .await?;
        Ok(Some(total))
    }

    async fn update_rows(&self, database: &str, table: &str, updates: &[RowUpdate]) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }

        let columns = self.write_columns(database, table).await;

        // StarRocks rejects prepared INSERT/UPDATE/DELETE (`1295 ... not supported in the
        // prepared statement protocol yet`), and a MySQL-protocol proxy can refuse server-side
        // prepares altogether. Run each row as a plain text statement for both: the values are
        // already decoded cell strings, so quoting them is safe and keeps the same semantics.
        // The first prepared attempt can itself discover such a proxy (MyCat answers
        // `1047 - Prepare unsupported!`): the transaction is rolled back and the batch is
        // replayed through the text branch below (issue #160).
        for _attempt in 0..2 {
            let qualified = self.table_ref(database, table);
            if self.engine == Engine::StarRocks || self.text_protocol() {
                let mut connection = self.database_connection(database).await?;
                for update in updates {
                    if update.set.is_empty() {
                        continue;
                    }
                    let set_clause = update
                        .set
                        .iter()
                        .map(|(column, value)| {
                            format!(
                                "{} = {}",
                                quote_identifier(column),
                                edit_value_sql(value, is_bit_column(&columns, column))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let where_clause = if update.keys.is_empty() {
                        "1 = 1".to_string()
                    } else {
                        update
                            .keys
                            .iter()
                            .map(|(column, value)| match value {
                                Some(_) => {
                                    format!(
                                        "{} = {}",
                                        quote_identifier(column),
                                        edit_value_sql(value, is_bit_column(&columns, column))
                                    )
                                }
                                None => format!("{} IS NULL", quote_identifier(column)),
                            })
                            .collect::<Vec<_>>()
                            .join(" AND ")
                    };
                    let sql = format!("UPDATE {qualified} SET {set_clause} WHERE {where_clause}");
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                        .execute(&mut *connection)
                        .await
                        .map_err(map_query_error)?;
                }
                return Ok(());
            }

            let mut connection = self.database_connection(database).await?;
            let mut transaction = connection.begin().await.map_err(map_query_error)?;
            let mut retry_text = false;

            for update in updates {
                if update.set.is_empty() {
                    continue;
                }

                let set_clause = update
                    .set
                    .iter()
                    .map(|(column, _)| format!("{} = ?", quote_identifier(column)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let where_clause = if update.keys.is_empty() {
                    "1 = 1".to_string()
                } else {
                    update
                        .keys
                        .iter()
                        .map(|(column, value)| match value {
                            Some(_) => format!("{} = ?", quote_identifier(column)),
                            None => format!("{} IS NULL", quote_identifier(column)),
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ")
                };
                let sql = format!("UPDATE {qualified} SET {set_clause} WHERE {where_clause}");

                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for (column, value) in &update.set {
                    query = match edit_bind(value, is_bit_column(&columns, column)) {
                        EditBind::Null => query.bind(Option::<String>::None),
                        EditBind::Bit(bits) => query.bind(bits),
                        EditBind::Text(text) => query.bind(text),
                    };
                }
                for (column, value) in &update.keys {
                    match edit_bind(value, is_bit_column(&columns, column)) {
                        EditBind::Null => {}
                        EditBind::Bit(bits) => query = query.bind(bits),
                        EditBind::Text(text) => query = query.bind(text),
                    }
                }
                match query.execute(&mut *transaction).await {
                    Ok(_) => {}
                    Err(error) if is_prepare_unsupported_error(&error) => {
                        if is_mycat_prepare_unsupported(&error) {
                            self.mark_mycat();
                        }
                        retry_text = true;
                        break;
                    }
                    Err(error) => return Err(map_query_error(error)),
                }
            }

            if retry_text {
                let _ = transaction.rollback().await;
                self.text_protocol.store(true, Ordering::Relaxed);
                continue;
            }
            transaction.commit().await.map_err(map_query_error)?;
            return Ok(());
        }
        Ok(())
    }

    async fn insert_rows(&self, database: &str, table: &str, rows: &[RowInsert]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }

        let table_columns = self.write_columns(database, table).await;

        // See `update_rows`: both StarRocks and a proxy that rejects prepares need the text
        // protocol with quoted literals; a proxy discovered by the first prepared attempt is
        // retried there after rolling the transaction back (issue #160).
        for _attempt in 0..2 {
            let qualified = self.table_ref(database, table);
            if self.engine == Engine::StarRocks || self.text_protocol() {
                let mut connection = self.database_connection(database).await?;
                for row in rows {
                    if row.values.is_empty() {
                        let sql = format!("INSERT INTO {qualified} () VALUES ()");
                        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                            .execute(&mut *connection)
                            .await
                            .map_err(map_query_error)?;
                        continue;
                    }
                    let columns = row
                        .values
                        .iter()
                        .map(|(column, _)| quote_identifier(column))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let values = row
                        .values
                        .iter()
                        .map(|(column, value)| {
                            edit_value_sql(value, is_bit_column(&table_columns, column))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!("INSERT INTO {qualified} ({columns}) VALUES ({values})");
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                        .execute(&mut *connection)
                        .await
                        .map_err(map_query_error)?;
                }
                return Ok(());
            }

            let mut connection = self.database_connection(database).await?;
            let mut transaction = connection.begin().await.map_err(map_query_error)?;
            let mut retry_text = false;

            for row in rows {
                if row.values.is_empty() {
                    // Every column takes its default (`AUTO_INCREMENT`, `DEFAULT`, ...).
                    let sql = format!("INSERT INTO {qualified} () VALUES ()");
                    match sqlx::query(sqlx::AssertSqlSafe(sql))
                        .execute(&mut *transaction)
                        .await
                    {
                        Ok(_) => {}
                        Err(error) if is_prepare_unsupported_error(&error) => {
                            if is_mycat_prepare_unsupported(&error) {
                                self.mark_mycat();
                            }
                            retry_text = true;
                            break;
                        }
                        Err(error) => return Err(map_query_error(error)),
                    }
                    continue;
                }

                let columns = row
                    .values
                    .iter()
                    .map(|(column, _)| quote_identifier(column))
                    .collect::<Vec<_>>()
                    .join(", ");
                let placeholders = vec!["?"; row.values.len()].join(", ");
                let sql = format!("INSERT INTO {qualified} ({columns}) VALUES ({placeholders})");

                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for (column, value) in &row.values {
                    query = match edit_bind(value, is_bit_column(&table_columns, column)) {
                        EditBind::Null => query.bind(Option::<String>::None),
                        EditBind::Bit(bits) => query.bind(bits),
                        EditBind::Text(text) => query.bind(text),
                    };
                }
                match query.execute(&mut *transaction).await {
                    Ok(_) => {}
                    Err(error) if is_prepare_unsupported_error(&error) => {
                        if is_mycat_prepare_unsupported(&error) {
                            self.mark_mycat();
                        }
                        retry_text = true;
                        break;
                    }
                    Err(error) => return Err(map_query_error(error)),
                }
            }

            if retry_text {
                let _ = transaction.rollback().await;
                self.text_protocol.store(true, Ordering::Relaxed);
                continue;
            }
            transaction.commit().await.map_err(map_query_error)?;
            return Ok(());
        }
        Ok(())
    }

    async fn delete_rows(
        &self,
        database: &str,
        table: &str,
        keys: &[Vec<(String, Option<String>)>],
    ) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }

        let table_columns = self.write_columns(database, table).await;

        // See `update_rows`: use the text protocol for StarRocks and for a proxy that rejects
        // prepares; a proxy discovered by the first prepared attempt is retried there after
        // rolling the transaction back (issue #160).
        for _attempt in 0..2 {
            let qualified = self.table_ref(database, table);
            if self.engine == Engine::StarRocks || self.text_protocol() {
                let mut connection = self.database_connection(database).await?;
                for row_keys in keys {
                    if row_keys.is_empty() {
                        return Err(Error::Query("delete requires key columns".to_string()));
                    }
                    let where_clause = row_keys
                        .iter()
                        .map(|(column, value)| match value {
                            Some(_) => {
                                format!(
                                    "{} = {}",
                                    quote_identifier(column),
                                    edit_value_sql(value, is_bit_column(&table_columns, column))
                                )
                            }
                            None => format!("{} IS NULL", quote_identifier(column)),
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    // StarRocks rejects `DELETE ... LIMIT`; the key columns already identify the row.
                    let sql = if self.engine == Engine::StarRocks {
                        format!("DELETE FROM {qualified} WHERE {where_clause}")
                    } else {
                        format!("DELETE FROM {qualified} WHERE {where_clause} LIMIT 1")
                    };
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                        .execute(&mut *connection)
                        .await
                        .map_err(map_query_error)?;
                }
                return Ok(());
            }

            let mut connection = self.database_connection(database).await?;
            let mut transaction = connection.begin().await.map_err(map_query_error)?;
            let mut retry_text = false;

            for row_keys in keys {
                if row_keys.is_empty() {
                    return Err(Error::Query("delete requires key columns".to_string()));
                }
                let where_clause = row_keys
                    .iter()
                    .map(|(column, value)| match value {
                        Some(_) => format!("{} = ?", quote_identifier(column)),
                        None => format!("{} IS NULL", quote_identifier(column)),
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let sql = format!("DELETE FROM {qualified} WHERE {where_clause} LIMIT 1");

                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for (column, value) in row_keys {
                    match edit_bind(value, is_bit_column(&table_columns, column)) {
                        EditBind::Null => {}
                        EditBind::Bit(bits) => query = query.bind(bits),
                        EditBind::Text(text) => query = query.bind(text),
                    }
                }
                match query.execute(&mut *transaction).await {
                    Ok(_) => {}
                    Err(error) if is_prepare_unsupported_error(&error) => {
                        if is_mycat_prepare_unsupported(&error) {
                            self.mark_mycat();
                        }
                        retry_text = true;
                        break;
                    }
                    Err(error) => return Err(map_query_error(error)),
                }
            }

            if retry_text {
                let _ = transaction.rollback().await;
                self.text_protocol.store(true, Ordering::Relaxed);
                continue;
            }
            transaction.commit().await.map_err(map_query_error)?;
            return Ok(());
        }
        Ok(())
    }

    async fn execute_query(&self, database: Option<&str>, sql: &str) -> Result<QueryResult> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;

        if let Some(database) = database {
            connection
                .select_database(database)
                .await
                .map_err(map_query_error)?;
        }

        execute_one(&mut connection, &self.sql_for_server(database, sql)).await
    }

    async fn execute_query_many(
        &self,
        database: Option<&str>,
        sql: &str,
    ) -> Result<Vec<QueryResult>> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;

        if let Some(database) = database {
            connection
                .select_database(database)
                .await
                .map_err(map_query_error)?;
        }

        fetch_results(&mut connection, &self.sql_for_server(database, sql)).await
    }

    async fn create_database(&self, name: &str, options: &DatabaseOptions) -> Result<()> {
        let sql = self.create_database_sql(name, options);
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    fn create_database_sql(&self, name: &str, options: &DatabaseOptions) -> String {
        let mut sql = format!("CREATE DATABASE {}", quote_identifier(name));
        if !options.charset.trim().is_empty() {
            sql.push_str(" CHARACTER SET ");
            sql.push_str(options.charset.trim());
        }
        if !options.collation.trim().is_empty() {
            sql.push_str(" COLLATE ");
            sql.push_str(options.collation.trim());
        }
        sql.push(';');
        sql
    }

    async fn drop_database(&self, name: &str) -> Result<()> {
        let sql = format!("DROP DATABASE {}", quote_identifier(name));
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    async fn drop_table(&self, database: &str, table: &str) -> Result<()> {
        self.run_table_ddl("DROP TABLE", database, table).await
    }

    async fn empty_table(&self, database: &str, table: &str) -> Result<()> {
        let sql = format!("DELETE FROM {}", self.table_ref(database, table));
        let mut connection = self.database_connection(database).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *connection)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    async fn truncate_table(&self, database: &str, table: &str) -> Result<()> {
        self.run_table_ddl("TRUNCATE TABLE", database, table).await
    }

    async fn rename_table(&self, database: &str, table: &str, new_name: &str) -> Result<()> {
        let sql = format!(
            "RENAME TABLE {} TO {}",
            self.table_ref(database, table),
            self.table_ref(database, new_name)
        );
        let mut connection = self.database_connection(database).await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut *connection)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    async fn copy_table(
        &self,
        database: &str,
        table: &str,
        new_name: &str,
        include_data: bool,
    ) -> Result<()> {
        let source = self.table_ref(database, table);
        let target = self.table_ref(database, new_name);
        // Read the columns first, so the copy does not hold two pooled connections at once.
        let columns = if include_data {
            Some(self.columns(database, table).await?)
        } else {
            None
        };
        let mut connection = self.database_connection(database).await?;
        let create = format!("CREATE TABLE {target} LIKE {source}");
        sqlx::raw_sql(sqlx::AssertSqlSafe(create))
            .execute(&mut *connection)
            .await
            .map_err(map_query_error)?;
        if let Some(columns) = columns {
            // Generated columns are computed by the new table itself, so they cannot be inserted.
            let names = columns
                .iter()
                .filter(|column| !column.generated)
                .map(|column| quote_identifier(&column.name))
                .collect::<Vec<_>>()
                .join(", ");
            if !names.is_empty() {
                let insert = format!("INSERT INTO {target} ({names}) SELECT {names} FROM {source}");
                if let Err(error) = sqlx::raw_sql(sqlx::AssertSqlSafe(insert))
                    .execute(&mut *connection)
                    .await
                {
                    let _ = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                        "DROP TABLE IF EXISTS {target}"
                    )))
                    .execute(&mut *connection)
                    .await;
                    return Err(map_query_error(error));
                }
            }
        }
        Ok(())
    }

    async fn database_options(&self, name: &str) -> Result<DatabaseOptions> {
        let mut connection = self.database_connection(name).await?;
        if self.needs_database() {
            return self.database_options_via_text(&mut connection, name).await;
        }
        if self.catalog_via_show() {
            return self.database_options_via_show(&mut connection, name).await;
        }
        let row = if self.text_protocol() || self.legacy_catalog() {
            let sql = text_statement(
                "SELECT default_character_set_name, default_collation_name \
                 FROM information_schema.schemata \
                 WHERE schema_name = ?",
                &[BoundValue::Text(name)],
            );
            match self.text_rows(&mut connection, name, sql).await {
                Ok(rows) => rows,
                Err(error) if is_information_schema_text_error(&error) => {
                    self.mark_catalog_via_show();
                    return self.database_options_via_show(&mut connection, name).await;
                }
                Err(error) => return Err(error),
            }
        } else {
            match self
                .prepared_rows(
                    &mut connection,
                    name,
                    "SELECT default_character_set_name, default_collation_name \
                     FROM information_schema.schemata \
                     WHERE schema_name = ?",
                    &[name],
                    false,
                )
                .await
            {
                Ok(rows) => rows,
                Err(error) if self.note_information_schema_error(&error) => {
                    return self.database_options_via_show(&mut connection, name).await;
                }
                Err(error) if is_prepare_fallback_error(&error) => {
                    self.mark_text_protocol_for(&error);
                    return self.database_options_via_text(&mut connection, name).await;
                }
                Err(error) => return Err(map_query_error(error)),
            }
        }
        .into_iter()
        .next()
        .ok_or_else(|| Error::Query(format!("database {name} does not exist")))?;

        let charset: String = row.try_get(0).map_err(map_query_error)?;
        let collation: String = row.try_get(1).map_err(map_query_error)?;
        Ok(DatabaseOptions {
            charset,
            collation,
            ..Default::default()
        })
    }

    async fn server_version(&self) -> Result<String> {
        // No parameters: the text protocol works on servers and on proxies that reject prepares.
        let row = sqlx::raw_sql("SELECT VERSION()")
            .fetch_one(&self.pool)
            .await
            .map_err(map_query_error)?;
        row.try_get(0).map_err(map_query_error)
    }

    async fn session_count(&self) -> Result<u64> {
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;
        if self.catalog_via_show() {
            return self.session_count_via_show(&mut connection).await;
        }
        let count = self
            .scalar_u64(
                &mut connection,
                "",
                "SELECT COUNT(*) FROM information_schema.PROCESSLIST".to_string(),
                &[],
            )
            .await;
        match count {
            Ok(count) => Ok(count),
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                self.session_count_via_show(&mut connection).await
            }
            Err(error) => Err(error),
        }
    }

    async fn table_status(&self, database: &str, table: &str) -> Result<TableStatus> {
        let sql = if self.needs_database() {
            format!("SHOW TABLE STATUS LIKE '{}'", escape_string_literal(table))
        } else {
            format!(
                "SHOW TABLE STATUS FROM {} LIKE '{}'",
                quote_identifier(database),
                escape_string_literal(table)
            )
        };
        let result = self.execute_query(Some(database), &sql).await?;
        let Some(row) = result.rows.into_iter().next() else {
            return Ok(TableStatus::default());
        };
        Ok(table_status_from(&result.columns, &row))
    }

    async fn table_statuses(&self, database: &str) -> Result<Vec<(String, TableStatus)>> {
        let mut connection = self.database_connection(database).await?;
        if self.text_protocol() || self.catalog_via_show() || self.legacy_catalog() {
            return self
                .table_statuses_via_show(&mut connection, database)
                .await;
        }
        match self
            .table_statuses_from_catalog(&mut connection, database)
            .await
        {
            Ok(statuses) => Ok(statuses),
            Err(error) if self.note_information_schema_error(&error) => {
                self.table_statuses_via_show(&mut connection, database)
                    .await
            }
            Err(error) if is_prepare_fallback_error(&error) => {
                self.mark_text_protocol_for(&error);
                connection
                    .select_database(database)
                    .await
                    .map_err(map_query_error)?;
                self.table_statuses_via_show(&mut connection, database)
                    .await
            }
            Err(error) => Err(map_query_error(error)),
        }
    }

    async fn object_ddl(
        &self,
        database: &str,
        name: &str,
        is_view: bool,
    ) -> Result<Option<String>> {
        // `SHOW CREATE TABLE` reports both tables and views, so the flag is informational.
        let _ = is_view;
        match self.show_create(database, name, "TABLE").await {
            Ok(ddl) => Ok(Some(ddl)),
            Err(_) => Ok(None),
        }
    }

    async fn character_sets(&self) -> Result<Vec<String>> {
        if self.catalog_via_show() || self.needs_database() {
            return self.character_sets_via_show().await;
        }
        // No parameters: use the text protocol. `sqlx::query` intends to prepare even when
        // nothing is bound, and OceanBase 3.x refuses server-side prepares by default
        // (issue #62).
        let rows = sqlx::raw_sql(
            "SELECT character_set_name FROM information_schema.character_sets \
             ORDER BY character_set_name",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_query_error);

        let rows = match rows {
            Ok(rows) => rows,
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                return self.character_sets_via_show().await;
            }
            Err(error) => return Err(error),
        };

        rows.iter()
            .map(|row| row.try_get(0).map_err(map_query_error))
            .collect()
    }

    async fn collations(&self) -> Result<Vec<String>> {
        if self.catalog_via_show() || self.needs_database() {
            return self.collations_via_show().await;
        }
        // No parameters: use the text protocol, like `character_sets` (issue #62).
        let rows = sqlx::raw_sql(
            "SELECT collation_name FROM information_schema.collations \
             ORDER BY collation_name",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_query_error);

        let rows = match rows {
            Ok(rows) => rows,
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                return self.collations_via_show().await;
            }
            Err(error) => return Err(error),
        };

        rows.iter()
            .map(|row| row.try_get(0).map_err(map_query_error))
            .collect()
    }

    async fn alter_database_options(
        &self,
        name: &str,
        original: &DatabaseOptions,
        modified: &DatabaseOptions,
    ) -> Result<()> {
        let sql = alter_database_sql(name, original, modified);
        if sql.is_empty() {
            return Ok(());
        }
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await
            .map_err(map_query_error)?;
        Ok(())
    }

    fn alter_database_sql(
        &self,
        name: &str,
        original: &DatabaseOptions,
        modified: &DatabaseOptions,
    ) -> String {
        alter_database_sql(name, original, modified)
    }

    fn column_types(&self) -> Vec<&'static str> {
        MYSQL_COLUMN_TYPES.to_vec()
    }

    fn storage_engines(&self) -> Vec<&'static str> {
        MYSQL_STORAGE_ENGINES.to_vec()
    }

    async fn list_routines(&self, database: &str) -> Result<Vec<String>> {
        if self.needs_database() || self.catalog_via_show() || self.legacy_catalog() {
            return self.routine_names_via_show(database).await;
        }
        match self
            .catalog_names(
                "SELECT routine_name FROM information_schema.routines WHERE routine_schema = ?",
                "routine_name",
                database,
            )
            .await
        {
            Ok(names) => Ok(names),
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                self.routine_names_via_show(database).await
            }
            Err(error) => Err(error),
        }
    }

    async fn list_events(&self, database: &str) -> Result<Vec<String>> {
        if self.needs_database() || self.catalog_via_show() || self.legacy_catalog() {
            return self
                .show_status_names(
                    &format!("SHOW EVENTS WHERE Db = {}", quote_literal(database)),
                    database,
                )
                .await;
        }
        match self
            .catalog_names(
                "SELECT event_name FROM information_schema.events WHERE event_schema = ?",
                "event_name",
                database,
            )
            .await
        {
            Ok(names) => Ok(names),
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                self.show_status_names(
                    &format!("SHOW EVENTS WHERE Db = {}", quote_literal(database)),
                    database,
                )
                .await
            }
            Err(error) => Err(error),
        }
    }

    async fn list_sequences(&self, database: &str) -> Result<Vec<SequenceInfo>> {
        crate::sequence::list_sequences(self, database).await
    }

    async fn sequence_details(&self, database: &str, name: &str) -> Result<SequenceInfo> {
        crate::sequence::sequence_details(self, database, name).await
    }

    fn sequence_update_sql(
        &self,
        database: &str,
        original: &SequenceInfo,
        modified: &SequenceInfo,
        reset: bool,
    ) -> Vec<String> {
        crate::sequence::sequence_update_sql(database, original, modified, reset)
    }

    async fn save_sequence(
        &self,
        database: &str,
        original: &SequenceInfo,
        modified: &SequenceInfo,
        reset: bool,
    ) -> Result<()> {
        for statement in crate::sequence::sequence_update_sql(database, original, modified, reset) {
            self.execute_query(Some(database), &statement).await?;
        }
        Ok(())
    }

    async fn backup_object_metadata(
        &self,
        database: &str,
        kind: BackupObjectKind,
        name: &str,
    ) -> Result<ObjectDump> {
        let (ddl, drop_ddl) = match kind {
            BackupObjectKind::Table => return self.table_metadata(database, name).await,
            BackupObjectKind::View => (
                self.show_create(database, name, "VIEW").await?,
                format!("DROP VIEW IF EXISTS {}", quote_identifier(name)),
            ),
            BackupObjectKind::Function => {
                // `SHOW CREATE FUNCTION` names a procedure with 1305, so probing it first also
                // works on a server without a usable `INFORMATION_SCHEMA` (issue #91).
                let (verb, ddl) = match self.show_create(database, name, "FUNCTION").await {
                    Ok(ddl) => ("FUNCTION", ddl),
                    Err(function_error) => {
                        match self.show_create(database, name, "PROCEDURE").await {
                            Ok(ddl) => ("PROCEDURE", ddl),
                            Err(_) => return Err(function_error),
                        }
                    }
                };
                (
                    ddl,
                    format!("DROP {verb} IF EXISTS {}", quote_identifier(name)),
                )
            }
            BackupObjectKind::Event => (
                self.show_create(database, name, "EVENT").await?,
                format!("DROP EVENT IF EXISTS {}", quote_identifier(name)),
            ),
        };
        Ok(ObjectDump {
            name: name.to_string(),
            kind,
            ddl,
            drop_ddl,
            references: Vec::new(),
            fields: Vec::new(),
            trigger_ddl: Vec::new(),
            rows: Vec::new(),
        })
    }

    async fn stream_table_rows(
        &self,
        database: &str,
        table: &str,
        on_row: &mut (dyn for<'a> FnMut(&'a str) -> Result<()> + Send),
    ) -> Result<u64> {
        let columns = self.columns(database, table).await?;
        let types: Vec<String> = columns
            .iter()
            .map(|column| column.data_type.clone())
            .collect();

        let sql = format!(
            "SELECT * FROM {}.{}",
            quote_identifier(database),
            quote_identifier(table)
        );
        // `fetch` yields a boxed stream, so rows are decoded and handed to `on_row` one at a
        // time instead of materialising the whole table. `poll_fn` drives it without pulling in
        // the whole `futures-util` surface. No parameters: the text protocol keeps the backup
        // working on a MySQL-protocol proxy too.
        let mut connection = self.database_connection(database).await?;
        // A whole-table dump can legitimately outlast the interactive per-statement timeout, and
        // MariaDB/MySQL enforce it while the result is still streaming. Suspend it for the stream
        // and restore it before the connection goes back to the pool (issue #113).
        let suspend_timeout =
            matches!(self.engine, Engine::MySql | Engine::MariaDb) && self.query_timeout.is_some();
        if !suspend_timeout {
            return stream_rows(&mut connection, &columns, &types, &sql, on_row).await;
        }
        let seconds = self.query_timeout.unwrap_or_default();
        apply_statement_timeout(&mut connection, self.engine, 0).await?;
        let result = stream_rows(&mut connection, &columns, &types, &sql, on_row).await;
        let _ = apply_statement_timeout(&mut connection, self.engine, seconds).await;
        result
    }

    async fn restore_object(&self, database: &str, object: &ObjectDump) -> Result<()> {
        // One pinned connection for the whole object: it keeps the session-scoped
        // `SET FOREIGN_KEY_CHECKS=0` and carries every batch inside a single transaction, which
        // is dramatically faster than one connection and one implicit commit per statement.
        let mut connection = self.pool.acquire().await.map_err(map_query_error)?;
        let result = restore_object_on(&mut connection, database, object).await;
        if result.is_err() {
            // A failed batch must not leave an open transaction on a connection that is about
            // to go back to the pool.
            let _ = exec_sql(&mut connection, "ROLLBACK").await;
        }
        // Always restore the session default: the connection returns to the pool, and a leaked
        // `FOREIGN_KEY_CHECKS=0` would silently disable integrity checks for later work.
        let _ = exec_sql(&mut connection, "SET FOREIGN_KEY_CHECKS=1").await;
        result
    }

    async fn er_model(&self, database: &str, schema: Option<&str>) -> Result<ErModel> {
        crate::er::er_model(self, database, schema).await
    }

    async fn table_schema(&self, database: &str, table: &str) -> Result<TableSchema> {
        if self.needs_database() || self.catalog_via_show() {
            return self.table_schema_via_show(database, table).await;
        }
        let mut connection = self.database_connection(database).await?;
        let mut with_generation = self.generation_expression.load(Ordering::Relaxed);
        let column_rows = match self
            .schema_column_rows(&mut connection, database, table, with_generation)
            .await
        {
            Ok(rows) => rows,
            // MySQL before 5.7.6, MariaDB before 10.2 and a few MySQL-compatible servers have no
            // `GENERATION_EXPRESSION` column and reject the whole statement with `1054`. Those
            // servers have no generated columns either, so retry without it — failing the designer
            // (and structure sync) over an optional metadata column is worse than not reporting it.
            Err(error) if with_generation && is_unknown_column_text_error(&error) => match self
                .schema_column_rows(&mut connection, database, table, false)
                .await
            {
                Ok(rows) => {
                    with_generation = false;
                    self.generation_expression.store(false, Ordering::Relaxed);
                    rows
                }
                Err(error) if is_information_schema_text_error(&error) => {
                    self.mark_catalog_via_show();
                    return self.table_schema_via_show(database, table).await;
                }
                Err(_) => return Err(error),
            },
            // Some servers expose no usable `INFORMATION_SCHEMA` at all: read the schema through
            // `SHOW FULL COLUMNS` / `SHOW INDEX` / `SHOW TABLE STATUS` instead (issue #91).
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                return self.table_schema_via_show(database, table).await;
            }
            Err(error) => return Err(error),
        };

        let mut columns = Vec::with_capacity(column_rows.len());
        for row in &column_rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            let data_type: String = row.try_get(1).map_err(map_query_error)?;
            let column_type: String = row.try_get(2).map_err(map_query_error)?;
            let nullable: String = row.try_get(3).unwrap_or_else(|_| "YES".to_string());
            let default: Option<String> = row.try_get(4).unwrap_or(None);
            let extra: String = row.try_get(5).unwrap_or_default();
            let key: String = row.try_get(6).unwrap_or_default();
            let comment: String = row.try_get(7).unwrap_or_default();
            let charset: Option<String> = row.try_get(8).unwrap_or(None);
            let collation: Option<String> = row.try_get(9).unwrap_or(None);
            let char_length = optional_u64(row, 10);
            let precision = optional_u64(row, 11);
            let scale = optional_u64(row, 12);
            let generated: Option<String> = if with_generation {
                row.try_get(13).unwrap_or(None)
            } else {
                None
            };

            let numeric = data_type.eq_ignore_ascii_case("decimal")
                || data_type.eq_ignore_ascii_case("numeric");
            // `TEXT`/`BLOB` columns report their byte capacity as `character_maximum_length` (65535
            // for `text`, 16777215 for `mediumtext`). That is not a definition length: rendering it
            // back as `text(65535)` makes MySQL pick the smallest type that fits 65535 *characters*,
            // which under utf8mb4 is `mediumtext` — so the column could never converge after a sync.
            // `ENUM`/`SET` report the longest member's length as `character_maximum_length`, but
            // their definition is the member list (`'a','b'`), which only `column_type` carries.
            // Keeping the number would render the column back as `enum(6)` on save.
            let length = if is_member_list_type(&data_type) {
                parse_show_column_type(&column_type).1
            } else if type_ignores_length(&data_type) {
                "0".to_string()
            } else if is_fractional_type(&data_type) {
                // `TIME`/`DATETIME`/`TIMESTAMP` keep a fractional-seconds precision, which this
                // query does not select (`DATETIME_PRECISION`); `column_type` spells it
                // (`datetime(6)`), exactly like `SHOW FULL COLUMNS` reports it. Without it a
                // `datetime(6)` column would be read as a plain `datetime` and saved that way —
                // and an `ON UPDATE CURRENT_TIMESTAMP(6)` clause would no longer match its type.
                parse_show_column_type(&column_type).1
            } else if let Some(length) = char_length {
                length.to_string()
            } else if numeric {
                precision
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "0".to_string())
            } else {
                "0".to_string()
            };
            let decimals = if numeric {
                scale
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "0".to_string())
            } else {
                "0".to_string()
            };

            let extra_lower = extra.to_ascii_lowercase();
            let column_type_lower = column_type.to_ascii_lowercase();
            let on_update = extra_lower
                .find("on update")
                .map(|index| extra[index..].trim().to_string())
                .unwrap_or_default();

            // `information_schema` reports both an explicit empty-string default and no default as
            // an empty string; only `None` means SQL NULL. Keeping the empty string as-is made
            // `DEFAULT ''` indistinguishable from `DEFAULT NULL`, so the structure diff reported
            // "no changes" while the DDL panes still showed the difference. Store the quoted empty
            // string explicitly so both the diff and `format_default` see a real literal.
            let default = default
                .map(|value| {
                    if value.is_empty() {
                        "''".to_string()
                    } else {
                        value
                    }
                })
                .unwrap_or_default();

            columns.push(ColumnDef {
                name,
                data_type,
                length,
                decimals,
                nullable: nullable.eq_ignore_ascii_case("YES"),
                default,
                primary_key: key.eq_ignore_ascii_case("PRI"),
                auto_increment: extra_lower.contains("auto_increment"),
                identity: String::new(),
                identity_start: String::new(),
                identity_increment: String::new(),
                unsigned: column_type_lower.contains("unsigned"),
                zerofill: column_type_lower.contains("zerofill"),
                sparse: false,
                comment,
                charset: charset.unwrap_or_default(),
                collation: collation.unwrap_or_default(),
                extra: on_update,
                generated: generated.unwrap_or_default(),
                stored: extra_lower.contains("stored"),
            });
        }

        let index_rows = self
            .metadata_rows(
                &mut connection,
                database,
                "SELECT index_name, non_unique, index_type, column_name, comment, collation, sub_part \
                 FROM information_schema.statistics \
                 WHERE table_schema = ? AND table_name = ? \
                 ORDER BY index_name, seq_in_index",
                &[database, table],
            )
            .await?;

        let mut indexes: Vec<IndexDef> = Vec::new();
        for row in &index_rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            let non_unique: i64 = row.try_get(1).unwrap_or(0);
            let index_type: String = row.try_get(2).unwrap_or_default();
            let column: Option<String> = row.try_get(3).unwrap_or(None);
            let comment: String = row.try_get(4).unwrap_or_default();
            // `collation` is `A`/`D`/NULL (binary or unsorted); `sub_part` is the prefix length.
            let collation: Option<String> = row.try_get(5).unwrap_or(None);
            let sub_part: Option<i64> = row.try_get(6).unwrap_or(None);
            let index_column = column.map(|name| IndexColumnDef {
                name,
                descending: collation
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case("D")),
                prefix_length: sub_part
                    .map(|length| length.to_string())
                    .unwrap_or_default(),
            });
            if let Some(existing) = indexes.iter_mut().find(|index| index.name == name) {
                if let Some(column) = index_column {
                    existing.columns.push(column);
                }
            } else {
                indexes.push(IndexDef {
                    name: name.clone(),
                    columns: index_column.into_iter().collect(),
                    unique: non_unique == 0,
                    primary: name.eq_ignore_ascii_case("PRIMARY"),
                    index_type,
                    comment,
                });
            }
        }

        // `REFERENTIAL_CONSTRAINTS` (the ON UPDATE / ON DELETE rules) only exists from MySQL
        // 5.1.10 on; older servers answer `1109` (Unknown table). Their keys are still in
        // `KEY_COLUMN_USAGE`, and the rules are read from `SHOW CREATE TABLE` below.
        let mut rules_from_ddl = !self.referential_constraints.load(Ordering::Relaxed);
        let fk_rows = if rules_from_ddl {
            self.metadata_rows(
                &mut connection,
                database,
                FOREIGN_KEYS_WITHOUT_RULES,
                &[database, table],
            )
            .await?
        } else {
            match self
                .metadata_rows(
                    &mut connection,
                    database,
                    FOREIGN_KEYS_WITH_RULES,
                    &[database, table],
                )
                .await
            {
                Ok(rows) => rows,
                Err(error) if is_unknown_table_text_error(&error) => {
                    let rows = self
                        .metadata_rows(
                            &mut connection,
                            database,
                            FOREIGN_KEYS_WITHOUT_RULES,
                            &[database, table],
                        )
                        .await
                        .map_err(|_| error)?;
                    self.referential_constraints.store(false, Ordering::Relaxed);
                    rules_from_ddl = true;
                    rows
                }
                Err(error) => return Err(error),
            }
        };

        let mut foreign_keys: Vec<ForeignKeyDef> = Vec::new();
        for row in &fk_rows {
            let name: String = row.try_get(0).map_err(map_query_error)?;
            let column: Option<String> = row.try_get(1).unwrap_or(None);
            let ref_schema: Option<String> = row.try_get(2).unwrap_or(None);
            let ref_table: Option<String> = row.try_get(3).unwrap_or(None);
            let ref_column: Option<String> = row.try_get(4).unwrap_or(None);
            let update_rule: String = row.try_get(5).unwrap_or_default();
            let delete_rule: String = row.try_get(6).unwrap_or_default();
            if let Some(existing) = foreign_keys.iter_mut().find(|fk| fk.name == name) {
                if let Some(column) = column {
                    existing.columns.push(column);
                }
                if let Some(column) = ref_column {
                    existing.referenced_columns.push(column);
                }
            } else {
                foreign_keys.push(ForeignKeyDef {
                    name,
                    columns: column.into_iter().collect(),
                    // A same-database reference stays bare (the database is MySQL's schema);
                    // a cross-database one keeps its database name so the DDL can qualify it.
                    referenced_schema: ref_schema
                        .filter(|schema| !schema.eq_ignore_ascii_case(database))
                        .unwrap_or_default(),
                    referenced_table: ref_table.unwrap_or_default(),
                    referenced_columns: ref_column.into_iter().collect(),
                    on_delete: normalize_rule(&delete_rule),
                    on_update: normalize_rule(&update_rule),
                });
            }
        }
        if rules_from_ddl && !foreign_keys.is_empty() {
            // Without the rules the designer would show every key as the default action and a
            // save would silently drop an existing CASCADE / SET NULL.
            let ddl = self.show_create(database, table, "TABLE").await?;
            for key in &mut foreign_keys {
                let (on_delete, on_update) = foreign_key_rules(&ddl, &key.name);
                key.on_delete = normalize_rule(&on_delete);
                key.on_update = normalize_rule(&on_update);
            }
        }

        let trigger_rows = self
            .metadata_rows(
                &mut connection,
                database,
                "SELECT trigger_name, action_timing, event_manipulation, action_statement \
                 FROM information_schema.triggers \
                 WHERE event_object_schema = ? AND event_object_table = ? \
                 ORDER BY trigger_name",
                &[database, table],
            )
            .await?;

        let mut triggers = Vec::with_capacity(trigger_rows.len());
        for row in &trigger_rows {
            triggers.push(TriggerDef {
                name: row.try_get(0).unwrap_or_default(),
                timing: row.try_get(1).unwrap_or_default(),
                event: row.try_get(2).unwrap_or_default(),
                statement: row.try_get(3).unwrap_or_default(),
            });
        }

        let options = if self.needs_database() {
            // The proxy rewrites a prepared `information_schema.tables` query to `<db>.tables`
            // (3013); Navicat reads the table's settings with the unqualified SHOW instead.
            let sql = format!("SHOW TABLE STATUS LIKE '{}'", escape_string_literal(table));
            let rows = self
                .text_rows(&mut connection, database, sql)
                .await
                .unwrap_or_default();
            rows.first()
                .map(|row| {
                    let columns = columns_from_row(row);
                    let values: Vec<CellValue> = (0..columns.len())
                        .map(|index| decode_cell(row, index))
                        .collect();
                    let status = table_status_from(&columns, &values);
                    let collation = status.collation.unwrap_or_default();
                    let charset = collation
                        .split_once('_')
                        .map(|(charset, _)| charset.to_string())
                        .unwrap_or_default();
                    TableOptions {
                        engine: status.engine.unwrap_or_default(),
                        charset,
                        collation,
                        comment: status.comment.unwrap_or_default(),
                        auto_increment: status
                            .auto_increment
                            .map(|value| value.to_string())
                            .unwrap_or_default(),
                    }
                })
                .unwrap_or_default()
        } else {
            let option_rows = self
                .metadata_rows(
                    &mut connection,
                    database,
                    "SELECT engine, table_collation, table_comment, auto_increment \
                     FROM information_schema.tables \
                     WHERE table_schema = ? AND table_name = ?",
                    &[database, table],
                )
                .await?;

            match option_rows.into_iter().next() {
                Some(row) => {
                    let engine: Option<String> = row.try_get(0).unwrap_or(None);
                    let collation: Option<String> = row.try_get(1).unwrap_or(None);
                    let comment: String = row.try_get(2).unwrap_or_default();
                    let auto_increment = optional_u64(&row, 3);
                    let collation = collation.unwrap_or_default();
                    let charset = collation
                        .split_once('_')
                        .map(|(charset, _)| charset.to_string())
                        .unwrap_or_default();
                    TableOptions {
                        engine: engine.unwrap_or_default(),
                        charset,
                        collation,
                        comment,
                        auto_increment: auto_increment.map(|v| v.to_string()).unwrap_or_default(),
                    }
                }
                None => TableOptions::default(),
            }
        };

        // MySQL 8.0.16+/MariaDB report CHECK constraints in `information_schema`; an older server
        // (or one without the view) simply has none, so the query failure is treated as an empty
        // list rather than failing the whole designer load.
        let check_rows = self
            .metadata_rows(
                &mut connection,
                database,
                "SELECT tc.constraint_name, cc.check_clause \
                 FROM information_schema.table_constraints AS tc \
                 JOIN information_schema.check_constraints AS cc \
                   ON cc.constraint_schema = tc.constraint_schema \
                  AND cc.constraint_name = tc.constraint_name \
                 WHERE tc.table_schema = ? AND tc.table_name = ? \
                   AND tc.constraint_type = 'CHECK' \
                 ORDER BY tc.constraint_name",
                &[database, table],
            )
            .await
            .unwrap_or_default();
        let checks = check_rows
            .iter()
            .map(|row| CheckDef {
                name: row.try_get(0).unwrap_or_default(),
                expression: row.try_get(1).unwrap_or_default(),
            })
            .collect();

        Ok(TableSchema {
            columns,
            indexes,
            unique_keys: Vec::new(),
            checks,
            foreign_keys,
            triggers,
            options,
        })
    }

    fn table_schema_sql(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> String {
        let sql = schema_sql(self.engine, database, table, original, modified);
        self.sql_for_server(Some(database), &sql)
    }

    fn table_schema_trigger_sql(
        &self,
        database: &str,
        table: &str,
        original: Option<&TableSchema>,
        modified: &TableSchema,
    ) -> Vec<String> {
        trigger_sql(database, table, original, modified)
            .into_iter()
            .map(|sql| self.sql_for_server(Some(database), &sql))
            .collect()
    }

    async fn close(&self) -> Result<()> {
        self.pool.close().await;
        Ok(())
    }

    async fn list_users(&self) -> Result<Vec<UserAccount>> {
        crate::user::list_users(&self.pool).await
    }

    async fn roles_supported(&self) -> bool {
        crate::user::roles_supported(&self.pool).await
    }

    async fn user_details(&self, user: &str, host: &str) -> Result<UserDetails> {
        crate::user::user_details(&self.pool, user, host).await
    }

    fn user_edit_sql(&self, edit: &UserEdit) -> String {
        crate::user::edit_sql(edit)
    }

    fn user_edit_groups(
        &self,
        edit: &UserEdit,
    ) -> Vec<(rustgrid_core::UserEditSection, Vec<String>)> {
        crate::user::edit_groups(edit)
    }

    async fn save_user(&self, edit: &UserEdit) -> Result<()> {
        crate::user::save_user(&self.pool, edit).await
    }

    async fn drop_user(&self, user: &str, host: &str) -> Result<()> {
        crate::user::drop_user(&self.pool, user, host).await
    }

    async fn rename_user(
        &self,
        user: &str,
        host: &str,
        new_user: &str,
        new_host: &str,
    ) -> Result<()> {
        crate::user::rename_user(&self.pool, user, host, new_user, new_host).await
    }

    fn privilege_catalog(&self) -> PrivilegeCatalog {
        crate::user::privilege_catalog()
    }

    fn authentication_plugins(&self) -> Vec<&'static str> {
        crate::user::authentication_plugins()
    }

    fn ssl_types(&self) -> Vec<&'static str> {
        crate::user::ssl_types()
    }

    async fn object_privilege_matrix(
        &self,
        database: &str,
        name: &str,
    ) -> Result<Vec<ObjectPrivilegeRow>> {
        crate::user::object_privilege_matrix(&self.pool, database, name).await
    }

    async fn set_object_privileges(
        &self,
        database: &str,
        name: &str,
        rows: &[ObjectPrivilegeRow],
    ) -> Result<()> {
        crate::user::set_object_privileges(&self.pool, database, name, rows).await
    }

    fn object_privileges_sql(
        &self,
        database: &str,
        name: &str,
        original: &[ObjectPrivilegeRow],
        rows: &[ObjectPrivilegeRow],
    ) -> String {
        crate::user::object_privileges_sql(database, name, original, rows)
    }

    async fn list_routine_infos(&self, database: &str) -> Result<Vec<RoutineInfo>> {
        if self.catalog_via_show() {
            return crate::routine::list_routine_infos_via_show(&self.pool, database).await;
        }
        match crate::routine::list_routine_infos(
            &self.pool,
            database,
            self.text_protocol() || self.legacy_catalog(),
        )
        .await
        {
            Ok(infos) => Ok(infos),
            Err(error) if is_information_schema_text_error(&error) => {
                self.mark_catalog_via_show();
                crate::routine::list_routine_infos_via_show(&self.pool, database).await
            }
            Err(error) => Err(error),
        }
    }

    async fn routine_details(
        &self,
        database: &str,
        kind: RoutineKind,
        name: &str,
    ) -> Result<RoutineDetails> {
        crate::routine::routine_details(
            &self.pool,
            database,
            kind,
            name,
            self.text_protocol() || self.legacy_catalog(),
        )
        .await
    }

    fn routine_sql(
        &self,
        database: &str,
        original: Option<(&str, RoutineKind)>,
        edit: &RoutineEdit,
    ) -> String {
        crate::routine::routine_sql(database, original, edit)
    }

    async fn save_routine(
        &self,
        database: &str,
        original: Option<(&str, RoutineKind)>,
        edit: &RoutineEdit,
    ) -> Result<()> {
        crate::routine::save_routine(&self.pool, database, original, edit).await
    }

    async fn drop_routine(&self, database: &str, kind: RoutineKind, name: &str) -> Result<()> {
        crate::routine::drop_routine(&self.pool, database, kind, name).await
    }

    async fn view_details(&self, database: &str, name: &str) -> Result<ViewDetails> {
        crate::view::view_details(
            &self.pool,
            database,
            name,
            self.text_protocol() || self.legacy_catalog(),
        )
        .await
    }

    fn view_sql(&self, database: &str, original: Option<&str>, edit: &ViewEdit) -> String {
        crate::view::view_sql(database, original, edit)
    }

    async fn save_view(
        &self,
        database: &str,
        original: Option<&str>,
        edit: &ViewEdit,
    ) -> Result<()> {
        crate::view::save_view(&self.pool, database, original, edit).await
    }

    async fn drop_view(&self, database: &str, name: &str) -> Result<()> {
        crate::view::drop_view(&self.pool, database, name).await
    }
}

/// The `DROP`/`CREATE TRIGGER` statements that turn `original.triggers` into `modified.triggers`.
///
/// MySQL has no `ALTER TRIGGER`: a changed trigger is dropped and created again. The statements are
/// kept separate from the table DDL because a trigger body may contain semicolons and must be sent
/// to the server as one query.
fn trigger_sql(
    database: &str,
    table: &str,
    original: Option<&TableSchema>,
    modified: &TableSchema,
) -> Vec<String> {
    let mut statements = Vec::new();
    let original_triggers = original
        .map(|schema| schema.triggers.as_slice())
        .unwrap_or(&[]);
    for trigger in original_triggers {
        if trigger.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified
            .triggers
            .iter()
            .find(|candidate| candidate.name == trigger.name)
            .is_some_and(|candidate| candidate == trigger);
        if !unchanged {
            statements.push(format!(
                "DROP TRIGGER IF EXISTS {}.{}",
                quote_identifier(database),
                quote_identifier(&trigger.name)
            ));
        }
    }
    for trigger in &modified.triggers {
        if trigger.name.trim().is_empty() || trigger.statement.trim().is_empty() {
            continue;
        }
        let unchanged = original
            .map(|schema| &schema.triggers)
            .is_some_and(|triggers| {
                triggers
                    .iter()
                    .find(|candidate| candidate.name == trigger.name)
                    .is_some_and(|candidate| candidate == trigger)
            });
        if unchanged {
            continue;
        }
        let timing = trigger.timing.trim().to_ascii_uppercase();
        let event = trigger.event.trim().to_ascii_uppercase();
        if timing.is_empty() || event.is_empty() {
            continue;
        }
        let body = trigger.statement.trim().trim_end_matches(';').trim_end();
        statements.push(format!(
            "CREATE TRIGGER {}.{} {timing} {event} ON {}.{} FOR EACH ROW {body}",
            quote_identifier(database),
            quote_identifier(&trigger.name),
            quote_identifier(database),
            quote_identifier(table),
        ));
    }
    statements
}

/// Build the DDL that turns `original` into `modified`; exposed free so it can be unit tested
/// without a live pool.
fn schema_sql(
    engine: Engine,
    database: &str,
    table: &str,
    original: Option<&TableSchema>,
    modified: &TableSchema,
) -> String {
    let qualified = format!("{}.{}", quote_identifier(database), quote_identifier(table));

    let Some(original) = original else {
        let mut parts: Vec<String> = modified.columns.iter().map(column_sql).collect();
        let primary = primary_columns(modified);
        if !primary.is_empty() {
            let columns = primary
                .iter()
                .map(|column| quote_identifier(column))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("PRIMARY KEY ({columns})"));
        }
        for index in modified.indexes.iter().filter(|index| !index.primary) {
            parts.push(index_sql(index));
        }
        for check in &modified.checks {
            if !check.expression.trim().is_empty() {
                parts.push(check_sql(check));
            }
        }
        for foreign_key in &modified.foreign_keys {
            parts.push(foreign_key_sql(foreign_key));
        }
        let mut sql = format!("CREATE TABLE {qualified} (\n  {}\n)", parts.join(",\n  "));
        let options = table_options_sql(&modified.options);
        if !options.is_empty() {
            sql.push(' ');
            sql.push_str(&options);
        }
        sql.push(';');
        return sql;
    };

    let mut clauses: Vec<String> = Vec::new();

    // Constraints are dropped before any column: MySQL refuses to drop a column a foreign key or
    // check still references. New/changed ones are re-added at the end, after the columns exist.
    for foreign_key in &original.foreign_keys {
        let unchanged = modified
            .foreign_keys
            .iter()
            .find(|candidate| candidate.name == foreign_key.name)
            .is_some_and(|candidate| candidate == foreign_key);
        if !unchanged {
            clauses.push(format!(
                "DROP FOREIGN KEY {}",
                quote_identifier(&foreign_key.name)
            ));
        }
    }
    for check in &original.checks {
        if check.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified
            .checks
            .iter()
            .find(|candidate| candidate.name == check.name)
            .is_some_and(|candidate| candidate == check);
        if !unchanged {
            clauses.push(drop_check_sql(engine, &check.name));
        }
    }

    let original_primary = primary_columns(original);
    let modified_primary = primary_columns(modified);
    if original_primary != modified_primary && !original_primary.is_empty() {
        clauses.push("DROP PRIMARY KEY".to_string());
    }
    // An index that disappears or changes is dropped before its columns; otherwise MySQL may have
    // already removed it with `DROP COLUMN` and the explicit `DROP INDEX` would fail.
    for index in original.indexes.iter().filter(|index| !index.primary) {
        let unchanged = modified
            .indexes
            .iter()
            .find(|candidate| candidate.name == index.name && !candidate.primary)
            .is_some_and(|candidate| candidate == index);
        if !unchanged {
            clauses.push(format!("DROP INDEX {}", quote_identifier(&index.name)));
        }
    }

    let reordered = reordered_column_names(original, modified);

    for (position, column) in modified.columns.iter().enumerate() {
        let existing = original
            .columns
            .iter()
            .find(|candidate| candidate.name == column.name);
        let definition = column_sql(column);
        match existing {
            None => {
                let mut clause = format!("ADD COLUMN {definition}");
                clause.push_str(&position_clause(modified, position));
                clauses.push(clause);
            }
            Some(existing) if existing != column || reordered.contains(column.name.as_str()) => {
                // A pure re-order leaves the definition untouched, so the position clause is what
                // makes the move reach the server (`MODIFY ... AFTER` / `FIRST`).
                let mut clause = format!("MODIFY COLUMN {definition}");
                clause.push_str(&position_clause(modified, position));
                clauses.push(clause);
            }
            Some(_) => {}
        }
    }
    for column in &original.columns {
        if !modified.columns.iter().any(|c| c.name == column.name) {
            clauses.push(format!("DROP COLUMN {}", quote_identifier(&column.name)));
        }
    }

    if original_primary != modified_primary && !modified_primary.is_empty() {
        let columns = modified_primary
            .iter()
            .map(|column| quote_identifier(column))
            .collect::<Vec<_>>()
            .join(", ");
        clauses.push(format!("ADD PRIMARY KEY ({columns})"));
    }

    for index in modified.indexes.iter().filter(|index| !index.primary) {
        let unchanged = original
            .indexes
            .iter()
            .find(|candidate| candidate.name == index.name && !candidate.primary)
            .is_some_and(|candidate| candidate == index);
        if !unchanged {
            clauses.push(format!("ADD {}", index_sql(index)));
        }
    }

    for foreign_key in &modified.foreign_keys {
        let unchanged = original
            .foreign_keys
            .iter()
            .find(|candidate| candidate.name == foreign_key.name)
            .is_some_and(|candidate| candidate == foreign_key);
        if !unchanged {
            clauses.push(format!("ADD {}", foreign_key_sql(foreign_key)));
        }
    }

    for check in &modified.checks {
        if check.name.trim().is_empty() || check.expression.trim().is_empty() {
            continue;
        }
        let unchanged = original
            .checks
            .iter()
            .find(|candidate| candidate.name == check.name)
            .is_some_and(|candidate| candidate == check);
        if !unchanged {
            clauses.push(format!("ADD {}", check_sql(check)));
        }
    }

    if original.options != modified.options {
        let options = table_options_sql(&modified.options);
        if !options.is_empty() {
            clauses.push(options);
        }
    }

    if clauses.is_empty() {
        return String::new();
    }
    format!("ALTER TABLE {qualified}\n  {};", clauses.join(",\n  "))
}

/// The MySQL types whose declaration needs a length: the server rejects a bare `char`, `varchar`,
/// `binary` or `varbinary` (`... near ')'`). The national aliases are written out because a type
/// may be typed freely into the designer's 类型 cell.
pub(crate) const MYSQL_LENGTH_TYPES: [&str; 8] = [
    "char",
    "varchar",
    "binary",
    "varbinary",
    "nchar",
    "nvarchar",
    "national char",
    "national varchar",
];

/// The length a MySQL string column gets when its 长度 cell is empty or `0`: Navicat writes
/// `varchar(255)` for a blank length, and the server returns a syntax error without one.
pub(crate) const MYSQL_DEFAULT_STRING_LENGTH: &str = "255";

/// The length MySQL gets for a string type that left its length out, or `None` for a type that
/// takes none (`text`, `int`, ...).
pub(crate) fn default_column_length(data_type: &str) -> Option<&'static str> {
    let base = data_type.trim().to_ascii_lowercase();
    MYSQL_LENGTH_TYPES
        .iter()
        .any(|kind| *kind == base)
        .then_some(MYSQL_DEFAULT_STRING_LENGTH)
}

/// The MySQL types offered by the table designer's type list.
const MYSQL_COLUMN_TYPES: [&str; 37] = [
    "bigint",
    "int",
    "mediumint",
    "smallint",
    "tinyint",
    "bit",
    "decimal",
    "numeric",
    "float",
    "double",
    "char",
    "varchar",
    "tinytext",
    "text",
    "mediumtext",
    "longtext",
    "binary",
    "varbinary",
    "tinyblob",
    "blob",
    "mediumblob",
    "longblob",
    "date",
    "time",
    "datetime",
    "timestamp",
    "year",
    "enum",
    "set",
    "json",
    "geometry",
    "point",
    "linestring",
    "polygon",
    "multipoint",
    "multilinestring",
    "multipolygon",
];

/// The MySQL storage engines offered by the table designer's Options tab. `InnoDB` is the default.
const MYSQL_STORAGE_ENGINES: [&str; 9] = [
    "InnoDB",
    "MyISAM",
    "MEMORY",
    "CSV",
    "ARCHIVE",
    "BLACKHOLE",
    "MRG_MYISAM",
    "FEDERATED",
    "PERFORMANCE_SCHEMA",
];

/// Read a nullable numeric `information_schema` column, tolerating both its signed and unsigned
/// `BIGINT` representations.
fn optional_u64(row: &MySqlRow, index: usize) -> Option<u64> {
    if let Ok(Some(value)) = row.try_get::<Option<u64>, _>(index) {
        return Some(value);
    }
    if let Ok(Some(value)) = row.try_get::<Option<i64>, _>(index) {
        return u64::try_from(value).ok();
    }
    None
}

/// A table's foreign-key columns with their ON UPDATE / ON DELETE rules (MySQL 5.1.10+).
const FOREIGN_KEYS_WITH_RULES: &str = "SELECT k.constraint_name, k.column_name, k.referenced_table_schema, \
            k.referenced_table_name, k.referenced_column_name, r.update_rule, r.delete_rule \
     FROM information_schema.key_column_usage AS k \
     JOIN information_schema.referential_constraints AS r \
       ON r.constraint_schema = k.constraint_schema \
      AND r.constraint_name = k.constraint_name \
     WHERE k.table_schema = ? AND k.table_name = ? \
       AND k.referenced_table_name IS NOT NULL \
     ORDER BY k.constraint_name, k.ordinal_position";

/// The same columns for servers without `REFERENTIAL_CONSTRAINTS`; the rules come back empty and
/// are filled in from `SHOW CREATE TABLE`.
const FOREIGN_KEYS_WITHOUT_RULES: &str = "SELECT k.constraint_name, k.column_name, k.referenced_table_schema, \
            k.referenced_table_name, k.referenced_column_name, '' AS update_rule, \
            '' AS delete_rule \
     FROM information_schema.key_column_usage AS k \
     WHERE k.table_schema = ? AND k.table_name = ? \
       AND k.referenced_table_name IS NOT NULL \
     ORDER BY k.constraint_name, k.ordinal_position";

/// A foreign key's `(ON DELETE, ON UPDATE)` rules as `SHOW CREATE TABLE` writes them; a rule the
/// DDL leaves out (the default) is empty. Only the text after the key's `REFERENCES (...)` list
/// is searched, so a column or table named like a rule cannot be mistaken for one.
fn foreign_key_rules(ddl: &str, name: &str) -> (String, String) {
    let marker = format!("CONSTRAINT {} FOREIGN KEY", quote_identifier(name));
    let Some(start) = ddl.find(&marker) else {
        return (String::new(), String::new());
    };
    let line = ddl[start..].lines().next().unwrap_or_default();
    let Some(references) = line.find(" REFERENCES ") else {
        return (String::new(), String::new());
    };
    // The referenced column list is the first parenthesised group after REFERENCES; identifiers
    // are backquoted, so a `)` inside one is skipped.
    let mut quoted = false;
    let mut close = None;
    for (index, ch) in line[references..].char_indices() {
        match ch {
            '`' => quoted = !quoted,
            ')' if !quoted => {
                close = Some(references + index + 1);
                break;
            }
            _ => {}
        }
    }
    let tail = close
        .map(|index| line[index..].to_ascii_uppercase())
        .unwrap_or_default();
    let rule = |keyword: &str| {
        tail.find(keyword)
            .and_then(|index| {
                let rest = tail[index + keyword.len()..].trim_start();
                [
                    "SET NULL",
                    "SET DEFAULT",
                    "NO ACTION",
                    "CASCADE",
                    "RESTRICT",
                ]
                .into_iter()
                .find(|rule| rest.starts_with(rule))
            })
            .unwrap_or_default()
            .to_string()
    };
    (rule("ON DELETE"), rule("ON UPDATE"))
}

/// Normalize a referential action (`NO ACTION` becomes an empty, i.e. default, rule).
pub(crate) fn normalize_rule(rule: &str) -> String {
    if rule.eq_ignore_ascii_case("NO ACTION") {
        String::new()
    } else {
        rule.to_string()
    }
}

/// The ` FIRST` / ` AFTER \`prev\`` suffix placing a column at `position` in `schema`.
fn position_clause(schema: &TableSchema, position: usize) -> String {
    if position == 0 {
        return " FIRST".to_string();
    }
    match schema.columns.get(position - 1) {
        Some(previous) => format!(" AFTER {}", quote_identifier(&previous.name)),
        None => String::new(),
    }
}

/// Columns present in both schemas whose relative order changed. Added or dropped columns do not
/// count: their own `ADD`/`DROP` clauses already establish their place.
fn reordered_column_names(
    original: &TableSchema,
    modified: &TableSchema,
) -> std::collections::HashSet<String> {
    let modified_names: std::collections::HashSet<&str> = modified
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .collect();
    let shared: std::collections::HashSet<&str> = original
        .columns
        .iter()
        .map(|column| column.name.as_str())
        .filter(|name| modified_names.contains(name))
        .collect();
    let original_prev = column_predecessors(&original.columns, &shared);
    let modified_prev = column_predecessors(&modified.columns, &shared);
    shared
        .into_iter()
        .filter(|name| original_prev.get(*name) != modified_prev.get(*name))
        .map(str::to_string)
        .collect()
}

/// For every shared column, the shared column immediately before it (owned, so the two schemas'
/// lifetimes do not have to line up).
fn column_predecessors(
    columns: &[ColumnDef],
    shared: &std::collections::HashSet<&str>,
) -> std::collections::HashMap<String, Option<String>> {
    let mut map = std::collections::HashMap::new();
    let mut previous: Option<String> = None;
    for column in columns {
        if shared.contains(column.name.as_str()) {
            map.insert(column.name.clone(), previous.clone());
            previous = Some(column.name.clone());
        }
    }
    map
}

fn primary_columns(schema: &TableSchema) -> Vec<String> {
    schema
        .columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| column.name.clone())
        .collect()
}

/// Whether a column type's `(length)` is part of its definition.
///
/// MySQL treats `TEXT(M)`/`BLOB(M)` as "create the smallest type that fits M characters/bytes", so
/// `text(65535)` under utf8mb4 becomes `mediumtext`. Those types therefore never carry a length:
/// their catalog bytes (`character_maximum_length`) are not a definition the server accepts back.
fn type_ignores_length(data_type: &str) -> bool {
    matches!(
        data_type.trim().to_ascii_lowercase().as_str(),
        "tinytext"
            | "text"
            | "mediumtext"
            | "longtext"
            | "tinyblob"
            | "blob"
            | "mediumblob"
            | "longblob"
    )
}

/// Whether a type's `(p)` is a fractional-seconds precision rather than a definition length.
fn is_fractional_type(data_type: &str) -> bool {
    matches!(
        data_type.trim().to_ascii_lowercase().as_str(),
        "time" | "datetime" | "timestamp"
    )
}

/// Render one column definition for `CREATE`/`ALTER TABLE`.
fn column_sql(column: &ColumnDef) -> String {
    let mut sql = quote_identifier(&column.name);
    sql.push(' ');
    sql.push_str(column.data_type.trim());

    let trimmed_length = column.length.trim();
    let formatted_length;
    // A member list is always written from its parsed values, so a list typed without quotes
    // (`high, slow`) or with mixed quoting (`'high', slow`) still produces valid DDL.
    let length = if is_member_list_type(&column.data_type) {
        formatted_length = format_member_list(&parse_member_list(trimmed_length));
        formatted_length.as_str()
    } else {
        // `0` means "no length" for every type here (an `int(0)` is written as `int`), and a
        // length-less `varchar` is not valid SQL. A string type therefore takes MySQL's own
        // default, 255, which is what Navicat writes for an empty 长度 cell.
        match default_column_length(&column.data_type) {
            Some(default) if trimmed_length.is_empty() || trimmed_length == "0" => default,
            _ => trimmed_length,
        }
    };
    let decimals = column.decimals.trim();
    if !length.is_empty() && length != "0" && !type_ignores_length(&column.data_type) {
        sql.push('(');
        sql.push_str(length);
        if !decimals.is_empty() && decimals != "0" && !is_member_list_type(&column.data_type) {
            sql.push(',');
            sql.push_str(decimals);
        }
        sql.push(')');
    }

    if column.unsigned && is_numeric_type(&column.data_type) {
        sql.push_str(" unsigned");
    }
    if column.zerofill && is_numeric_type(&column.data_type) {
        sql.push_str(" zerofill");
    }
    if !column.charset.trim().is_empty() {
        sql.push_str(" CHARACTER SET ");
        sql.push_str(column.charset.trim());
    }
    if !column.collation.trim().is_empty() {
        sql.push_str(" COLLATE ");
        sql.push_str(column.collation.trim());
    }

    let generated = column.generated.trim();
    if !generated.is_empty() {
        sql.push_str(" GENERATED ALWAYS AS (");
        sql.push_str(generated);
        sql.push_str(if column.stored {
            ") STORED"
        } else {
            ") VIRTUAL"
        });
    }

    sql.push_str(if column.nullable {
        " NULL"
    } else {
        " NOT NULL"
    });

    if generated.is_empty() {
        if let Some(default) = format_default(column, &column.default) {
            sql.push(' ');
            sql.push_str(&default);
        }
        if column.auto_increment {
            sql.push_str(" AUTO_INCREMENT");
        }
    }
    if !column.extra.trim().is_empty() {
        sql.push(' ');
        sql.push_str(column.extra.trim());
    }
    if !column.comment.is_empty() {
        // A comment is compared verbatim by the structure diff, so its own leading/trailing
        // spaces are part of the definition and must be written back unchanged.
        sql.push_str(" COMMENT ");
        sql.push_str(&quote_literal(&column.comment));
    }
    sql
}

/// One column of an index with MySQL's per-column options: a prefix length (子部分) and/or a
/// descending sort.
pub(crate) fn index_column_sql(column: &IndexColumnDef) -> String {
    let mut sql = quote_identifier(&column.name);
    let prefix = column.prefix_length.trim();
    if !prefix.is_empty() {
        sql.push('(');
        sql.push_str(prefix);
        sql.push(')');
    }
    if column.descending {
        sql.push_str(" DESC");
    }
    sql
}

fn index_sql(index: &IndexDef) -> String {
    let columns = index
        .columns
        .iter()
        .map(index_column_sql)
        .collect::<Vec<_>>()
        .join(", ");
    if index.primary {
        return format!("PRIMARY KEY ({columns})");
    }

    let kind = match index.index_type.to_ascii_uppercase().as_str() {
        "FULLTEXT" => "FULLTEXT ",
        "SPATIAL" => "SPATIAL ",
        _ => "",
    };
    let unique = if index.unique && kind.is_empty() {
        "UNIQUE "
    } else {
        ""
    };
    let mut sql = format!(
        "{unique}{kind}INDEX {} ({columns})",
        quote_identifier(&index.name)
    );
    if !index.comment.trim().is_empty() {
        sql.push_str(" COMMENT ");
        sql.push_str(&quote_literal(index.comment.trim()));
    }
    sql
}

/// One `[CONSTRAINT name] CHECK (...)` clause of a `CREATE TABLE`.
fn check_sql(check: &CheckDef) -> String {
    let body = format!("CHECK ({})", check.expression.trim());
    if check.name.trim().is_empty() {
        body
    } else {
        format!("CONSTRAINT {} {body}", quote_identifier(&check.name))
    }
}

/// Drop a named check. MySQL spells it `DROP CHECK`; MariaDB spells it `DROP CONSTRAINT`.
fn drop_check_sql(engine: Engine, name: &str) -> String {
    let verb = match engine {
        Engine::MySql | Engine::StarRocks => "DROP CHECK",
        Engine::MariaDb => "DROP CONSTRAINT",
    };
    format!("{verb} {}", quote_identifier(name))
}

fn foreign_key_sql(foreign_key: &ForeignKeyDef) -> String {
    let columns = foreign_key
        .columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    let referenced = foreign_key
        .referenced_columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    let referenced_table = if foreign_key.referenced_schema.trim().is_empty() {
        quote_identifier(&foreign_key.referenced_table)
    } else {
        format!(
            "{}.{}",
            quote_identifier(foreign_key.referenced_schema.trim()),
            quote_identifier(&foreign_key.referenced_table)
        )
    };
    let constraint = if foreign_key.name.trim().is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote_identifier(&foreign_key.name))
    };
    let mut sql =
        format!("{constraint}FOREIGN KEY ({columns}) REFERENCES {referenced_table} ({referenced})");
    if !foreign_key.on_delete.trim().is_empty() {
        sql.push_str(" ON DELETE ");
        sql.push_str(foreign_key.on_delete.trim());
    }
    if !foreign_key.on_update.trim().is_empty() {
        sql.push_str(" ON UPDATE ");
        sql.push_str(foreign_key.on_update.trim());
    }
    sql
}

fn table_options_sql(options: &TableOptions) -> String {
    let mut parts = Vec::new();
    if !options.engine.trim().is_empty() {
        parts.push(format!("ENGINE={}", options.engine.trim()));
    }
    if !options.charset.trim().is_empty() {
        parts.push(format!("DEFAULT CHARACTER SET {}", options.charset.trim()));
    }
    if !options.collation.trim().is_empty() {
        parts.push(format!("COLLATE {}", options.collation.trim()));
    }
    if !options.auto_increment.trim().is_empty() && options.auto_increment.trim() != "0" {
        parts.push(format!("AUTO_INCREMENT={}", options.auto_increment.trim()));
    }
    if !options.comment.is_empty() {
        // Like a column comment, the table comment's own spaces are part of the definition.
        parts.push(format!("COMMENT={}", quote_literal(&options.comment)));
    }
    parts.join(" ")
}

/// Render a `DEFAULT ...` fragment for a column, quoting values and leaving expressions and
/// numeric literals bare.
///
/// Whether a value is numeric comes from the **column's type**, not from the characters of the
/// value: MySQL reports a `varchar` default `'00'` as the text `00`, and writing it back unquoted
/// (`DEFAULT 00`) makes the server store the number 0 — so the target kept `'0'` and a structure
/// sync could never converge on a column whose string default was all digits.
///
/// The value is used verbatim: a default of a single space is a real default, and trimming it
/// dropped the `DEFAULT` clause entirely.
fn format_default(column: &ColumnDef, value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let upper = value.to_ascii_uppercase();
    if upper == "NULL" {
        return Some("DEFAULT NULL".to_string());
    }
    // `CURRENT_TIMESTAMP` & co. are only expressions for temporal columns; a `varchar` default
    // with that text is a literal.
    let temporal = matches!(
        column.data_type.trim().to_ascii_lowercase().as_str(),
        "timestamp" | "datetime" | "date" | "time"
    );
    let expression = (temporal
        && (upper.starts_with("CURRENT_TIMESTAMP")
            || upper.starts_with("CURRENT_DATE")
            || upper.starts_with("CURRENT_TIME")
            || upper.starts_with("NOW(")))
        || upper.starts_with("UUID(")
        || value.starts_with('(')
        || upper.starts_with("B'")
        || upper.starts_with("0X")
        // MariaDB reports a string default already quoted; MySQL does not.
        || (value.len() >= 2 && value.starts_with('\'') && value.ends_with('\''));
    if expression {
        return Some(format!("DEFAULT {value}"));
    }
    if is_numeric_type(&column.data_type) && value.trim().parse::<f64>().is_ok() {
        return Some(format!("DEFAULT {}", value.trim()));
    }
    Some(format!("DEFAULT {}", quote_literal(value)))
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn quote_identifier(identifier: &str) -> String {
    format!("`{}`", identifier.replace('`', "``"))
}

/// Build the `ALTER DATABASE` script for the charset/collation that changed between `original`
/// and `modified`. Empty when neither changed (or the new value is blank).
fn alter_database_sql(
    name: &str,
    original: &DatabaseOptions,
    modified: &DatabaseOptions,
) -> String {
    let mut clauses = Vec::new();
    if modified.charset != original.charset && !modified.charset.trim().is_empty() {
        clauses.push(format!("CHARACTER SET {}", modified.charset.trim()));
    }
    if modified.collation != original.collation && !modified.collation.trim().is_empty() {
        clauses.push(format!("COLLATE {}", modified.collation.trim()));
    }
    if clauses.is_empty() {
        return String::new();
    }
    format!(
        "ALTER DATABASE {} {};",
        quote_identifier(name),
        clauses.join(" ")
    )
}

/// Read a text column by any of its candidate names (case-insensitive), tolerating a missing
/// column (older servers) or a `NULL` value. Temporal columns (`CREATED`, `LAST_ALTERED`) are
/// decoded as datetimes and formatted.
/// One cell of a text `SHOW` result as a string (`NULL` stays `None`).
fn show_text(row: &[CellValue], index: usize) -> Option<String> {
    match row.get(index) {
        Some(CellValue::Text(value)) => Some(value.clone()),
        Some(CellValue::Null) | None => None,
        Some(other) => Some(other.as_display()),
    }
}

/// Split a `SHOW FULL COLUMNS` type (`int(11) unsigned`, `decimal(20,6)`, `enum('a','b')`) into
/// the designer's `data_type`, length, decimals, unsigned and zerofill fields.
fn parse_show_column_type(raw: &str) -> (String, String, String, bool, bool) {
    let mut rest = raw.trim().to_string();
    let lower = rest.to_ascii_lowercase();
    let unsigned = lower.contains(" unsigned");
    let zerofill = lower.contains(" zerofill");
    if let Some(index) = rest.to_ascii_lowercase().find(" unsigned") {
        rest.truncate(index);
    }
    if let Some(index) = rest.to_ascii_lowercase().find(" zerofill") {
        rest.truncate(index);
    }

    let (data_type, arguments) = match rest.find('(') {
        Some(open) => {
            let close = rest.rfind(')').unwrap_or(rest.len());
            (
                rest[..open].trim().to_ascii_lowercase(),
                rest[open + 1..close].trim().to_string(),
            )
        }
        None => (rest.trim().to_ascii_lowercase(), String::new()),
    };

    let (length, decimals) = if matches!(
        data_type.as_str(),
        "decimal" | "numeric" | "double" | "float"
    ) {
        match arguments.split_once(',') {
            Some((length, decimals)) => (length.trim().to_string(), decimals.trim().to_string()),
            None => (arguments, "0".to_string()),
        }
    } else {
        (arguments, "0".to_string())
    };

    (data_type, length, decimals, unsigned, zerofill)
}

pub(crate) fn column_text(row: &MySqlRow, names: &[&str]) -> Option<String> {
    for name in names {
        let Some(index) = row
            .columns()
            .iter()
            .position(|column| column.name().eq_ignore_ascii_case(name))
        else {
            continue;
        };
        if let Ok(value) = row.try_get::<Option<String>, _>(index) {
            return value;
        }
        if let Ok(value) = row.try_get::<Option<DateTime<Utc>>, _>(index) {
            return value.map(|value| value.naive_utc().format("%Y-%m-%d %H:%M:%S").to_string());
        }
    }
    None
}

/// Escape a string for use inside a single-quoted SQL literal (used by `SHOW ... LIKE '<name>'`,
/// which cannot bind parameters).
fn escape_string_literal(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "''")
}

/// The display text of a cell, or `None` for `NULL`/binary values.
fn text_value(cell: &CellValue) -> Option<String> {
    match cell {
        CellValue::Null | CellValue::Bytes(_) => None,
        other => Some(other.as_display()),
    }
}

/// A `SHOW TABLE STATUS` row as the object list's overview. The column names are the server's own
/// (`Name`, `Engine`, `Rows`, ...), so both the single-table info pane and the bulk listing parse
/// them the same way.
fn table_status_from(columns: &[ColumnInfo], row: &[CellValue]) -> TableStatus {
    let value = |name: &str| -> Option<&CellValue> {
        columns
            .iter()
            .position(|column| column.name.eq_ignore_ascii_case(name))
            .and_then(|index| row.get(index))
    };
    TableStatus {
        engine: value("Engine").and_then(text_value),
        rows: value("Rows").and_then(u64_value),
        auto_increment: value("Auto_increment").and_then(u64_value),
        row_format: value("Row_format").and_then(text_value),
        created: value("Create_time").and_then(text_value),
        updated: value("Update_time").and_then(text_value),
        checked: value("Check_time").and_then(text_value),
        index_length: value("Index_length").and_then(u64_value),
        data_length: value("Data_length").and_then(u64_value),
        max_data_length: value("Max_data_length").and_then(u64_value),
        data_free: value("Data_free").and_then(u64_value),
        collation: value("Collation").and_then(text_value),
        create_options: value("Create_options").and_then(text_value),
        comment: value("Comment").and_then(text_value),
        ttl: None,
        preview: None,
    }
}

/// The numeric value of a cell, or `None` when it is not a number.
fn u64_value(cell: &CellValue) -> Option<u64> {
    match cell {
        CellValue::Uint(value) => Some(*value),
        CellValue::Int(value) => u64::try_from(*value).ok(),
        CellValue::Float(value) => Some(*value as u64),
        CellValue::Text(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// Rows per `INSERT` statement while restoring a table.
const RESTORE_INSERT_BATCH_ROWS: usize = 1_000;

/// Byte budget per `INSERT` statement while restoring a table, keeping a statement comfortably
/// under the server's `max_allowed_packet`.
const RESTORE_INSERT_BATCH_BYTES: usize = 4 * 1024 * 1024;

/// Drop a trailing semicolon and surrounding whitespace from a stored statement.
fn trim_statement(sql: &str) -> String {
    sql.trim().trim_end_matches(';').trim_end().to_string()
}

/// Run one statement on a pinned connection.
async fn exec_sql(connection: &mut MySqlConnection, sql: &str) -> Result<()> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
        .execute(&mut *connection)
        .await
        .map_err(map_query_error)?;
    Ok(())
}

/// Set the session's per-statement timeout. An older server without the variable
/// ([`is_unknown_system_variable`]) runs without a cap rather than failing the operation.
async fn apply_statement_timeout(
    connection: &mut MySqlConnection,
    engine: Engine,
    seconds: u64,
) -> Result<()> {
    let applied = sqlx::raw_sql(sqlx::AssertSqlSafe(engine.statement_timeout_sql(seconds)))
        .execute(&mut *connection)
        .await;
    match applied {
        Ok(_) => Ok(()),
        Err(error) if is_unknown_system_variable(&error) => Ok(()),
        Err(error) => Err(map_query_error(error)),
    }
}

/// Stream every row of a table to `on_row` one at a time.
async fn stream_rows(
    connection: &mut MySqlConnection,
    columns: &[ColumnInfo],
    types: &[String],
    sql: &str,
    on_row: &mut (dyn for<'a> FnMut(&'a str) -> Result<()> + Send),
) -> Result<u64> {
    let mut stream = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).fetch(&mut *connection);
    let mut count = 0u64;
    while let Some(item) = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)).await {
        let row = item.map_err(map_query_error)?;
        let mut tuple = String::from("(");
        for index in 0..columns.len() {
            if index > 0 {
                tuple.push_str(", ");
            }
            tuple.push_str(&render_literal(
                &decode_cell(&row, index),
                types.get(index).map(String::as_str).unwrap_or(""),
            ));
        }
        tuple.push(')');
        on_row(&tuple)?;
        count += 1;
    }
    Ok(count)
}

/// Restore one object over an already-pinned connection. Foreign key checks are disabled for the
/// duration and the inserts run inside one transaction; the caller resets the session afterwards.
async fn restore_object_on(
    connection: &mut MySqlConnection,
    database: &str,
    object: &ObjectDump,
) -> Result<()> {
    let qualified = format!(
        "{}.{}",
        quote_identifier(database),
        quote_identifier(&object.name)
    );
    let ddl = trim_statement(&object.ddl);

    // Function/view/event DDL from `SHOW CREATE` is unqualified, so pin the schema context.
    connection
        .select_database(database)
        .await
        .map_err(map_query_error)?;

    match object.kind {
        BackupObjectKind::Table => {
            exec_sql(connection, "SET FOREIGN_KEY_CHECKS=0").await?;
            exec_sql(connection, &format!("DROP TABLE IF EXISTS {qualified}")).await?;
            if !ddl.is_empty() {
                exec_sql(connection, &ddl).await?;
            }
            if !object.fields.is_empty() && !object.rows.is_empty() {
                let columns = object
                    .fields
                    .iter()
                    .map(|field| quote_identifier(field))
                    .collect::<Vec<_>>()
                    .join(", ");
                exec_sql(connection, "START TRANSACTION").await?;
                let mut batch: Vec<&str> = Vec::new();
                let mut bytes = 0usize;
                for row in &object.rows {
                    if !batch.is_empty()
                        && (batch.len() >= RESTORE_INSERT_BATCH_ROWS
                            || bytes + row.len() + 2 > RESTORE_INSERT_BATCH_BYTES)
                    {
                        insert_batch(connection, &qualified, &columns, &batch).await?;
                        batch.clear();
                        bytes = 0;
                    }
                    bytes += row.len() + 2;
                    batch.push(row);
                }
                if !batch.is_empty() {
                    insert_batch(connection, &qualified, &columns, &batch).await?;
                }
                exec_sql(connection, "COMMIT").await?;
            }
            for trigger in &object.trigger_ddl {
                let trigger = trim_statement(trigger);
                if !trigger.is_empty() {
                    exec_sql(connection, &trigger).await?;
                }
            }
        }
        BackupObjectKind::View => {
            exec_sql(connection, &format!("DROP VIEW IF EXISTS {qualified}")).await?;
            if !ddl.is_empty() {
                exec_sql(connection, &ddl).await?;
            }
        }
        BackupObjectKind::Function => {
            // The DDL says whether this is a function or a procedure, and the correct kind must
            // be dropped; `DROP FUNCTION` on a procedure (and vice versa) errors.
            let is_procedure = ddl.to_ascii_uppercase().contains(" PROCEDURE ");
            let verb = if is_procedure {
                "PROCEDURE"
            } else {
                "FUNCTION"
            };
            exec_sql(connection, &format!("DROP {verb} IF EXISTS {qualified}")).await?;
            if !ddl.is_empty() {
                exec_sql(connection, &ddl).await?;
            }
        }
        BackupObjectKind::Event => {
            exec_sql(connection, &format!("DROP EVENT IF EXISTS {qualified}")).await?;
            if !ddl.is_empty() {
                exec_sql(connection, &ddl).await?;
            }
        }
    }
    Ok(())
}

/// Run one multi-row `INSERT` built from a batch of value tuples.
async fn insert_batch(
    connection: &mut MySqlConnection,
    qualified: &str,
    columns: &str,
    rows: &[&str],
) -> Result<()> {
    let sql = format!(
        "INSERT INTO {qualified} ({columns}) VALUES {}",
        rows.join(", ")
    );
    exec_sql(connection, &sql).await
}

/// Whether a column's reported type (`bit`, `bit(8)`, MySQL's `column_type`) is a `BIT` column.
fn is_bit_column_type(data_type: &str) -> bool {
    data_type
        .trim()
        .split(|character: char| character == '(' || character.is_ascii_whitespace())
        .next()
        .is_some_and(|base| base.eq_ignore_ascii_case("bit"))
}

/// Whether `name` is a `BIT` column of the table whose columns were loaded for an edit.
fn is_bit_column(columns: &[ColumnInfo], name: &str) -> bool {
    columns
        .iter()
        .find(|column| column.name.eq_ignore_ascii_case(name))
        .is_some_and(|column| is_bit_column_type(&column.data_type))
}

/// Parse one grid edit value for a `BIT` column into the unsigned integer MySQL stores.
///
/// The grid shows a `BIT` value as its decimal number; users (and SQL copied from elsewhere)
/// also type MySQL's binary (`b'1010'`, `0b1010`) or hex (`0xFF`) literal, all of which mean
/// the same bits. `None` leaves the text for the server to accept or reject, so an invalid
/// value still surfaces the server's own error instead of silently becoming zero.
fn parse_bit_value(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("b'")
        .or_else(|| trimmed.strip_prefix("B'"))
    {
        return parse_bit_digits(rest.strip_suffix('\'')?);
    }
    if let Some(digits) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        return parse_bit_digits(digits);
    }
    if let Some(digits) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if digits.is_empty() || digits.len() > 16 {
            return None;
        }
        return u64::from_str_radix(digits, 16).ok();
    }
    trimmed.parse::<u64>().ok()
}

/// The bits of a MySQL binary literal (`1010`); MySQL's `BIT` holds at most 64 bits, and a
/// longer literal stays text so the server reports its own data-too-long error.
fn parse_bit_digits(digits: &str) -> Option<u64> {
    if digits.is_empty() || digits.len() > 64 {
        return None;
    }
    let mut value = 0u64;
    for digit in digits.chars() {
        match digit {
            '0' => value <<= 1,
            '1' => value = (value << 1) | 1,
            _ => return None,
        }
    }
    Some(value)
}

/// One edit value ready for a write statement; `BIT` columns take the numeric form because
/// MySQL rejects an ordinary string parameter for a bit column (ASCII `'0'` is six bits wide
/// and fails a `BIT(1)` with error 1406, the report in issue #144).
#[derive(Debug, Clone, PartialEq, Eq)]
enum EditBind {
    Null,
    Bit(u64),
    Text(String),
}

impl EditBind {
    fn sql_literal(&self) -> String {
        match self {
            Self::Null => "NULL".to_string(),
            Self::Bit(bits) => bits.to_string(),
            Self::Text(text) => quote_mysql_string(text),
        }
    }
}

fn edit_bind(value: &Option<String>, bit: bool) -> EditBind {
    match value {
        None => EditBind::Null,
        Some(text) => match bit.then(|| parse_bit_value(text)).flatten() {
            Some(bits) => EditBind::Bit(bits),
            None => EditBind::Text(text.clone()),
        },
    }
}

/// Render one decoded cell as a SQL value literal. The column type is needed only for `BIT`,
/// whose literals are written as `b'...'`.
fn render_literal(value: &CellValue, column_type: &str) -> String {
    if is_bit_column_type(column_type) {
        let bits = match value {
            CellValue::Null => return "NULL".to_string(),
            CellValue::Bool(value) => u64::from(*value),
            CellValue::Int(value) => (*value).max(0) as u64,
            CellValue::Uint(value) => *value,
            CellValue::Float(value) => (*value).max(0.0) as u64,
            CellValue::Bytes(bytes) => bytes
                .iter()
                .fold(0u64, |acc, byte| (acc << 8) | u64::from(*byte)),
            CellValue::Text(text) => parse_bit_value(text).unwrap_or(0),
            CellValue::Geometry { .. } => 0,
        };
        return format!("b'{bits:b}'");
    }

    match value {
        CellValue::Null => "NULL".to_string(),
        CellValue::Bool(value) => u8::from(*value).to_string(),
        CellValue::Int(value) => value.to_string(),
        CellValue::Uint(value) => value.to_string(),
        CellValue::Float(value) => {
            if value.is_finite() {
                value.to_string()
            } else {
                "NULL".to_string()
            }
        }
        CellValue::Text(text) => quote_mysql_string(text),
        CellValue::Bytes(bytes) => {
            let mut hex = String::with_capacity(bytes.len() * 2 + 2);
            hex.push_str("0x");
            for byte in bytes {
                hex.push_str(&format!("{byte:02X}"));
            }
            hex
        }
        CellValue::Geometry { wkt, srid } => match srid {
            Some(srid) => format!("ST_GeomFromText({}, {srid})", quote_mysql_string(wkt)),
            None => format!("ST_GeomFromText({})", quote_mysql_string(wkt)),
        },
    }
}

/// Render one already-decoded cell string as a SQL literal for the text protocol. `None` is SQL
/// `NULL` (never an empty string), matching the grid's `CellValue::as_edit_value` contract.
fn edit_value_sql(value: &Option<String>, bit: bool) -> String {
    edit_bind(value, bit).sql_literal()
}

/// Quote a string as a MySQL literal, escaping the characters MySQL treats specially inside
/// single quotes. The result is valid both in a restore `INSERT` and in an extracted script.
fn quote_mysql_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for character in value.chars() {
        match character {
            '\0' => out.push_str("\\0"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{1a}' => out.push_str("\\Z"),
            _ => out.push(character),
        }
    }
    out.push('\'');
    out
}

/// One value in a statement generated by this module. The binary protocol binds it as a typed
/// parameter; the text protocol (used for MySQL-protocol proxies that reject `COM_STMT_PREPARE`)
/// renders it as a literal.
pub(crate) enum BoundValue<'a> {
    Text(&'a str),
    /// A value compared with a numeric column: written as a bare numeric literal in text SQL when
    /// it is one, otherwise as an ordinary string literal.
    Numeric(&'a str),
    /// A numeric value bound as an unsigned integer, for columns (a `BIT`) that do not compare
    /// against a string parameter.
    Unsigned(u64),
    Number(i64),
}

impl BoundValue<'_> {
    fn literal(&self) -> String {
        match self {
            Self::Text(value) => bound_text_literal(value),
            Self::Numeric(value) => {
                if is_numeric_literal(value) {
                    value.trim().to_string()
                } else {
                    bound_text_literal(value)
                }
            }
            Self::Unsigned(value) => value.to_string(),
            Self::Number(value) => value.to_string(),
        }
    }
}

/// A bound value in a generated statement as the text protocol sees it: a comparison against a
/// numeric column can be written as a bare number, while every other value is a standard quoted
/// SQL string literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilterBind {
    pub value: String,
    pub numeric: bool,
    /// The parsed value of a `BIT` column comparison; MySQL compares a bit column numerically
    /// only against a numeric parameter, never against a string like `'1'`.
    pub bit: Option<u64>,
}

impl FilterBind {
    fn text(value: String) -> Self {
        Self {
            value,
            numeric: false,
            bit: None,
        }
    }

    fn column(value: String, numeric: bool) -> Self {
        Self {
            value,
            numeric,
            bit: None,
        }
    }

    fn bit(bits: u64) -> Self {
        Self {
            value: bits.to_string(),
            numeric: true,
            bit: Some(bits),
        }
    }

    fn bound(&self) -> BoundValue<'_> {
        if let Some(bits) = self.bit {
            BoundValue::Unsigned(bits)
        } else if self.numeric {
            BoundValue::Numeric(&self.value)
        } else {
            BoundValue::Text(&self.value)
        }
    }
}

/// A comparison value for a column; a `BIT` column parses numeric/bit literals into their
/// numeric value so the comparison works in both the prepared and the text protocol.
fn filter_bind(value: &str, numeric: bool, bit: bool) -> FilterBind {
    if bit && let Some(bits) = parse_bit_value(value) {
        return FilterBind::bit(bits);
    }
    FilterBind::column(value.to_string(), numeric)
}

/// A bound value as a standard single-quoted SQL literal for the text protocol. Single quotes use
/// SQL's doubled form (valid under `NO_BACKSLASH_ESCAPES` too), while backslashes and control
/// characters use MySQL's standard escapes for the default mode.
fn bound_text_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for character in value.chars() {
        match character {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{1a}' => out.push_str("\\Z"),
            _ => out.push(character),
        }
    }
    out.push('\'');
    out
}

/// Rewrite SQL for MyCat's parser.
///
/// MyCat 1.5.x/1.6.x routes DDL by extracting the table name up to the first ASCII space, so a
/// newline directly after the table name stays part of the name and the lookup fails with
/// `op table not in schema`. It also only strips a `schema.` qualifier when `checkSQLschema` is
/// enabled, while the logical schema name is usually different from the physical database name.
/// Collapse whitespace outside literals/comments to single spaces (semantically neutral in MySQL)
/// and drop the selected logical schema qualifier from table references.
fn mycat_sql(sql: &str, schema: Option<&str>) -> String {
    let bytes = sql.as_bytes();
    let schema = schema.filter(|value| !value.is_empty());
    let mut out = String::with_capacity(sql.len());
    let mut index = 0;
    let mut pending_space = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_whitespace() {
            pending_space = true;
            index += 1;
            continue;
        }
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let end = sql[index + 2..]
                .find("*/")
                .map(|offset| index + 2 + offset + 2)
                .unwrap_or(bytes.len());
            flush_space(&mut out, &mut pending_space);
            out.push_str(&sql[index..end]);
            pending_space = true;
            index = end;
            continue;
        }
        if byte == b'#'
            || (byte == b'-'
                && bytes.get(index + 1) == Some(&b'-')
                && is_line_comment_start(bytes, index + 2))
        {
            let end = bytes[index..]
                .iter()
                .position(|candidate| *candidate == b'\n' || *candidate == b'\r')
                .map(|offset| index + offset)
                .unwrap_or(bytes.len());
            flush_space(&mut out, &mut pending_space);
            out.push_str(&sql[index..end]);
            if end < bytes.len() {
                index = if bytes[end] == b'\r' && bytes.get(end + 1) == Some(&b'\n') {
                    end + 2
                } else {
                    end + 1
                };
                // Keep the newline that terminates the comment; it also separates the next token.
                out.push('\n');
                pending_space = false;
            } else {
                index = end;
                pending_space = false;
            }
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            let end = quoted_literal_end(bytes, index);
            flush_space(&mut out, &mut pending_space);
            out.push_str(&sql[index..end]);
            index = end;
            continue;
        }
        if byte == b'`' {
            let (end, content_end) = backtick_token(bytes, index);
            if let Some(schema) = schema
                && backtick_equals(&sql[index + 1..content_end], schema)
                && let Some(next) = schema_qualifier_end(bytes, end)
            {
                index = next;
                continue;
            }
            flush_space(&mut out, &mut pending_space);
            out.push_str(&sql[index..end]);
            index = end;
            continue;
        }
        if is_identifier_byte(byte) {
            let start = index;
            index += 1;
            while index < bytes.len() && is_identifier_byte(bytes[index]) {
                index += 1;
            }
            if let Some(schema) = schema
                && sql[start..index].eq_ignore_ascii_case(schema)
                && let Some(next) = schema_qualifier_end(bytes, index)
            {
                index = next;
                continue;
            }
            flush_space(&mut out, &mut pending_space);
            out.push_str(&sql[start..index]);
            continue;
        }
        flush_space(&mut out, &mut pending_space);
        out.push(byte as char);
        index += 1;
    }
    out
}

fn flush_space(out: &mut String, pending_space: &mut bool) {
    if *pending_space && !out.is_empty() && !out.ends_with(' ') && !out.ends_with('\n') {
        out.push(' ');
    }
    *pending_space = false;
}

fn is_line_comment_start(bytes: &[u8], position: usize) -> bool {
    match bytes.get(position) {
        None => true,
        Some(byte) => byte.is_ascii_whitespace() || *byte < 0x20,
    }
}

fn quoted_literal_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut index = start + 1;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\\' {
            index += 2;
            continue;
        }
        if byte == quote {
            if bytes.get(index + 1) == Some(&quote) {
                index += 2;
                continue;
            }
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn backtick_token(bytes: &[u8], start: usize) -> (usize, usize) {
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'`' {
            if bytes.get(index + 1) == Some(&b'`') {
                index += 2;
                continue;
            }
            return (index + 1, index);
        }
        index += 1;
    }
    (bytes.len(), bytes.len())
}

fn backtick_equals(content: &str, schema: &str) -> bool {
    if content.contains("``") {
        content.replace("``", "`").eq_ignore_ascii_case(schema)
    } else {
        content.eq_ignore_ascii_case(schema)
    }
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// Position after the identifier following a `schema.` qualifier, or `None` when the dot does
/// not introduce an identifier (for example `GRANT ... ON schema.*`).
fn schema_qualifier_end(bytes: &[u8], position: usize) -> Option<usize> {
    let mut index = position;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if bytes.get(index) != Some(&b'.') {
        return None;
    }
    index += 1;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    match bytes.get(index) {
        Some(byte) if *byte == b'`' || is_identifier_byte(*byte) => Some(index),
        _ => None,
    }
}

/// Replace every `?` of a generated statement with the next bound value, leaving `?` inside
/// backtick-quoted identifiers or single-quoted literals alone. Only statements built by this
/// module are rendered here, so the placeholders are always the binds given alongside them.
/// Render a SQL statement with `?` placeholders as a text-protocol statement, replacing each
/// placeholder with its bound literal in order.
pub(crate) fn text_statement(sql: &str, binds: &[BoundValue<'_>]) -> String {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut binds = binds.iter();
    let mut quote: Option<char> = None;
    for character in sql.chars() {
        if let Some(delimiter) = quote {
            out.push(character);
            if character == delimiter {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '`' => {
                quote = Some(character);
                out.push(character);
            }
            '?' => match binds.next() {
                Some(bind) => out.push_str(&bind.literal()),
                None => out.push(character),
            },
            _ => out.push(character),
        }
    }
    out
}

/// Order an unsorted page by its primary key, so paging and the reload after a write are stable.
/// MySQL does not guarantee row order without `ORDER BY`; a table with no primary key keeps the
/// engine's natural order.
fn default_order_clause(columns: &[ColumnInfo]) -> String {
    let keys: Vec<String> = columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| quote_identifier(&column.name))
        .collect();
    if keys.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", keys.join(", "))
    }
}

/// Build the ` ORDER BY ...` fragment for a page request, or an empty string when unsorted.
fn order_clause(page: &PageRequest) -> String {
    if page.order_by.is_empty() {
        return String::new();
    }
    let terms = page
        .order_by
        .iter()
        .map(|sort| {
            format!(
                "{} {}",
                quote_identifier(&sort.column),
                if sort.descending { "DESC" } else { "ASC" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(" ORDER BY {terms}")
}

/// Build the ` WHERE ...` fragment for a page request's filter tree, together with the values to
/// bind in placeholder order.
#[cfg(test)]
fn filter_clause(filter: &[FilterNode]) -> (String, Vec<String>) {
    let (clause, binds) = filter_clause_with(filter, &[]);
    (clause, binds.into_iter().map(|bind| bind.value).collect())
}

/// The `WHERE` fragment for a filter tree with the table's columns, so each comparison knows whether
/// it targets a numeric column and can be written as a bare number in a text-protocol statement.
fn filter_clause_with(filter: &[FilterNode], columns: &[ColumnInfo]) -> (String, Vec<FilterBind>) {
    let mut binds: Vec<FilterBind> = Vec::new();
    match filter_fragment(filter, columns, &mut binds) {
        Some(expr) => (format!(" WHERE {expr}"), binds),
        None => (String::new(), Vec::new()),
    }
}

/// Render one sibling list as an `AND`/`OR` joined expression, or `None` when nothing enabled is
/// left to filter on. Binds are appended in placeholder order; a skipped node never adds any.
fn filter_fragment(
    filter: &[FilterNode],
    columns: &[ColumnInfo],
    binds: &mut Vec<FilterBind>,
) -> Option<String> {
    let mut clauses: Vec<String> = Vec::new();

    for node in filter {
        let piece = match node {
            FilterNode::Condition(condition) => condition_piece(condition, columns, binds),
            FilterNode::Group(group) => {
                if !group.enabled {
                    None
                } else {
                    filter_fragment(&group.children, columns, binds)
                        .map(|inner| format!("({inner})"))
                }
            }
        };
        let Some(piece) = piece else {
            continue;
        };

        if clauses.is_empty() {
            clauses.push(piece);
        } else {
            let conjunction = match node.conjunction() {
                FilterConjunction::And => "AND",
                FilterConjunction::Or => "OR",
            };
            clauses.push(format!("{conjunction} {piece}"));
        }
    }

    (!clauses.is_empty()).then(|| clauses.join(" "))
}

/// Render a single condition, or `None` when it is disabled/incomplete (in which case nothing is
/// bound either).
fn condition_piece(
    condition: &FilterCondition,
    columns: &[ColumnInfo],
    binds: &mut Vec<FilterBind>,
) -> Option<String> {
    if !condition.enabled || condition.column.is_empty() {
        return None;
    }
    let operator = condition.operator;
    if operator.needs_value() && condition.value.is_empty() {
        return None;
    }
    if operator.needs_second_value() && condition.value2.is_empty() {
        return None;
    }

    let column = quote_identifier(&condition.column);
    let definition = columns
        .iter()
        .find(|column| column.name.eq_ignore_ascii_case(&condition.column));
    let numeric = definition.is_some_and(|column| is_numeric_type(&column.data_type));
    let bit = definition.is_some_and(|column| is_bit_column_type(&column.data_type));
    let piece = match operator {
        FilterOperator::Equal => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} = ?")
        }
        FilterOperator::NotEqual => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} <> ?")
        }
        FilterOperator::LessThan => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} < ?")
        }
        FilterOperator::LessOrEqual => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} <= ?")
        }
        FilterOperator::GreaterThan => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} > ?")
        }
        FilterOperator::GreaterOrEqual => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            format!("{column} >= ?")
        }
        FilterOperator::Contains => {
            binds.push(FilterBind::text(format!("%{}%", condition.value)));
            format!("{column} LIKE ?")
        }
        FilterOperator::NotContains => {
            binds.push(FilterBind::text(format!("%{}%", condition.value)));
            format!("{column} NOT LIKE ?")
        }
        FilterOperator::StartsWith => {
            binds.push(FilterBind::text(format!("{}%", condition.value)));
            format!("{column} LIKE ?")
        }
        FilterOperator::NotStartsWith => {
            binds.push(FilterBind::text(format!("{}%", condition.value)));
            format!("{column} NOT LIKE ?")
        }
        FilterOperator::EndsWith => {
            binds.push(FilterBind::text(format!("%{}", condition.value)));
            format!("{column} LIKE ?")
        }
        FilterOperator::NotEndsWith => {
            binds.push(FilterBind::text(format!("%{}", condition.value)));
            format!("{column} NOT LIKE ?")
        }
        FilterOperator::IsNull => format!("{column} IS NULL"),
        FilterOperator::IsNotNull => format!("{column} IS NOT NULL"),
        FilterOperator::IsEmpty => format!("({column} IS NULL OR {column} = '')"),
        FilterOperator::IsNotEmpty => format!("({column} IS NOT NULL AND {column} <> '')"),
        FilterOperator::Between => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            binds.push(filter_bind(&condition.value2, numeric, bit));
            format!("{column} BETWEEN ? AND ?")
        }
        FilterOperator::NotBetween => {
            binds.push(filter_bind(&condition.value, numeric, bit));
            binds.push(filter_bind(&condition.value2, numeric, bit));
            format!("{column} NOT BETWEEN ? AND ?")
        }
        FilterOperator::InList => {
            let values = condition.list_values();
            if values.is_empty() {
                return None;
            }
            let placeholders = vec!["?"; values.len()].join(", ");
            binds.extend(values.iter().map(|value| filter_bind(value, numeric, bit)));
            format!("{column} IN ({placeholders})")
        }
        FilterOperator::NotInList => {
            let values = condition.list_values();
            if values.is_empty() {
                return None;
            }
            let placeholders = vec!["?"; values.len()].join(", ");
            binds.extend(values.iter().map(|value| filter_bind(value, numeric, bit)));
            format!("{column} NOT IN ({placeholders})")
        }
    };

    Some(piece)
}

/// Map a sqlx error to a Navicat-style message: `<code> - <message>` for MySQL server errors.
pub(crate) fn map_query_error(error: sqlx::Error) -> Error {
    if let sqlx::Error::Database(database_error) = &error
        && let Some(mysql_error) =
            database_error.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
    {
        return Error::Query(format!(
            "{} - {}",
            mysql_error.number(),
            mysql_error.message()
        ));
    }
    Error::Query(error.to_string())
}

/// Whether a text-protocol query failed because it names a column the server does not have
/// (MySQL error 1054, already rendered as `"1054 - ..."` by [`map_query_error`]).
fn is_unknown_column_text_error(error: &Error) -> bool {
    error.to_string().starts_with("1054 -")
}

/// Whether a query failed with `1109 ER_UNKNOWN_TABLE` (an `information_schema` table the server
/// predates), as `map_query_error` renders it.
fn is_unknown_table_text_error(error: &Error) -> bool {
    error.to_string().starts_with("1109 -")
}

/// Whether a catalog query failed because the server (or the logged-in account) has no usable
/// `INFORMATION_SCHEMA`. MySQL-compatible middlewares (OceanBase, MyCat, ...) and a few restricted
/// cloud accounts answer `1049 Unknown database 'information_schema'`, `1044 Access denied ... to
/// database 'information_schema'` or `1109 Unknown table ... in information_schema`; every catalog
/// read then has to use the classic `SHOW` statements (issue #91).
fn is_information_schema_error(error: &sqlx::Error) -> bool {
    if let sqlx::Error::Database(database_error) = error
        && let Some(mysql_error) =
            database_error.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
        && matches!(mysql_error.number(), 1044 | 1049 | 1109)
    {
        return mysql_error
            .message()
            .to_ascii_lowercase()
            .contains("information_schema");
    }
    false
}

/// The same test on an error already rendered by [`map_query_error`] (`"1049 - ..."`).
fn is_information_schema_text_error(error: &Error) -> bool {
    let message = error.to_string();
    let lower = message.to_ascii_lowercase();
    lower.contains("information_schema")
        && ["1044 - ", "1049 - ", "1109 - "]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

/// Whether a MySQL-protocol middleware rejected the statement with
/// `1047 ER_UNKNOWN_COM_ERROR` ("Unknown command"). Proxies such as UDAL/TeleDB's DBProxy answer
/// statements their own parser cannot route with this generic error, which `map_query_error`
/// renders as `<code> - <message>`.
fn is_unknown_command_error(error: &sqlx::Error) -> bool {
    mysql_error_number(error) == Some(1047)
}

/// Whether a prepared statement failed because the server does not offer server-side prepares.
/// OceanBase 3.x keeps the MySQL wire protocol but disables `COM_STMT_PREPARE` by default and
/// answers `1235 ... while parameter _ob_enable_prepared_statement is disabled, prepared
/// statement not supported`; the catalog then reads over the text protocol, as it does for
/// proxies that reject prepares (issue #62).
fn is_prepare_unsupported_error(error: &sqlx::Error) -> bool {
    let sqlx::Error::Database(database_error) = error else {
        return false;
    };
    let message = database_error.message().to_ascii_lowercase();
    // OceanBase 3.x: "... while parameter _ob_enable_prepared_statement is disabled,
    // prepared statement not supported".
    if message.contains("prepared statement")
        && (message.contains("not supported") || message.contains("disabled"))
    {
        return true;
    }
    // MyCat answers `COM_STMT_PREPARE` with `1047 - Prepare unsupported!` (issue #160). Match
    // the wording rather than the error number alone, which other proxies also use for
    // statements their router cannot handle.
    message.contains("prepare")
        && (message.contains("unsupported") || message.contains("not supported"))
}

/// Whether the error is MyCat 1.5.x rejecting `COM_STMT_PREPARE` with `1047 - Prepare
/// unsupported!`. Unlike OceanBase with server-side prepares disabled, MyCat is a routing proxy:
/// without a current database selected it answers `3000 - No MyCAT Database selected` to metadata
/// and DDL statements, so it needs the same current-database treatment as other proxies.
pub(crate) fn is_mycat_prepare_unsupported(error: &sqlx::Error) -> bool {
    let sqlx::Error::Database(database_error) = error else {
        return false;
    };
    let message = database_error.message().to_ascii_lowercase();
    message.contains("prepare")
        && message.contains("unsupported")
        && !message.contains("prepared statement")
}

/// The catalog fallbacks run when a server cannot answer the prepared catalog query: a proxy
/// that rejects prepares or demands a current database first, or OceanBase with server-side
/// prepares disabled.
fn is_prepare_fallback_error(error: &sqlx::Error) -> bool {
    is_unknown_command_error(error)
        || is_no_database_error(error)
        || is_prepare_unsupported_error(error)
}

/// Whether the server (a middleware that routes each statement itself, such as UDAL/TeleDB's
/// DBProxy or MyCat) refused the statement because its session has no current database. UDAL
/// answers `1046 ER_NO_DB_ERROR`, MyCat answers `3000 - No MyCAT Database selected`; both even
/// for a query that names its database, so the database has to be selected first.
fn is_no_database_error(error: &sqlx::Error) -> bool {
    match mysql_error_number(error) {
        Some(1046 | 3000) => true,
        _ => {
            let sqlx::Error::Database(database_error) = error else {
                return false;
            };
            database_error
                .message()
                .to_ascii_lowercase()
                .contains("no mycat database selected")
        }
    }
}

/// Whether the server version names a proxy that treats the first `COM_STMT_PREPARE` as a
/// session-wide mode switch. UDAL/TeleDB's DBProxy does: it never clears the session's prepared
/// flag, and every later text query is answered with binary result-set rows, which a text reader
/// cannot decode. Such a server is only ever spoken to with the text protocol (as Navicat does).
pub(crate) fn is_prepare_sticky_proxy(version: &str) -> bool {
    let version = version.to_ascii_uppercase();
    version.contains("UDAL") || version.contains("DBPROXY")
}

fn mysql_error_number(error: &sqlx::Error) -> Option<u16> {
    let sqlx::Error::Database(database_error) = error else {
        return None;
    };
    database_error
        .try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
        .map(|mysql_error| mysql_error.number())
}

fn columns_from_row(row: &MySqlRow) -> Vec<ColumnInfo> {
    row.columns().iter().map(column_info).collect()
}

fn column_info(column: &MySqlColumn) -> ColumnInfo {
    ColumnInfo {
        name: column.name().to_string(),
        data_type: column.type_info().to_string(),
        nullable: true,
        primary_key: false,
        // Result-set metadata carries no catalog knowledge; an editable query grid re-attaches the
        // table's flags (`run_query` / the reload path).
        auto_increment: false,
        generated: false,
        comment: String::new(),
    }
}

async fn describe_columns(connection: &mut MySqlConnection, sql: &str) -> Result<Vec<ColumnInfo>> {
    let statement = connection
        .prepare(AssertSqlSafe(sql.to_string()).into_sql_str())
        .await
        .map_err(map_query_error)?;
    Ok(statement.columns().iter().map(column_info).collect())
}

/// Leading SQL keyword after skipping whitespace and comments.
fn leading_keyword(sql: &str) -> String {
    let mut rest = sql;
    loop {
        rest = rest.trim_start();
        if let Some(stripped) = rest.strip_prefix("--") {
            rest = stripped
                .split_once('\n')
                .map(|(_, after)| after)
                .unwrap_or("");
        } else if let Some(stripped) = rest.strip_prefix('#') {
            rest = stripped
                .split_once('\n')
                .map(|(_, after)| after)
                .unwrap_or("");
        } else if let Some(stripped) = rest.strip_prefix("/*") {
            rest = stripped
                .split_once("*/")
                .map(|(_, after)| after)
                .unwrap_or("");
        } else {
            break;
        }
    }

    rest.chars()
        .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
        .collect()
}

/// MyCat's `mycat_config ...` statements: depending on the sub-command they return a result set
/// (`list/show/dump/...`) or an OK packet (`create/drop/...`), so they must be decoded with the
/// multi-result path rather than guessed from the keyword.
fn is_mycat_config_statement(sql: &str) -> bool {
    leading_keyword(sql).eq_ignore_ascii_case("mycat_config")
}

/// Whether a statement is expected to produce a result set. MySQL has no way to know this
/// up front on the text protocol, so the leading keyword decides which execution path is used.
fn returns_result_set(sql: &str) -> bool {
    let keyword = leading_keyword(sql);

    matches!(
        keyword.to_ascii_uppercase().as_str(),
        "SELECT"
            | "SHOW"
            | "DESCRIBE"
            | "DESC"
            | "EXPLAIN"
            | "WITH"
            | "VALUES"
            | "TABLE"
            | "CALL"
            | "EXECUTE"
            | "ANALYZE"
            | "CHECK"
            | "CHECKSUM"
            | "OPTIMIZE"
            | "REPAIR"
            | "HELP"
    )
}

/// The charset and collation named by a `SHOW CREATE DATABASE` DDL.
fn database_options_from_ddl(ddl: &str) -> DatabaseOptions {
    let mut options = DatabaseOptions::default();
    let upper = ddl.to_ascii_uppercase();
    if let Some(index) = upper.find("CHARACTER SET") {
        options.charset = ddl_option_value(&ddl[index + "CHARACTER SET".len()..]);
    }
    if let Some(index) = upper.find("COLLATE") {
        options.collation = ddl_option_value(&ddl[index + "COLLATE".len()..]);
    }
    options
}

fn ddl_option_value(rest: &str) -> String {
    rest.trim_start_matches(|character: char| character.is_whitespace() || character == '=')
        .chars()
        .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
        .collect()
}

/// Run `sql` (one statement or a script) and decode every result set it returns, pairing each with
/// its statement when the counts line up.
async fn fetch_results(connection: &mut MySqlConnection, sql: &str) -> Result<Vec<QueryResult>> {
    // MySQL's protocol reports `SERVER_MORE_RESULTS_EXISTS` after each statement, which sqlx
    // surfaces through `fetch_many` as an `Either::Left` boundary between result sets. That is
    // what lets one script return several result sets without us having to split it (the server
    // still parses compound statements like `CREATE PROCEDURE ... BEGIN ...; ... END` itself).
    let mut stream =
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).fetch_many(&mut *connection);
    let mut results: Vec<QueryResult> = Vec::new();
    let mut columns: Vec<ColumnInfo> = Vec::new();
    let mut kinds: Vec<CellKind> = Vec::new();
    let mut rows: Vec<Vec<CellValue>> = Vec::new();
    while let Some(item) = stream.try_next().await.map_err(map_query_error)? {
        match item {
            Either::Left(done) => {
                let has_result_set = !columns.is_empty() || !rows.is_empty();
                results.push(QueryResult {
                    statement: String::new(),
                    columns: std::mem::take(&mut columns),
                    rows: std::mem::take(&mut rows),
                    rows_affected: done.rows_affected(),
                    has_result_set,
                    last_insert_id: Some(done.last_insert_id()).filter(|id| *id != 0),
                });
                kinds.clear();
            }
            Either::Right(row) => {
                if columns.is_empty() && rows.is_empty() {
                    columns = columns_from_row(&row);
                    kinds = cell_kinds(&row);
                }
                let mut values = Vec::with_capacity(columns.len());
                for index in 0..columns.len() {
                    values.push(decode_cell_typed(
                        &row,
                        index,
                        kinds.get(index).copied().unwrap_or(CellKind::Raw),
                    ));
                }
                rows.push(values);
            }
        }
    }
    drop(stream);

    // Pair each result set with its originating statement when the counts line up, so a grid
    // can reload just its own statement. A zero-row `SELECT` yields no rows for sqlx to expose
    // its columns, so describe it (the `returns_result_set` keyword decides which sets need it).
    let statements = split_statements(sql);
    if results.len() == statements.len() {
        for (result, statement) in results.iter_mut().zip(statements.iter()) {
            result.statement = statement.clone();
            if !result.has_result_set
                && returns_result_set(statement)
                && let Ok(described) = describe_columns(connection, statement).await
            {
                result.columns = described;
                result.has_result_set = true;
            }
        }
    } else {
        // A `CALL` (one statement, several result sets) cannot be split per set; keep the whole
        // script as the source so a refresh re-runs the procedure.
        for result in results.iter_mut() {
            result.statement = sql.to_string();
        }
    }

    Ok(results)
}

/// Run one statement (the caller has already selected the database) and decode its single result.
async fn execute_one(connection: &mut MySqlConnection, sql: &str) -> Result<QueryResult> {
    if is_mycat_config_statement(sql) {
        let mut results = fetch_results(connection, sql).await?;
        if let Some(result) = results.drain(..).next() {
            return Ok(result);
        }
    }
    if returns_result_set(sql) {
        let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
            .fetch_all(&mut *connection)
            .await
            .map_err(map_query_error)?;

        let columns = match rows.first() {
            Some(first) => columns_from_row(first),
            None => describe_columns(connection, sql).await.unwrap_or_default(),
        };

        let kinds = rows.first().map(cell_kinds).unwrap_or_default();
        let mut decoded = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut values = Vec::with_capacity(columns.len());
            for index in 0..columns.len() {
                values.push(decode_cell_typed(
                    row,
                    index,
                    kinds.get(index).copied().unwrap_or(CellKind::Raw),
                ));
            }
            decoded.push(values);
        }

        Ok(QueryResult {
            statement: sql.to_string(),
            columns,
            rows: decoded,
            rows_affected: 0,
            has_result_set: true,
            last_insert_id: None,
        })
    } else {
        let result = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&mut *connection)
            .await
            .map_err(map_query_error)?;
        Ok(QueryResult {
            statement: sql.to_string(),
            columns: Vec::new(),
            rows: Vec::new(),
            rows_affected: result.rows_affected(),
            has_result_set: false,
            last_insert_id: Some(result.last_insert_id()).filter(|id| *id != 0),
        })
    }
}

/// Split a SQL script into individual statements on top-level semicolons, respecting string
/// literals, quoted identifiers and comments. Fragments that carry no executable SQL (empty or
/// comment-only) are dropped, so the count matches the number of statements MySQL executes.
///
/// This is only used to pair result sets with their statement text; execution still hands the whole
/// script to the server.
fn split_statements(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            quote @ (b'\'' | b'"' | b'`') => {
                i += 1;
                while i < bytes.len() {
                    let byte = bytes[i];
                    if byte == b'\\' && quote != b'`' {
                        i += 2;
                        continue;
                    }
                    if byte == quote {
                        // A doubled quote is an escaped quote, not the end of the literal.
                        if i + 1 < bytes.len() && bytes[i + 1] == quote {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b';' => {
                let fragment = sql[start..i].trim();
                if has_sql_content(fragment) {
                    statements.push(fragment.to_string());
                }
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    let fragment = sql[start..].trim();
    if has_sql_content(fragment) {
        statements.push(fragment.to_string());
    }
    statements
}

/// Whether a SQL fragment contains anything besides whitespace and comments.
fn has_sql_content(fragment: &str) -> bool {
    let bytes = fragment.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            byte if byte.is_ascii_whitespace() => i += 1,
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                // `/*! ... */` is a MySQL conditional comment: the server executes what it
                // wraps (a mysqldump's session settings, `ALTER TABLE … DISABLE KEYS`, …), so
                // the fragment is a statement, not a comment.
                if bytes.get(i + 2) == Some(&b'!') {
                    return true;
                }
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            _ => return true,
        }
    }
    false
}

/// The decode path a result column needs, chosen once per result set instead of trying every
/// `CellValue` variant on every cell. A failed `try_get` builds an error (and its boxed source), so
/// the old every-type probe cost several allocations per text cell — seconds on a million-row
/// query, where Navicat (a C client that decodes per column type) stays around two.
#[derive(Clone, Copy)]
enum CellKind {
    Int,
    Uint,
    /// A MySQL `BIT(M)` column: both protocols send the raw big-endian bit bytes, so it is read
    /// as the unsigned integer those bits form (displayed and edited as a number).
    Bit,
    Float,
    DateTime,
    Date,
    Time,
    Text,
    /// A spatial column (`GEOMETRY`/`POINT`/`POLYGON`/...): MySQL sends a 4-byte SRID followed by
    /// WKB. Decoded to WKT so the grid shows readable geometry data.
    Geometry,
    /// DECIMAL, JSON, YEAR, SET, BLOB and the other binary/encoded types: read the raw value
    /// and keep it as UTF-8 text when it is valid, exactly like the old fallback did.
    Raw,
}

impl CellKind {
    fn from_type_name(name: &str) -> Self {
        let is = |candidates: &[&str]| {
            candidates
                .iter()
                .any(|candidate| name.eq_ignore_ascii_case(candidate))
        };
        if is(&[
            "TINYINT UNSIGNED",
            "SMALLINT UNSIGNED",
            "MEDIUMINT UNSIGNED",
            "INT UNSIGNED",
            "BIGINT UNSIGNED",
        ]) {
            Self::Uint
        } else if is(&[
            "BOOLEAN",
            "TINYINT",
            "SMALLINT",
            "MEDIUMINT",
            "INT",
            "BIGINT",
        ]) {
            Self::Int
        } else if is(&["BIT"]) {
            Self::Bit
        } else if is(&["FLOAT", "DOUBLE"]) {
            Self::Float
        } else if is(&["DATETIME", "TIMESTAMP"]) {
            Self::DateTime
        } else if is(&["DATE"]) {
            Self::Date
        } else if is(&["TIME"]) {
            Self::Time
        } else if is(&[
            "CHAR",
            "VARCHAR",
            "TINYTEXT",
            "TEXT",
            "MEDIUMTEXT",
            "LONGTEXT",
            "ENUM",
        ]) {
            Self::Text
        } else if is(&["GEOMETRY"]) {
            Self::Geometry
        } else {
            Self::Raw
        }
    }
}

/// The decoder each column of `row` needs, in column order.
fn cell_kinds(row: &MySqlRow) -> Vec<CellKind> {
    row.columns()
        .iter()
        .map(|column| CellKind::from_type_name(column.type_info().name()))
        .collect()
}

fn decode_cell(row: &MySqlRow, index: usize) -> CellValue {
    let kind = row
        .columns()
        .get(index)
        .map(|column| CellKind::from_type_name(column.type_info().name()))
        .unwrap_or(CellKind::Raw);
    decode_cell_typed(row, index, kind)
}

/// Decode one cell through its column's own path. A value the chosen decoder rejects falls back to
/// the full probe, so an unusual server/type combination keeps the old result.
fn decode_cell_typed(row: &MySqlRow, index: usize, kind: CellKind) -> CellValue {
    match kind {
        CellKind::Int => match row.try_get::<Option<i64>, _>(index) {
            Ok(Some(value)) => return CellValue::Int(value),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Uint => match row.try_get::<Option<u64>, _>(index) {
            Ok(Some(value)) => return CellValue::Uint(value),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Bit => match row.try_get_unchecked::<Option<u64>, _>(index) {
            Ok(Some(value)) => return CellValue::Uint(value),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Float => match row.try_get::<Option<f64>, _>(index) {
            Ok(Some(value)) => return CellValue::Float(value),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::DateTime => match row.try_get::<Option<DateTime<Utc>>, _>(index) {
            Ok(Some(value)) => return CellValue::Text(value.naive_utc().to_string()),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Date => match row.try_get::<Option<NaiveDate>, _>(index) {
            Ok(Some(value)) => return CellValue::Text(value.to_string()),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Time => match row.try_get::<Option<NaiveTime>, _>(index) {
            Ok(Some(value)) => return CellValue::Text(value.to_string()),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Text => match row.try_get::<Option<String>, _>(index) {
            Ok(Some(value)) => return CellValue::Text(value),
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Geometry => match row.try_get_unchecked::<Option<Vec<u8>>, _>(index) {
            Ok(Some(bytes)) => {
                return match rustgrid_core::spatial::decode_mysql_geometry(&bytes) {
                    Some(geometry) => CellValue::geometry(geometry.to_wkt(), geometry.srid),
                    None => CellValue::Bytes(bytes),
                };
            }
            Ok(None) => return CellValue::Null,
            Err(_) => {}
        },
        CellKind::Raw => {
            return match row.try_get_unchecked::<Option<&str>, _>(index) {
                Ok(Some(value)) => CellValue::Text(value.to_string()),
                Ok(None) => CellValue::Null,
                Err(_) => match row.try_get_unchecked::<Option<Vec<u8>>, _>(index) {
                    Ok(Some(bytes)) => match String::from_utf8(bytes) {
                        Ok(text) => CellValue::Text(text),
                        Err(error) => CellValue::Bytes(error.into_bytes()),
                    },
                    Ok(None) => CellValue::Null,
                    Err(_) => CellValue::Null,
                },
            };
        }
    }
    decode_cell_fallback(row, index)
}

fn decode_cell_fallback(row: &MySqlRow, index: usize) -> CellValue {
    let is_null = row
        .try_get_raw(index)
        .map(|raw| raw.is_null())
        .unwrap_or(true);

    if is_null {
        return CellValue::Null;
    }

    if let Ok(value) = row.try_get::<i64, _>(index) {
        return CellValue::Int(value);
    }

    if let Ok(value) = row.try_get::<u64, _>(index) {
        return CellValue::Uint(value);
    }

    if let Ok(value) = row.try_get::<f64, _>(index) {
        return CellValue::Float(value);
    }

    // `DateTime<Utc>` accepts both `DATETIME` and `TIMESTAMP`, while sqlx only considers
    // `NaiveDateTime` compatible with `DATETIME`. Without this, a `TIMESTAMP` read over the binary
    // protocol (the table grid's `fetch_page`) falls through to the raw bytes and shows as hex; the
    // query editor's text protocol hides that by returning an ASCII date. `naive_utc()` is the
    // wall-clock value the session returned, which is what the grid must show.
    if let Ok(value) = row.try_get::<DateTime<Utc>, _>(index) {
        return CellValue::Text(value.naive_utc().to_string());
    }

    if let Ok(value) = row.try_get::<NaiveDate, _>(index) {
        return CellValue::Text(value.to_string());
    }

    if let Ok(value) = row.try_get::<NaiveTime, _>(index) {
        return CellValue::Text(value.to_string());
    }

    if let Ok(value) = row.try_get::<String, _>(index) {
        return CellValue::Text(value);
    }

    match row.try_get_unchecked::<Vec<u8>, _>(index) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => CellValue::Text(text),
            Err(error) => CellValue::Bytes(error.into_bytes()),
        },
        Err(_) => CellValue::Null,
    }
}

#[cfg(test)]
mod foreign_key_rule_tests {
    use super::foreign_key_rules;

    const DDL: &str = "CREATE TABLE `orders` (\n  `id` int(11) NOT NULL,\n  `customer` int(11) DEFAULT NULL,\n  `on delete cascade` int(11) DEFAULT NULL,\n  PRIMARY KEY (`id`),\n  CONSTRAINT `fk_customer` FOREIGN KEY (`customer`) REFERENCES `customers` (`id`) ON DELETE SET NULL ON UPDATE CASCADE,\n  CONSTRAINT `fk_odd` FOREIGN KEY (`on delete cascade`) REFERENCES `x` (`on update cascade`),\n  CONSTRAINT `fk_del` FOREIGN KEY (`customer`) REFERENCES `customers` (`id`) ON DELETE RESTRICT\n) ENGINE=InnoDB";

    #[test]
    fn reads_both_rules() {
        assert_eq!(
            foreign_key_rules(DDL, "fk_customer"),
            ("SET NULL".to_string(), "CASCADE".to_string())
        );
    }

    #[test]
    fn a_left_out_rule_is_empty() {
        assert_eq!(
            foreign_key_rules(DDL, "fk_del"),
            ("RESTRICT".to_string(), String::new())
        );
    }

    #[test]
    fn rule_words_inside_identifiers_are_ignored() {
        assert_eq!(
            foreign_key_rules(DDL, "fk_odd"),
            (String::new(), String::new())
        );
    }

    #[test]
    fn an_unknown_key_has_no_rules() {
        assert_eq!(
            foreign_key_rules(DDL, "missing"),
            (String::new(), String::new())
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BoundValue, CellKind, EditBind, Engine, FilterBind, column_sql, default_order_clause,
        edit_bind, edit_value_sql, filter_clause, filter_clause_with, format_default, index_sql,
        is_bit_column_type, is_fractional_type, is_information_schema_text_error,
        is_mycat_config_statement, order_clause, parse_bit_value, parse_show_column_type,
        render_literal, returns_result_set, schema_sql, split_statements, table_options_sql,
        text_statement, trigger_sql,
    };
    use rustgrid_core::{
        CellValue, CheckDef, ColumnDef, ColumnInfo, Error, FilterCondition, FilterConjunction,
        FilterGroup, FilterNode, FilterOperator, IndexColumnDef, IndexDef, PageRequest, SortColumn,
        TableOptions, TableSchema, TriggerDef,
    };

    #[test]
    fn recognises_a_catalog_the_account_cannot_read() {
        for message in [
            "1049 - Unknown database 'information_schema'",
            "1044 - Access denied for user 'limited'@'%' to database 'information_schema'",
            "1109 - Unknown table 'ROUTINES' in information_schema",
        ] {
            assert!(
                is_information_schema_text_error(&Error::Query(message.to_string())),
                "{message}"
            );
        }
        // A denied user database is not a hidden catalog: it must keep its own error.
        assert!(!is_information_schema_text_error(&Error::Query(
            "1044 - Access denied for user 'limited'@'%' to database 'shop'".to_string()
        )));
        assert!(!is_information_schema_text_error(&Error::Query(
            "1049 - Unknown database 'shop'".to_string()
        )));
    }

    #[test]
    fn chooses_one_decoder_from_each_column_type() {
        // The million-row query must not probe every `CellValue` variant per cell: the column's
        // reported type picks its own decoder once per result set.
        assert!(matches!(CellKind::from_type_name("BOOLEAN"), CellKind::Int));
        assert!(matches!(
            CellKind::from_type_name("BIGINT UNSIGNED"),
            CellKind::Uint
        ));
        assert!(matches!(
            CellKind::from_type_name("DOUBLE"),
            CellKind::Float
        ));
        assert!(matches!(
            CellKind::from_type_name("DATETIME"),
            CellKind::DateTime
        ));
        assert!(matches!(
            CellKind::from_type_name("TIMESTAMP"),
            CellKind::DateTime
        ));
        assert!(matches!(CellKind::from_type_name("DATE"), CellKind::Date));
        assert!(matches!(CellKind::from_type_name("TIME"), CellKind::Time));
        assert!(matches!(CellKind::from_type_name("BIT"), CellKind::Bit));
        assert!(matches!(
            CellKind::from_type_name("VARCHAR"),
            CellKind::Text
        ));
        assert!(matches!(CellKind::from_type_name("TEXT"), CellKind::Text));
        // Decimal/JSON/blob values keep the raw path (exact text when it is UTF-8).
        assert!(matches!(CellKind::from_type_name("DECIMAL"), CellKind::Raw));
        assert!(matches!(CellKind::from_type_name("JSON"), CellKind::Raw));
        assert!(matches!(CellKind::from_type_name("BLOB"), CellKind::Raw));
        assert!(matches!(CellKind::from_type_name("YEAR"), CellKind::Raw));
    }

    #[test]
    fn bit_columns_decode_and_edit_as_numbers() {
        assert!(is_bit_column_type("bit"));
        assert!(is_bit_column_type("bit(1)"));
        assert!(is_bit_column_type("BIT(64)"));
        assert!(!is_bit_column_type("bigint"));
        assert!(!is_bit_column_type("binary(4)"));

        // Backup/SQL literals keep every bit of a decoded BIT value.
        assert_eq!(render_literal(&CellValue::Uint(5), "bit(3)"), "b'101'");
        assert_eq!(render_literal(&CellValue::Null, "bit(1)"), "NULL");

        // The grid's decimal value, MySQL bit literals and binary/hex forms all mean the bits.
        assert_eq!(parse_bit_value("0"), Some(0));
        assert_eq!(parse_bit_value("1"), Some(1));
        assert_eq!(parse_bit_value("255"), Some(255));
        assert_eq!(parse_bit_value(" b'101' "), Some(5));
        assert_eq!(parse_bit_value("B'0001'"), Some(1));
        assert_eq!(parse_bit_value("0b101"), Some(5));
        assert_eq!(parse_bit_value("0xFF"), Some(255));
        assert_eq!(parse_bit_value("b'102'"), None);
        assert_eq!(parse_bit_value(""), None);
        assert_eq!(parse_bit_value("-1"), None);

        // Text-protocol edits write a bare number for BIT columns (a quoted string fails 1406)
        // and keep ordinary columns as quoted strings.
        let bit_literal = Some("b'101'".to_string());
        assert_eq!(edit_value_sql(&bit_literal, true), "5");
        assert_eq!(edit_value_sql(&bit_literal, false), "'b\\'101\\''");
        assert_eq!(edit_value_sql(&None, true), "NULL");
        assert_eq!(edit_bind(&Some("0".to_string()), true), EditBind::Bit(0));
        assert_eq!(
            edit_bind(&Some("0".to_string()), false),
            EditBind::Text("0".to_string())
        );
    }

    #[test]
    fn bit_filters_compare_numerically() {
        let columns = [ColumnInfo {
            name: "deleted".to_string(),
            data_type: "bit(1)".to_string(),
            nullable: false,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }];
        let filter = vec![node("deleted", FilterOperator::Equal, "b'1'")];
        let (clause, binds) = filter_clause_with(&filter, &columns);
        assert_eq!(clause, " WHERE `deleted` = ?");
        assert_eq!(
            binds,
            vec![FilterBind {
                value: "1".to_string(),
                numeric: true,
                bit: Some(1),
            }]
        );
        let values: Vec<BoundValue> = binds.iter().map(FilterBind::bound).collect();
        assert_eq!(
            text_statement("SELECT * FROM `t` WHERE `deleted` = ?", &values),
            "SELECT * FROM `t` WHERE `deleted` = 1"
        );
    }

    #[test]
    fn renders_index_columns_with_their_own_options() {
        let index = IndexDef {
            name: "idx_code".to_string(),
            columns: vec![
                IndexColumnDef {
                    name: "code".to_string(),
                    descending: true,
                    prefix_length: "10".to_string(),
                },
                IndexColumnDef::new("id"),
            ],
            unique: true,
            primary: false,
            index_type: "BTREE".to_string(),
            comment: String::new(),
        };
        assert_eq!(
            index_sql(&index),
            "UNIQUE INDEX `idx_code` (`code`(10) DESC, `id`)"
        );
    }

    #[test]
    fn renders_column_definitions() {
        let column = ColumnDef {
            name: "name".to_string(),
            data_type: "varchar".to_string(),
            length: "50".to_string(),
            nullable: false,
            default: "x".to_string(),
            comment: "the name".to_string(),
            ..Default::default()
        };
        assert_eq!(
            column_sql(&column),
            "`name` varchar(50) NOT NULL DEFAULT 'x' COMMENT 'the name'"
        );

        let unsigned = ColumnDef {
            name: "qty".to_string(),
            data_type: "int".to_string(),
            length: "11".to_string(),
            nullable: true,
            unsigned: true,
            auto_increment: true,
            ..Default::default()
        };
        assert_eq!(
            column_sql(&unsigned),
            "`qty` int(11) unsigned NULL AUTO_INCREMENT"
        );

        // The designer's 根据当前时间戳更新 check box writes the engine's own clause, which the
        // server reports back in `extra` — this is Navicat's `update_time` definition.
        let on_update = ColumnDef {
            name: "update_time".to_string(),
            data_type: "timestamp".to_string(),
            nullable: false,
            default: "CURRENT_TIMESTAMP".to_string(),
            extra: "on update CURRENT_TIMESTAMP".to_string(),
            comment: "更新时间".to_string(),
            ..Default::default()
        };
        assert_eq!(
            column_sql(&on_update),
            "`update_time` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP \
             on update CURRENT_TIMESTAMP COMMENT '更新时间'"
        );
    }

    #[test]
    fn a_lengthless_string_column_takes_the_default_length() {
        let column = |data_type: &str, length: &str| ColumnDef {
            name: "name".to_string(),
            data_type: data_type.to_string(),
            length: length.to_string(),
            ..Default::default()
        };
        // Navicat writes 255 for an empty (or `0`) 长度 cell; a bare `varchar` is a syntax error.
        assert_eq!(
            column_sql(&column("varchar", "")),
            "`name` varchar(255) NOT NULL"
        );
        assert_eq!(
            column_sql(&column("varchar", "0")),
            "`name` varchar(255) NOT NULL"
        );
        assert_eq!(column_sql(&column("char", "")), "`name` char(255) NOT NULL");
        assert_eq!(
            column_sql(&column("varbinary", "")),
            "`name` varbinary(255) NOT NULL"
        );
        // A length the user gave stays, and types that take none are untouched.
        assert_eq!(
            column_sql(&column("varchar", "50")),
            "`name` varchar(50) NOT NULL"
        );
        assert_eq!(column_sql(&column("int", "0")), "`name` int NOT NULL");
        assert_eq!(column_sql(&column("text", "")), "`name` text NOT NULL");
    }

    #[test]
    fn formats_default_values() {
        let column = |data_type: &str| ColumnDef {
            name: "c".to_string(),
            data_type: data_type.to_string(),
            ..Default::default()
        };
        let varchar = column("varchar");
        let int = column("int");
        let timestamp = column("timestamp");

        assert_eq!(format_default(&varchar, ""), None);
        assert_eq!(
            format_default(&varchar, "NULL").as_deref(),
            Some("DEFAULT NULL")
        );
        assert_eq!(
            format_default(&timestamp, "CURRENT_TIMESTAMP").as_deref(),
            Some("DEFAULT CURRENT_TIMESTAMP")
        );
        assert_eq!(format_default(&int, "5").as_deref(), Some("DEFAULT 5"));
        assert_eq!(
            format_default(&varchar, "abc").as_deref(),
            Some("DEFAULT 'abc'")
        );
        // A numeric-looking string default stays a string: MySQL stores `DEFAULT 00` as `'0'`,
        // which left a synced varchar column different from its source forever.
        assert_eq!(
            format_default(&varchar, "00").as_deref(),
            Some("DEFAULT '00'")
        );
        assert_eq!(
            format_default(&varchar, "0").as_deref(),
            Some("DEFAULT '0'")
        );
        // A default that is only whitespace is a value, not "no default".
        assert_eq!(
            format_default(&varchar, " ").as_deref(),
            Some("DEFAULT ' '")
        );
    }

    #[test]
    fn keeps_comment_spaces_in_the_definition() {
        let column = ColumnDef {
            name: "flow".to_string(),
            data_type: "bigint".to_string(),
            comment: "monthly b ".to_string(),
            ..Default::default()
        };
        assert_eq!(
            column_sql(&column),
            "`flow` bigint NOT NULL COMMENT 'monthly b '"
        );

        let options = TableOptions {
            comment: " table note ".to_string(),
            ..Default::default()
        };
        assert_eq!(table_options_sql(&options), "COMMENT=' table note '");
    }

    #[test]
    fn alters_string_defaults_and_comments_so_they_converge() {
        // The pair a structure sync could never converge on: a `varchar` default of `00` (written
        // back as the number 0) and a comment whose trailing space was trimmed away.
        let original = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "user_type".to_string(),
                    data_type: "varchar".to_string(),
                    length: "2".to_string(),
                    nullable: true,
                    default: "0".to_string(),
                    comment: "用户类型".to_string(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "free_flow".to_string(),
                    data_type: "bigint".to_string(),
                    nullable: true,
                    comment: "月度流量 单位 b".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.columns[0].default = "00".to_string();
        modified.columns[1].comment = "月度流量 单位 b ".to_string();

        let sql = schema_sql(Engine::MySql, "db", "t", Some(&original), &modified);
        assert!(
            sql.contains(
                "MODIFY COLUMN `user_type` varchar(2) NULL DEFAULT '00' COMMENT '用户类型'"
            ),
            "{sql}"
        );
        assert!(sql.contains("COMMENT '月度流量 单位 b '"), "{sql}");
    }

    #[test]
    fn builds_create_table_from_schema() {
        let schema = TableSchema {
            columns: vec![ColumnDef {
                name: "id".to_string(),
                data_type: "int".to_string(),
                nullable: false,
                primary_key: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let sql = schema_sql(Engine::MySql, "db", "t", None, &schema);
        assert!(sql.starts_with("CREATE TABLE `db`.`t`"));
        assert!(sql.contains("`id` int NOT NULL"));
        assert!(sql.contains("PRIMARY KEY (`id`)"));
    }

    #[test]
    fn distinguishes_an_empty_string_default_from_no_default() {
        let column = ColumnDef {
            name: "name".to_string(),
            data_type: "varchar".to_string(),
            length: "64".to_string(),
            default: "''".to_string(),
            ..Default::default()
        };
        assert_eq!(
            format_default(&column, &column.default),
            Some("DEFAULT ''".to_string())
        );
        assert_eq!(format_default(&column, ""), None);
    }

    #[test]
    fn creates_a_table_mapped_from_postgres() {
        use rustgrid_core::{DriverDialect, map_schema};

        let source = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "id".to_string(),
                    data_type: "bigint".to_string(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    ..Default::default()
                },
                ColumnDef {
                    name: "name".to_string(),
                    data_type: "varchar".to_string(),
                    length: "255".to_string(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "payload".to_string(),
                    data_type: "bytea".to_string(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "created".to_string(),
                    data_type: "timestamptz".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mapped = map_schema(&source, DriverDialect::Postgres, DriverDialect::Mysql);
        let sql = schema_sql(Engine::MySql, "db", "users", None, &mapped);
        assert!(sql.contains("`id` bigint NOT NULL AUTO_INCREMENT"), "{sql}");
        assert!(sql.contains("`name` varchar(255)"), "{sql}");
        assert!(sql.contains("`payload` longblob"), "{sql}");
        assert!(sql.contains("`created` timestamp"), "{sql}");
    }

    #[test]
    fn renders_no_length_for_text_and_blob_types() {
        let column = |data_type: &str, length: &str| ColumnDef {
            name: "c".to_string(),
            data_type: data_type.to_string(),
            length: length.to_string(),
            nullable: true,
            ..Default::default()
        };
        // `text(65535)` makes MySQL choose the smallest type that fits 65535 characters, which is
        // `mediumtext` under utf8mb4 — the sync could never converge on it.
        assert_eq!(column_sql(&column("text", "65535")), "`c` text NULL");
        assert_eq!(
            column_sql(&column("mediumtext", "16777215")),
            "`c` mediumtext NULL"
        );
        assert_eq!(column_sql(&column("blob", "65535")), "`c` blob NULL");
        assert_eq!(
            column_sql(&column("varchar", "255")),
            "`c` varchar(255) NULL"
        );
    }

    #[test]
    fn a_temporal_column_keeps_its_fractional_seconds_precision() {
        // `information_schema` reports the precision in `datetime_precision`, not in a length, so
        // the designer reads it from `column_type` instead. Without it, saving a `datetime(6)`
        // column drops the precision and its `ON UPDATE` clause would no longer match the type.
        assert!(is_fractional_type("DATETIME"));
        assert!(is_fractional_type("timestamp"));
        assert!(is_fractional_type("time"));
        assert!(!is_fractional_type("date"));
        assert_eq!(parse_show_column_type("datetime(6)").1, "6");
        assert_eq!(parse_show_column_type("timestamp").1, "");

        let column = ColumnDef {
            name: "updated_at".to_string(),
            data_type: "datetime".to_string(),
            length: "6".to_string(),
            extra: "on update CURRENT_TIMESTAMP(6)".to_string(),
            ..Default::default()
        };
        assert_eq!(
            column_sql(&column),
            "`updated_at` datetime(6) NOT NULL on update CURRENT_TIMESTAMP(6)"
        );
    }

    #[test]
    fn builds_alter_for_schema_changes() {
        let original = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "id".to_string(),
                    data_type: "int".to_string(),
                    nullable: false,
                    primary_key: true,
                    ..Default::default()
                },
                ColumnDef {
                    name: "name".to_string(),
                    data_type: "varchar".to_string(),
                    length: "50".to_string(),
                    nullable: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.columns[1].length = "100".to_string();
        modified.columns.push(ColumnDef {
            name: "age".to_string(),
            data_type: "int".to_string(),
            nullable: true,
            ..Default::default()
        });

        let sql = schema_sql(Engine::MySql, "db", "t", Some(&original), &modified);
        assert!(sql.starts_with("ALTER TABLE `db`.`t`"));
        assert!(sql.contains("MODIFY COLUMN `name` varchar(100) NULL AFTER `id`"));
        assert!(sql.contains("ADD COLUMN `age` int NULL AFTER `name`"));
    }

    #[test]
    fn builds_alter_for_a_pure_column_reorder() {
        let original = TableSchema {
            columns: ["id", "password", "uid", "sex", "avatar"]
                .into_iter()
                .map(|name| ColumnDef {
                    name: name.to_string(),
                    data_type: "varchar".to_string(),
                    length: "10".to_string(),
                    nullable: true,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.columns = vec![
            original.columns[0].clone(),
            original.columns[2].clone(),
            original.columns[3].clone(),
            original.columns[4].clone(),
            original.columns[1].clone(),
        ];

        // The definitions are identical, so only the position change can make the SQL non-empty.
        let sql = schema_sql(Engine::MySql, "db", "t", Some(&original), &modified);
        assert!(!sql.trim().is_empty());
        assert!(sql.contains("MODIFY COLUMN `uid` varchar(10) NULL AFTER `id`"));
        assert!(sql.contains("MODIFY COLUMN `password` varchar(10) NULL AFTER `avatar`"));

        // Adding a column in front moves no existing one, so it must not emit MODIFY clauses.
        let mut added = original.clone();
        added.columns.insert(
            0,
            ColumnDef {
                name: "age".to_string(),
                data_type: "int".to_string(),
                nullable: true,
                ..Default::default()
            },
        );
        let sql = schema_sql(Engine::MySql, "db", "t", Some(&original), &added);
        assert!(sql.contains("ADD COLUMN"));
        assert!(!sql.contains("MODIFY COLUMN"), "{sql}");
    }

    #[test]
    fn builds_trigger_diff() {
        let original = TableSchema {
            triggers: vec![TriggerDef {
                name: "trg".to_string(),
                timing: "BEFORE".to_string(),
                event: "INSERT".to_string(),
                statement: "SET @x = 1".to_string(),
            }],
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.triggers[0].statement = "SET @x = 2".to_string();

        let sql = trigger_sql("db", "t", Some(&original), &modified);
        assert_eq!(sql[0], "DROP TRIGGER IF EXISTS `db`.`trg`");
        assert!(
            sql[1].starts_with(
                "CREATE TRIGGER `db`.`trg` BEFORE INSERT ON `db`.`t` FOR EACH ROW SET @x = 2"
            ),
            "{sql:?}"
        );

        // A new trigger is created without a preceding drop.
        let added = trigger_sql("db", "t", None, &modified);
        assert_eq!(added.len(), 1);
        assert!(added[0].starts_with("CREATE TRIGGER"));
    }

    #[test]
    fn creates_and_alters_check_constraints() {
        let mut schema = TableSchema {
            columns: vec![ColumnDef {
                name: "age".to_string(),
                data_type: "int".to_string(),
                nullable: false,
                ..Default::default()
            }],
            checks: vec![CheckDef {
                name: "ck_age".to_string(),
                expression: "`age` >= 0".to_string(),
            }],
            ..Default::default()
        };
        let sql = schema_sql(Engine::MySql, "db", "t", None, &schema);
        assert!(
            sql.contains("CONSTRAINT `ck_age` CHECK (`age` >= 0)"),
            "{sql}"
        );

        let original = schema.clone();
        schema.checks[0].expression = "`age` > 0".to_string();
        let sql = schema_sql(Engine::MySql, "db", "t", Some(&original), &schema);
        assert!(sql.contains("DROP CHECK `ck_age`"), "{sql}");
        assert!(
            sql.contains("ADD CONSTRAINT `ck_age` CHECK (`age` > 0)"),
            "{sql}"
        );

        // MariaDB uses `DROP CONSTRAINT` for the same operation.
        let sql = schema_sql(Engine::MariaDb, "db", "t", Some(&original), &schema);
        assert!(sql.contains("DROP CONSTRAINT `ck_age`"), "{sql}");
    }

    #[test]
    fn emits_nothing_when_schema_unchanged() {
        let schema = TableSchema {
            columns: vec![ColumnDef {
                name: "id".to_string(),
                data_type: "int".to_string(),
                nullable: false,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(schema_sql(Engine::MySql, "db", "t", Some(&schema), &schema).is_empty());
    }

    fn condition(column: &str, operator: FilterOperator, value: &str) -> FilterCondition {
        FilterCondition {
            column: column.to_string(),
            operator,
            value: value.to_string(),
            value2: String::new(),
            conjunction: FilterConjunction::And,
            enabled: true,
        }
    }

    fn node(column: &str, operator: FilterOperator, value: &str) -> FilterNode {
        FilterNode::Condition(condition(column, operator, value))
    }

    #[test]
    fn builds_order_by_from_sort_columns() {
        let sorted = PageRequest::new(0, 10).with_order_by(vec![
            SortColumn {
                column: "id".to_string(),
                descending: false,
            },
            SortColumn {
                column: "select".to_string(),
                descending: true,
            },
        ]);
        assert_eq!(order_clause(&sorted), " ORDER BY `id` ASC, `select` DESC");
    }

    #[test]
    fn order_by_is_empty_when_unsorted() {
        assert_eq!(order_clause(&PageRequest::new(0, 10)), "");
    }

    #[test]
    fn an_unsorted_page_orders_by_its_primary_key() {
        let column = |name: &str, primary_key: bool| ColumnInfo {
            name: name.to_string(),
            data_type: "int".to_string(),
            nullable: false,
            primary_key,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        };
        assert_eq!(
            default_order_clause(&[column("id", true), column("name", false)]),
            " ORDER BY `id`"
        );
        // A composite key keeps every part, in column order.
        assert_eq!(
            default_order_clause(&[column("tenant", true), column("id", true)]),
            " ORDER BY `tenant`, `id`"
        );
        // Without a primary key the engine's natural order is left alone.
        assert_eq!(default_order_clause(&[column("name", false)]), "");
    }

    #[test]
    fn text_literals_are_standard_sql_strings_and_numbers() {
        let sql = text_statement(
            "SELECT * FROM `mca`.`media_material_tsa` WHERE `advertiser_id` = ? AND `name` = ?",
            &[BoundValue::Numeric("34160273"), BoundValue::Text("o'ne\\x")],
        );
        assert_eq!(
            sql,
            "SELECT * FROM `mca`.`media_material_tsa` WHERE `advertiser_id` = 34160273 \
             AND `name` = 'o''ne\\\\x'"
        );
        assert!(!sql.contains("_utf8mb4"));
        assert!(!sql.contains("0x"));
        // A non-numeric value in a numeric column stays quoted instead of becoming SQL syntax.
        let fallback = text_statement(
            "SELECT * FROM `t` WHERE `id` = ?",
            &[BoundValue::Numeric("1 OR 1=1")],
        );
        assert_eq!(fallback, "SELECT * FROM `t` WHERE `id` = '1 OR 1=1'");
        assert_eq!(
            text_statement("SELECT ?", &[BoundValue::Text("")]),
            "SELECT ''"
        );
    }

    #[test]
    fn filter_clause_marks_numeric_columns() {
        let columns = [
            ColumnInfo {
                name: "advertiser_id".to_string(),
                data_type: "LARGEINT(40)".to_string(),
                nullable: false,
                primary_key: false,
                auto_increment: false,
                generated: false,
                comment: String::new(),
            },
            ColumnInfo {
                name: "name".to_string(),
                data_type: "varchar(64)".to_string(),
                nullable: true,
                primary_key: false,
                auto_increment: false,
                generated: false,
                comment: String::new(),
            },
        ];
        let filter = vec![
            node("advertiser_id", FilterOperator::Equal, "34160273"),
            node("name", FilterOperator::Equal, "o'ne"),
        ];
        let (clause, binds) = filter_clause_with(&filter, &columns);
        assert_eq!(clause, " WHERE `advertiser_id` = ? AND `name` = ?");
        assert_eq!(
            binds,
            vec![
                FilterBind {
                    value: "34160273".to_string(),
                    numeric: true,
                    bit: None,
                },
                FilterBind {
                    value: "o'ne".to_string(),
                    numeric: false,
                    bit: None,
                },
            ]
        );
        // LIKE patterns stay quoted strings even on a numeric column.
        let like = vec![node("advertiser_id", FilterOperator::Contains, "34")];
        let (_, binds) = filter_clause_with(&like, &columns);
        assert!(!binds[0].numeric);
        assert_eq!(binds[0].value, "%34%");
    }

    #[test]
    fn builds_where_with_bound_values() {
        let mut filter = vec![
            node("name", FilterOperator::Contains, "ali"),
            node("age", FilterOperator::GreaterOrEqual, "18"),
        ];
        filter[1].set_conjunction(FilterConjunction::Or);
        let (clause, binds) = filter_clause(&filter);
        assert_eq!(clause, " WHERE `name` LIKE ? OR `age` >= ?".to_string());
        assert_eq!(binds, vec!["%ali%".to_string(), "18".to_string()]);
    }

    #[test]
    fn builds_where_with_nested_groups() {
        let mut first = FilterGroup::new(FilterConjunction::And);
        first.children = vec![
            node("groupName", FilterOperator::Equal, "A"),
            node("type", FilterOperator::Equal, "字符"),
        ];
        let mut second = FilterGroup::new(FilterConjunction::Or);
        second.children = vec![
            node("groupName", FilterOperator::Equal, "B"),
            node("type", FilterOperator::Equal, "整数"),
        ];
        let filter = vec![FilterNode::Group(first), FilterNode::Group(second)];
        let (clause, binds) = filter_clause(&filter);
        assert_eq!(
            clause,
            " WHERE (`groupName` = ? AND `type` = ?) OR (`groupName` = ? AND `type` = ?)"
        );
        assert_eq!(binds, vec!["A", "字符", "B", "整数"]);
    }

    #[test]
    fn nested_group_children_keep_binds_in_order() {
        let mut group = FilterGroup::new(FilterConjunction::And);
        group.children = vec![
            node("a", FilterOperator::Equal, "1"),
            node("b", FilterOperator::IsNull, ""),
            node("c", FilterOperator::Between, "2"),
        ];
        if let FilterNode::Condition(condition) = &mut group.children[2] {
            condition.value2 = "3".to_string();
        }
        let (clause, binds) = filter_clause(&[FilterNode::Group(group)]);
        assert_eq!(
            clause,
            " WHERE (`a` = ? AND `b` IS NULL AND `c` BETWEEN ? AND ?)"
        );
        assert_eq!(binds, vec!["1", "2", "3"]);
    }

    #[test]
    fn filter_skips_disabled_and_valueless_conditions() {
        let mut filter = vec![
            node("a", FilterOperator::IsNull, ""),
            node("b", FilterOperator::Equal, ""),
        ];
        filter[0].set_enabled(false);
        assert_eq!(filter_clause(&filter), (String::new(), Vec::new()));

        let between = FilterCondition {
            column: "c".to_string(),
            operator: FilterOperator::Between,
            value: "1".to_string(),
            value2: "2".to_string(),
            conjunction: FilterConjunction::And,
            enabled: true,
        };
        let (clause, binds) = filter_clause(&[FilterNode::Condition(between)]);
        assert_eq!(clause, " WHERE `c` BETWEEN ? AND ?".to_string());
        assert_eq!(binds, vec!["1".to_string(), "2".to_string()]);
    }

    #[test]
    fn empty_group_is_dropped() {
        let group = FilterGroup::new(FilterConjunction::And);
        let filter = vec![
            node("a", FilterOperator::Equal, "1"),
            FilterNode::Group(group),
        ];
        let (clause, binds) = filter_clause(&filter);
        assert_eq!(clause, " WHERE `a` = ?".to_string());
        assert_eq!(binds, vec!["1"]);
    }

    #[test]
    fn filter_in_list_splits_values() {
        let condition = node("id", FilterOperator::InList, "1, 2 ,3");
        let (clause, binds) = filter_clause(&[condition]);
        assert_eq!(clause, " WHERE `id` IN (?, ?, ?)".to_string());
        assert_eq!(binds, vec!["1", "2", "3"]);
    }

    #[test]
    fn detects_result_set_statements() {
        assert!(returns_result_set("SELECT 1"));
        assert!(returns_result_set("  select * from t"));
        assert!(returns_result_set("-- comment\nSELECT 1"));
        assert!(returns_result_set("/* block */ SHOW TABLES"));
        assert!(returns_result_set("# comment\nEXPLAIN SELECT 1"));
        assert!(returns_result_set(
            "WITH cte AS (SELECT 1) SELECT * FROM cte"
        ));
        // Table maintenance and prepared statements also answer with a result set.
        assert!(returns_result_set("OPTIMIZE TABLE t"));
        assert!(returns_result_set("REPAIR TABLE t"));
        assert!(returns_result_set("CHECKSUM TABLE t"));
        assert!(returns_result_set("EXECUTE stmt"));
        assert!(is_mycat_config_statement("mycat_config list tables"));
        assert!(is_mycat_config_statement(
            "/* hint */\nMYCAT_CONFIG dump all"
        ));
        assert!(!is_mycat_config_statement("SELECT * FROM mycat_config"));

        assert!(!returns_result_set("UPDATE t SET a = 1"));
        assert!(!returns_result_set("INSERT INTO t VALUES (1)"));
        assert!(!returns_result_set("DELETE FROM t"));
        assert!(!returns_result_set("CREATE TABLE t (a INT)"));
        assert!(!returns_result_set("USE db"));
    }

    #[test]
    fn splits_statements_on_top_level_semicolons() {
        assert_eq!(
            split_statements("SELECT 1; SELECT 2"),
            vec!["SELECT 1", "SELECT 2"]
        );
        // A trailing semicolon and surrounding whitespace do not add an empty statement.
        assert_eq!(split_statements("  SELECT 1 ; \n"), vec!["SELECT 1"]);
        // Semicolons inside string literals, quoted identifiers and comments are not boundaries.
        assert_eq!(
            split_statements("SELECT ';'; SELECT `a;b`"),
            vec!["SELECT ';'", "SELECT `a;b`"]
        );
        assert_eq!(
            split_statements("SELECT 1 -- a; b\n; SELECT 2"),
            vec!["SELECT 1 -- a; b", "SELECT 2"]
        );
        assert_eq!(
            split_statements("SELECT 'it''s'; SELECT \"x;y\""),
            vec!["SELECT 'it''s'", "SELECT \"x;y\""]
        );
        // Comment-only fragments are dropped.
        assert_eq!(
            split_statements("-- just a comment\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            split_statements("SELECT 1; -- trailing\n"),
            vec!["SELECT 1"]
        );
        // MySQL's conditional comments are executed by the server, so they are statements.
        assert_eq!(
            split_statements(
                "/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */;\n\
                 /*!40000 ALTER TABLE `t` DISABLE KEYS */;"
            ),
            vec![
                "/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */",
                "/*!40000 ALTER TABLE `t` DISABLE KEYS */",
            ]
        );
    }

    #[test]
    fn recognises_a_prepare_sticky_proxy_by_its_version() {
        assert!(super::is_prepare_sticky_proxy(
            "5.7.21-UDAL-DBPROXY-2.7.5-2026-11-12T09:31:37Z"
        ));
        assert!(super::is_prepare_sticky_proxy("5.7.21-dbproxy"));
        assert!(!super::is_prepare_sticky_proxy("8.0.36"));
        assert!(!super::is_prepare_sticky_proxy("10.11.6-MariaDB"));
        assert!(!super::is_prepare_sticky_proxy("5.7.44-log"));
    }

    #[test]
    fn recognises_servers_without_server_side_prepares() {
        #[derive(Debug)]
        struct FakeDatabaseError(&'static str);

        impl std::fmt::Display for FakeDatabaseError {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(self.0)
            }
        }

        impl std::error::Error for FakeDatabaseError {}

        impl sqlx::error::DatabaseError for FakeDatabaseError {
            fn message(&self) -> &str {
                self.0
            }

            fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
                self
            }

            fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
                self
            }

            fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
                self
            }

            fn kind(&self) -> sqlx::error::ErrorKind {
                sqlx::error::ErrorKind::Other
            }
        }

        let oceanbase = sqlx::Error::Database(Box::new(FakeDatabaseError(
            "1235 - while parameter _ob_enable_prepared_statement is disabled, \
             prepared statement not supported",
        )));
        assert!(super::is_prepare_unsupported_error(&oceanbase));
        assert!(super::is_prepare_fallback_error(&oceanbase));

        // MyCat 1.5.x/1.6.x answers COM_STMT_PREPARE with `1047 - Prepare unsupported!`
        // (issue #160).
        let mycat = sqlx::Error::Database(Box::new(FakeDatabaseError("Prepare unsupported!")));
        assert!(super::is_prepare_unsupported_error(&mycat));
        assert!(super::is_prepare_fallback_error(&mycat));
        assert!(super::is_mycat_prepare_unsupported(&mycat));
        assert!(!super::is_mycat_prepare_unsupported(&oceanbase));

        let mycat_no_database =
            sqlx::Error::Database(Box::new(FakeDatabaseError("No MyCAT Database selected")));
        assert!(super::is_no_database_error(&mycat_no_database));

        let syntax = sqlx::Error::Database(Box::new(FakeDatabaseError("1064 - syntax error")));
        assert!(!super::is_prepare_unsupported_error(&syntax));

        let prepare_failed =
            sqlx::Error::Database(Box::new(FakeDatabaseError("1047 - Prepare failed")));
        assert!(!super::is_prepare_unsupported_error(&prepare_failed));
    }

    #[test]
    fn rewrites_sql_for_mycat() {
        // A newline directly after the table name becomes a space so MyCat's DDL router reads
        // the table name correctly.
        assert_eq!(
            super::mycat_sql("ALTER TABLE `t`\n  MODIFY COLUMN `a` int;", Some("appdb")),
            "ALTER TABLE `t` MODIFY COLUMN `a` int;"
        );
        // The selected logical schema qualifier is dropped, while string literals and comments
        // are left intact.
        assert_eq!(
            super::mycat_sql(
                "ALTER TABLE `appdb`.`t`\n  ADD COLUMN `c` int; -- appdb.t\nSELECT * FROM appdb.t WHERE x = 'appdb.t'",
                Some("appdb")
            ),
            "ALTER TABLE `t` ADD COLUMN `c` int; -- appdb.t\nSELECT * FROM t WHERE x = 'appdb.t'"
        );
        // A wildcard grant target is not a table reference.
        assert_eq!(
            super::mycat_sql("GRANT SELECT ON appdb.* TO 'u'@'%'", Some("appdb")),
            "GRANT SELECT ON appdb.* TO 'u'@'%'"
        );
        // Other schema names stay untouched.
        assert_eq!(
            super::mycat_sql("SELECT * FROM other_db.t", Some("appdb")),
            "SELECT * FROM other_db.t"
        );
    }
}

#[cfg(test)]
mod member_list_tests {
    use super::{column_sql, parse_show_column_type};
    use rustgrid_core::{ColumnDef, is_member_list_type};

    #[test]
    fn enum_and_set_keep_their_member_list_as_the_length() {
        assert!(is_member_list_type("ENUM"));
        assert!(is_member_list_type("set"));
        assert!(!is_member_list_type("varchar"));
        assert_eq!(
            parse_show_column_type("enum('active','it''s')").1,
            "'active','it''s'"
        );
        assert_eq!(
            parse_show_column_type("set('read','write','exec')").1,
            "'read','write','exec'"
        );
    }

    #[test]
    fn enum_column_ddl_generation_regression_issue_67() {
        // Standard enum definition with quoted list
        let col = ColumnDef {
            name: "rate".to_string(),
            data_type: "enum".to_string(),
            length: "'high','slow'".to_string(),
            nullable: true,
            // Even if flags are accidentally set, enum must not emit unsigned/zerofill/decimals
            unsigned: true,
            zerofill: true,
            decimals: "0".to_string(),
            ..ColumnDef::default()
        };
        let sql = column_sql(&col);
        assert_eq!(sql, "`rate` enum('high','slow') NULL");
        assert!(!sql.contains("unsigned"));
        assert!(!sql.contains("zerofill"));
        assert!(!sql.contains(",0"));

        // User typed values without quotes (e.g. "high, slow") -> auto-formatted
        let col_unquoted = ColumnDef {
            name: "rate".to_string(),
            data_type: "enum".to_string(),
            length: "high, slow".to_string(),
            nullable: false,
            ..ColumnDef::default()
        };
        let sql_unquoted = column_sql(&col_unquoted);
        assert_eq!(sql_unquoted, "`rate` enum('high','slow') NOT NULL");

        // Mixed quoting is normalised too, and a backslash in a value is escaped.
        let col_mixed = ColumnDef {
            name: "rate".to_string(),
            data_type: "enum".to_string(),
            length: r#"'high', slow"#.to_string(),
            ..ColumnDef::default()
        };
        assert_eq!(
            column_sql(&col_mixed),
            "`rate` enum('high','slow') NOT NULL"
        );
        let col_backslash = ColumnDef {
            name: "path".to_string(),
            data_type: "enum".to_string(),
            length: r#"'C:\\tmp'"#.to_string(),
            ..ColumnDef::default()
        };
        assert_eq!(
            column_sql(&col_backslash),
            r"`path` enum('C:\\tmp') NOT NULL"
        );

        // SET type
        let col_set = ColumnDef {
            name: "perms".to_string(),
            data_type: "set".to_string(),
            length: "'read','write'".to_string(),
            nullable: true,
            ..ColumnDef::default()
        };
        assert_eq!(column_sql(&col_set), "`perms` set('read','write') NULL");
    }
}
