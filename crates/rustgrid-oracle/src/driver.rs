use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use oracledb::PoolConfig;
use rustgrid_core::{
    AccountKind, AdvancedFields, AutoIncrementRule, ColumnLengthDefault, Connection,
    ConnectionConfig, ConnectionFieldChoice, ConnectionFieldKind, ConnectionFieldLabel,
    ConnectionFieldPlacement, ConnectionFieldSpec, ConnectionFormSpec, ConnectionHomePage,
    ConnectionPage, ConnectionStandardField, DatabaseEditorSpec, DefaultSuggestion,
    DesignerColumnOption, DesignerFieldColumn, DesignerIndexColumn, DesignerIndexKind, DesignerTab,
    Driver, DriverCapabilities, DriverCapability, DriverDescriptor, DriverDialect, DriverIconStyle,
    DriverId, Error, Result, TableDesignerSpec, TlsMode, TriggerDefinition, UserEditorSpec,
};

use crate::connection::OracleConnection;
use crate::schema::{ORACLE_DEFAULT_STRING_LENGTH, ORACLE_LENGTH_TYPES};
use crate::tns;

/// The Oracle driver, built on Oracle's official pure-Rust thin driver (`oracledb`).
#[derive(Debug, Default)]
pub struct OracleDriver;

impl OracleDriver {
    pub fn new() -> Self {
        Self
    }
}

/// The default service/PDB used when the profile names neither a database nor a service.
const DEFAULT_SERVICE: &str = "FREEPDB1";

#[async_trait]
impl Driver for OracleDriver {
    fn id(&self) -> DriverId {
        DriverId::new("oracle")
    }

    fn display_name(&self) -> String {
        "Oracle".to_string()
    }

    fn default_port(&self) -> u16 {
        1521
    }

    fn is_file_based(&self) -> bool {
        false
    }

    // Oracle databases are created by DBAs outside a session (init.ora, datafiles, tablespaces), so
    // the app hides the database-management actions (same trade-off as the ODBC driver).
    fn supports_database_management(&self) -> bool {
        false
    }

    fn supports_users(&self) -> bool {
        true
    }

    fn supports_routines(&self) -> bool {
        true
    }

    fn supports_schemas(&self) -> bool {
        true
    }

    fn database_editor(&self) -> DatabaseEditorSpec {
        DatabaseEditorSpec::default()
    }

    fn user_editor(&self) -> UserEditorSpec {
        UserEditorSpec {
            // Oracle keeps users and roles in separate dictionaries, so both are offered.
            kinds: vec![AccountKind::User, AccountKind::Role],
            // Oracle users have no host, plugin, password expiry or resource limits. The account
            // list has no super-user concept (`is_super_user` is always false).
            host: false,
            authentication_plugin: false,
            password_expiry: false,
            password_valid_until: false,
            account_lock: true,
            account_enabled: false,
            ssl: false,
            max_questions: false,
            max_updates: false,
            max_connections: false,
            max_user_connections: false,
            profile: true,
            default_tablespace: true,
            tablespace_quota: true,
            list_super_user: false,
            server_privileges: true,
            object_privileges: true,
            default_privileges: false,
            object_privilege_manager: true,
            flush_privileges: false,
            roles: true,
            user_mapping: false,
            verification_type: false,
            endpoint_permissions: false,
            login_permissions: false,
        }
    }

    fn descriptor(&self) -> DriverDescriptor {
        DriverDescriptor {
            // Oracle's designer writes columns (identity included), indexes, foreign keys and
            // comments; it has no table options or column collation, so 选项 is left off.
            table_designer: TableDesignerSpec {
                tabs: vec![
                    DesignerTab::Fields,
                    DesignerTab::Indexes,
                    DesignerTab::ForeignKeys,
                    DesignerTab::UniqueKeys,
                    DesignerTab::Checks,
                    DesignerTab::Triggers,
                    DesignerTab::Comment,
                    DesignerTab::Ddl,
                    DesignerTab::Sql,
                ],
                column_options: vec![
                    DesignerColumnOption::Default,
                    DesignerColumnOption::AutoIncrement,
                ],
                field_columns: vec![
                    DesignerFieldColumn::Length,
                    DesignerFieldColumn::Decimals,
                    DesignerFieldColumn::NotNull,
                    DesignerFieldColumn::Default,
                    DesignerFieldColumn::Key,
                    DesignerFieldColumn::Comment,
                ],
                option_fields: Vec::new(),
                default_suggestions: vec![
                    DefaultSuggestion::for_types("SYSDATE", &["date"]),
                    DefaultSuggestion::for_types(
                        "SYSTIMESTAMP",
                        &[
                            "timestamp",
                            "timestamp with time zone",
                            "timestamp with local time zone",
                        ],
                    ),
                    DefaultSuggestion::for_types("CURRENT_DATE", &["date"]),
                    DefaultSuggestion::for_types(
                        "CURRENT_TIMESTAMP",
                        &[
                            "timestamp",
                            "timestamp with time zone",
                            "timestamp with local time zone",
                        ],
                    ),
                    DefaultSuggestion::for_types(
                        "0",
                        &[
                            "number",
                            "numeric",
                            "decimal",
                            "integer",
                            "int",
                            "float",
                            "binary_float",
                            "binary_double",
                        ],
                    ),
                    DefaultSuggestion::for_types("SYS_GUID()", &["raw"]),
                    DefaultSuggestion::every("NULL"),
                ],
                // Oracle has no server-maintained `ON UPDATE` clause.
                on_update: None,
                // `VARCHAR2`/`NVARCHAR2`/`RAW` need a size: picking one with an empty (or `0`)
                // 长度 cell shows the 255 the driver writes instead of failing with ORA-00906.
                length_default: Some(ColumnLengthDefault {
                    types: &ORACLE_LENGTH_TYPES,
                    length: ORACLE_DEFAULT_STRING_LENGTH,
                }),
                // Oracle allows one `GENERATED … AS IDENTITY` column per table, on a numeric type.
                auto_increment: AutoIncrementRule {
                    types: vec!["number", "numeric", "decimal", "integer", "int"],
                    ..AutoIncrementRule::default()
                },
                // Oracle indexes sort per column; 子部分 is MySQL's.
                index_columns: vec![DesignerIndexColumn::Sort],
                // Oracle's own kinds: `CREATE [UNIQUE|BITMAP] INDEX` — the two are exclusive — and
                // an index carries no comment.
                index_kinds: vec![
                    DesignerIndexKind {
                        label: "NORMAL",
                        unique: false,
                        types: Some(&["NORMAL"]),
                    },
                    DesignerIndexKind {
                        label: "UNIQUE",
                        unique: true,
                        types: Some(&["NORMAL"]),
                    },
                    DesignerIndexKind {
                        label: "BITMAP",
                        unique: false,
                        types: Some(&["BITMAP"]),
                    },
                ],
                index_comment: false,
                // `DBMS_METADATA.GET_DDL` is the complete `CREATE OR REPLACE TRIGGER` statement.
                trigger_definition: TriggerDefinition::Full,
            },
            id: DriverId::new("oracle"),
            display_name: "Oracle".to_string(),
            default_port: 1521,
            is_file_based: false,
            icon: "icons/oracle.svg",
            icon_style: DriverIconStyle::Brand(0xC74634),
            capabilities: DriverCapabilities::none()
                .with(DriverCapability::Users)
                .with(DriverCapability::Routines)
                .with(DriverCapability::Schemas)
                .with(DriverCapability::Sequences)
                .with(DriverCapability::EntityRelationships),
            database_editor: self.database_editor(),
            connection_form: ConnectionFormSpec {
                home: ConnectionHomePage::Network,
                // Oracle's TLS is TCPS plus an optional wallet, both carried by the connect
                // descriptor (TNS alias / connect string) or turned on by the wallet's presence —
                // like OCI/Navicat, Oracle has no separate SSL tab. So the wallet lives on 高级
                // next to the tnsnames.ora directory.
                tabs: vec![
                    ConnectionPage::Databases,
                    ConnectionPage::Tunnel,
                    ConnectionPage::Advanced,
                ],
                optional_fields: Vec::new(),
                // The universal "default database" field is Oracle's service/SID target, decided
                // by 连接类型. It is meaningless (and ignored by `connect_string`) for the TNS
                // alias / connect string types, so it hides for them.
                labels: vec![ConnectionFieldLabel {
                    field: ConnectionStandardField::Database,
                    label_key: "form.oracle.database",
                    hint_key: Some("form.oracle.database_hint"),
                    visible_when: Some(("oracle.connect_type", &["service", "sid"])),
                    required: false,
                }],
                options: vec![
                    ConnectionFieldSpec {
                        key: "oracle.connect_type",
                        label_key: "form.oracle.connect_type",
                        hint_key: None,
                        kind: ConnectionFieldKind::Select(vec![
                            ConnectionFieldChoice {
                                value: "service",
                                label_key: "form.oracle.type.service",
                            },
                            ConnectionFieldChoice {
                                value: "sid",
                                label_key: "form.oracle.type.sid",
                            },
                            ConnectionFieldChoice {
                                value: "tns",
                                label_key: "form.oracle.type.tns",
                            },
                            ConnectionFieldChoice {
                                value: "connect_string",
                                label_key: "form.oracle.type.connect_string",
                            },
                        ]),
                        page: ConnectionPage::General,
                        visible_when: None,
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                    ConnectionFieldSpec {
                        key: "oracle.tns_alias",
                        label_key: "form.oracle.tns_alias",
                        hint_key: Some("form.oracle.tns_alias_hint"),
                        kind: ConnectionFieldKind::Text,
                        page: ConnectionPage::General,
                        visible_when: Some(("oracle.connect_type", "tns")),
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                    ConnectionFieldSpec {
                        key: "oracle.connect_string",
                        label_key: "form.oracle.connect_string",
                        hint_key: Some("form.oracle.connect_string_hint"),
                        kind: ConnectionFieldKind::Text,
                        page: ConnectionPage::General,
                        visible_when: Some(("oracle.connect_type", "connect_string")),
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                    ConnectionFieldSpec {
                        key: "oracle.wallet_location",
                        label_key: "form.oracle.wallet_location",
                        hint_key: Some("form.oracle.wallet_location_hint"),
                        kind: ConnectionFieldKind::Folder,
                        page: ConnectionPage::Advanced,
                        visible_when: None,
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                    ConnectionFieldSpec {
                        key: "oracle.wallet_password",
                        label_key: "form.oracle.wallet_password",
                        hint_key: None,
                        kind: ConnectionFieldKind::Secret,
                        page: ConnectionPage::Advanced,
                        visible_when: None,
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                    ConnectionFieldSpec {
                        key: "oracle.config_dir",
                        label_key: "form.oracle.config_dir",
                        hint_key: Some("form.oracle.config_dir_hint"),
                        kind: ConnectionFieldKind::Folder,
                        page: ConnectionPage::Advanced,
                        visible_when: None,
                        placement: ConnectionFieldPlacement::Trailing,
                        required: false,
                    },
                ],
                // Oracle honors the query timeout, the session init SQL and 只读安全模式 (enforced
                // in this driver because Oracle has no session-level read-only switch); it has no
                // connect timeout or keep-alive.
                advanced: AdvancedFields {
                    query_timeout: true,
                    read_only: true,
                    init_sql: true,
                    ..AdvancedFields::NONE
                },
            },
            order: 30,
        }
    }

    fn dialect(&self) -> DriverDialect {
        DriverDialect::Oracle
    }

    async fn connect(&self, config: &ConnectionConfig) -> Result<Box<dyn Connection>> {
        let settings = &config.settings;

        // Route through the tunnel (if any): the pool then points at the local forwarder, which is
        // kept alive alongside the pool.
        let (host, port, tunnel) = if settings.tunnel.is_empty() {
            (config.host.clone(), config.port, None)
        } else {
            let tunnel = rustgrid_tunnel::Tunnel::start(
                settings.tunnel.clone(),
                config.host.clone(),
                config.port,
            )
            .await
            .map_err(Error::Connection)?;
            ("127.0.0.1".to_string(), tunnel.local_port(), Some(tunnel))
        };

        let connect_string = connect_string(config, &host, port);
        let user = config.username.clone();
        let password = config.password.clone().unwrap_or_default();
        let wallet_location = option(config, "oracle.wallet_location");
        let wallet_password = option(config, "oracle.wallet_password");
        let config_dir = option(config, "oracle.config_dir");

        // `set_config_dir` must precede `set_connect_string`, which resolves a TNS alias using the
        // configured directory.
        let mut builder = PoolConfig::default().set_credentials(&user, &password);
        if let Some(dir) = &config_dir {
            builder = builder.set_config_dir(dir);
        }
        let mut pool_config =
            connect_pool_config(&builder, &connect_string, config, config_dir.as_deref())?
                .set_min_connections(1)
                .set_max_connections(5);
        if let Some(wallet) = &wallet_location {
            pool_config = pool_config.set_wallet_location(wallet.clone());
        }
        if let Some(password) = &wallet_password {
            pool_config = pool_config.set_wallet_password(password);
        }

        // `create_pool` blocks (it spins up a background thread and opens the minimum connections),
        // so keep it off the async worker. The probe resolves the current schema and lets a bad
        // password surface at connect time rather than on the first query.
        let (pool, default_schema) = tokio::task::spawn_blocking(move || {
            let pool = oracledb::create_pool(pool_config).map_err(map_connect_error)?;
            let schema = {
                let connection = pool.acquire().map_err(map_connect_error)?;
                let row = connection
                    .query_row(
                        "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM dual",
                        &[],
                    )
                    .map_err(map_connect_error)?;
                row.get::<Option<String>>(0).ok().flatten()
            };
            Ok::<_, Error>((pool, schema))
        })
        .await
        .map_err(|error| Error::Connection(format!("oracle worker panicked: {error}")))??;

        let default_schema = default_schema
            .filter(|schema| !schema.is_empty())
            .unwrap_or_else(|| user.to_ascii_uppercase());

        Ok(Box::new(OracleConnection::new(
            Arc::new(pool),
            default_schema,
            settings.init_sql.trim().to_string(),
            settings
                .query_timeout
                .filter(|seconds| *seconds > 0)
                .map(Duration::from_secs),
            settings.read_only,
            tunnel,
        )))
    }
}

/// Applies the connect string to the pool, falling back to the driver's own TNS alias resolution
/// when `oracledb` rejects a valid `tnsnames.ora`.
///
/// `oracledb` 26.0.0-beta.4 drops the first character of an alias that immediately follows a
/// comment line and the last line of an entry that is not followed by a trailing newline (issue
/// #65). When its reader fails, resolve the alias from the same file ourselves and hand the
/// descriptor to it. A connection string or alias that its reader accepts stays on the original
/// path.
fn connect_pool_config(
    builder: &PoolConfig,
    connect_string: &str,
    config: &ConnectionConfig,
    config_dir: Option<&str>,
) -> Result<PoolConfig> {
    match builder.clone().set_connect_string(connect_string) {
        Ok(pool_config) => Ok(pool_config),
        Err(original) => {
            // Only the TNS mode (and a legacy profile with no 连接类型) may fall back to the
            // alias; an explicit descriptor in another mode must never be bypassed.
            let connect_type = option(config, "oracle.connect_type");
            let alias = option(config, "oracle.tns_alias");
            let resolved = match connect_type.as_deref() {
                None | Some("tns") => alias
                    .as_deref()
                    .and_then(|alias| tns::resolve(alias, config_dir)),
                _ => None,
            };
            match resolved {
                Some(entry) => builder
                    .clone()
                    .set_connect_string(&entry.descriptor)
                    .map_err(|error| {
                        Error::Connection(format!(
                            "TNS alias {} ({}): {error}",
                            alias.as_deref().unwrap_or_default(),
                            entry.file.display()
                        ))
                    }),
                None => Err(Error::Connection(original.to_string())),
            }
        }
    }
}

/// The Easy Connect string (or TNS alias / full descriptor) for a profile. A profile supplies the
/// service through `oracle.service_name` or the database field; TCPS is used whenever TLS is on.
fn connect_string(config: &ConnectionConfig, host: &str, port: u16) -> String {
    // The selected 连接类型 owns the target. A value left in a field the mode hides (switching
    // from 连接串 to TNS 别名 keeps the old option in the profile) must not override it. Profiles
    // written before the setting existed keep the historical precedence: descriptor, alias,
    // service.
    let connect_type = option(config, "oracle.connect_type");
    let selected = match connect_type.as_deref() {
        Some("tns") => option(config, "oracle.tns_alias"),
        // `advanced` is the mode name used by the unreleased multi-line form; keep such a profile
        // working if one exists.
        Some("connect_string") | Some("advanced") => option(config, "oracle.connect_string"),
        Some("service") | Some("sid") | Some("basic") => None,
        _ => option(config, "oracle.connect_string").or_else(|| option(config, "oracle.tns_alias")),
    };
    if let Some(value) = selected {
        return value;
    }
    // Oracle has no SSL tab: TCPS is implied by a legacy TLS profile or by a configured wallet
    // (the wallet is only useful over TCPS), matching OCI. A TNS alias / connect string above
    // carries its own protocol.
    let tls_on = config.settings.tls.mode != TlsMode::Disabled
        || option(config, "oracle.wallet_location").is_some();
    let protocol = if tls_on { "tcps" } else { "tcp" };
    // 连接类型 = SID: Easy Connect only takes a service name, so build a connect descriptor.
    if option(config, "oracle.connect_type").as_deref() == Some("sid") {
        let sid = option(config, "oracle.sid").or_else(|| {
            config
                .database
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        });
        if let Some(sid) = sid {
            return format!(
                "(DESCRIPTION=(ADDRESS=(PROTOCOL={protocol})(HOST={})(PORT={port}))(CONNECT_DATA=(SID={sid})))",
                host.trim()
            );
        }
    }
    let service = option(config, "oracle.service_name")
        .or_else(|| config.database.clone())
        .filter(|service| !service.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_SERVICE.to_string());
    if tls_on {
        format!("tcps://{}:{}/{}", host.trim(), port, service.trim())
    } else {
        format!("{}:{}/{}", host.trim(), port, service.trim())
    }
}

/// A trimmed non-empty profile option.
fn option(config: &ConnectionConfig, key: &str) -> Option<String> {
    config
        .options
        .get(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Map a connect-time error: an invalid credential/account becomes [`Error::Authentication`] so the
/// app prompts for a password instead of showing a generic connection error.
fn map_connect_error(error: oracledb::Error) -> Error {
    if let oracledb::ErrorKind::DbError(db_error) = error.kind() {
        if matches!(db_error.code(), 1017 | 28000 | 28001 | 28002 | 28003) {
            return Error::Authentication(format!(
                "ORA-{:05} - {}",
                db_error.code(),
                db_error.message()
            ));
        }
        return Error::Connection(format!(
            "ORA-{:05} - {}",
            db_error.code(),
            db_error.message()
        ));
    }
    Error::Connection(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every declared field must map to an `oracle.*` option key the connect path reads, so a
    /// field can never be a dead knob.
    #[test]
    fn declared_connection_fields_are_honored_options() {
        let descriptor = OracleDriver::new().descriptor();
        let form = &descriptor.connection_form;
        let keys: Vec<_> = form.options.iter().map(|field| field.key).collect();
        assert_eq!(
            keys,
            vec![
                "oracle.connect_type",
                "oracle.tns_alias",
                "oracle.connect_string",
                "oracle.wallet_location",
                "oracle.wallet_password",
                "oracle.config_dir",
            ]
        );
        // 连接类型 on 常规; the TCPS wallet and the tnsnames.ora directory on 高级. Oracle has no
        // SSL tab (TCPS is carried by the connect descriptor or implied by the wallet).
        assert_eq!(form.options[0].page, ConnectionPage::General);
        assert_eq!(form.options[3].page, ConnectionPage::Advanced);
        assert_eq!(form.options[5].page, ConnectionPage::Advanced);
        assert_eq!(
            form.tabs,
            vec![
                ConnectionPage::Databases,
                ConnectionPage::Tunnel,
                ConnectionPage::Advanced
            ]
        );
        // 服务名/SID is only meaningful for the service/SID connection types; the field hides for
        // TNS alias / connect string.
        assert_eq!(
            form.labels[0].visible_when,
            Some(("oracle.connect_type", &["service", "sid"][..]))
        );
        // The TNS alias / connect string are only shown for their connection type.
        assert_eq!(
            form.options[1].visible_when,
            Some(("oracle.connect_type", "tns"))
        );
        assert_eq!(
            form.options[2].visible_when,
            Some(("oracle.connect_type", "connect_string"))
        );
        // Oracle honors the query timeout, the session init SQL and 只读安全模式.
        assert_eq!(
            form.advanced,
            AdvancedFields {
                query_timeout: true,
                read_only: true,
                init_sql: true,
                ..AdvancedFields::NONE
            }
        );
    }

    #[test]
    fn a_wallet_turns_easy_connect_into_tcps() {
        let mut config = ConnectionConfig {
            driver: DriverId::new("oracle"),
            host: "db.example.com".to_string(),
            port: 1521,
            username: "scott".to_string(),
            password: None,
            database: Some("FREEPDB1".to_string()),
            options: std::collections::BTreeMap::new(),
            settings: rustgrid_core::ConnectionOptions::default(),
        };
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "db.example.com:1521/FREEPDB1"
        );

        // A configured wallet means TCPS, without any TLS tab.
        config
            .options
            .insert("oracle.wallet_location".to_string(), "/wallet".to_string());
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "tcps://db.example.com:1521/FREEPDB1"
        );

        // A legacy profile with TLS enabled also keeps working.
        config.options.remove("oracle.wallet_location");
        config.settings.tls.mode = TlsMode::Required;
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "tcps://db.example.com:1521/FREEPDB1"
        );
    }

    /// A valid tnsnames.ora whose last entry has no trailing newline is rejected by
    /// `oracledb` 26.0.0-beta.4; the driver resolves the alias itself (issue #65).
    #[test]
    fn falls_back_to_the_drivers_own_tns_alias_resolution() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let dir = std::env::temp_dir().join(format!(
            "rustgrid-oracle-tns-driver-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("tnsnames.ora"),
            "RG_HEALTHY =\n  (DESCRIPTION =\n    (ADDRESS = (PROTOCOL = TCP)(HOST = localhost)(PORT = 1521))\n    (CONNECT_DATA =\n      (SERVICE_NAME = FREEPDB1)\n    )\n  )\n# The last entry is deliberately not followed by a newline.\nRG_LAST =\n  (DESCRIPTION =\n    (ADDRESS = (PROTOCOL = TCP)(HOST = localhost)(PORT = 1521))\n    (CONNECT_DATA =\n      (SERVICE_NAME = FREEPDB1)\n    )\n  )",
        )
        .unwrap();

        let mut config = ConnectionConfig {
            driver: DriverId::new("oracle"),
            host: "localhost".to_string(),
            port: 1521,
            username: "system".to_string(),
            password: None,
            database: Some("FREEPDB1".to_string()),
            options: std::collections::BTreeMap::new(),
            settings: rustgrid_core::ConnectionOptions::default(),
        };
        config
            .options
            .insert("oracle.connect_type".to_string(), "tns".to_string());
        config
            .options
            .insert("oracle.tns_alias".to_string(), "RG_LAST".to_string());
        // A value left from 连接串 mode must not override the selected TNS alias.
        config.options.insert(
            "oracle.connect_string".to_string(),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=stale)(PORT=1521)))".to_string(),
        );
        config.options.insert(
            "oracle.config_dir".to_string(),
            dir.to_string_lossy().into_owned(),
        );

        let connect_string = connect_string(&config, "localhost", 1521);
        assert_eq!(connect_string, "RG_LAST");
        let builder = PoolConfig::default().set_credentials("system", "secret");
        let pool = connect_pool_config(
            &builder,
            &connect_string,
            &config,
            Some(dir.to_str().unwrap()),
        )
        .expect("the last TNS alias resolves");
        let descriptor = pool.get_connect_descriptor();
        assert!(descriptor.contains("SERVICE_NAME=FREEPDB1"), "{descriptor}");

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn builds_easy_connect_and_sid_connect_strings() {
        let mut config = ConnectionConfig {
            driver: DriverId::new("oracle"),
            host: "db.example.com".to_string(),
            port: 1521,
            username: "scott".to_string(),
            password: None,
            database: Some("FREEPDB1".to_string()),
            options: std::collections::BTreeMap::new(),
            settings: rustgrid_core::ConnectionOptions::default(),
        };
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "db.example.com:1521/FREEPDB1"
        );

        config
            .options
            .insert("oracle.connect_type".to_string(), "sid".to_string());
        config.database = Some("ORCL".to_string());
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=db.example.com)(PORT=1521))(CONNECT_DATA=(SID=ORCL)))"
        );

        // The selected SID mode owns the target; an alias left from another mode is ignored.
        config
            .options
            .insert("oracle.tns_alias".to_string(), "ORCL_ALIAS".to_string());
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=db.example.com)(PORT=1521))(CONNECT_DATA=(SID=ORCL)))"
        );

        // A profile written before 连接类型 existed keeps the historical precedence: descriptor,
        // then alias, then the service name.
        config.options.remove("oracle.connect_type");
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "ORCL_ALIAS"
        );
        config.options.insert(
            "oracle.connect_string".to_string(),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=db.example.com)(PORT=1521)))".to_string(),
        );
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=db.example.com)(PORT=1521)))"
        );
    }

    /// Switching 连接类型 leaves the previous mode's value in the profile; only the selected
    /// mode's target may be used.
    #[test]
    fn the_selected_connection_type_owns_the_target() {
        let mut config = ConnectionConfig {
            driver: DriverId::new("oracle"),
            host: "db.example.com".to_string(),
            port: 1521,
            username: "scott".to_string(),
            password: None,
            database: Some("FREEPDB1".to_string()),
            options: std::collections::BTreeMap::new(),
            settings: rustgrid_core::ConnectionOptions::default(),
        };
        config
            .options
            .insert("oracle.tns_alias".to_string(), "ORCL".to_string());
        config.options.insert(
            "oracle.connect_string".to_string(),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=old)(PORT=1521)))".to_string(),
        );

        config
            .options
            .insert("oracle.connect_type".to_string(), "tns".to_string());
        assert_eq!(connect_string(&config, "db.example.com", 1521), "ORCL");

        config.options.insert(
            "oracle.connect_type".to_string(),
            "connect_string".to_string(),
        );
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "(DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=old)(PORT=1521)))"
        );

        config
            .options
            .insert("oracle.connect_type".to_string(), "service".to_string());
        assert_eq!(
            connect_string(&config, "db.example.com", 1521),
            "db.example.com:1521/FREEPDB1"
        );
    }
}
