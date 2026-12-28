//! Connection import/export.
//!
//! Three file shapes are supported, all engine-agnostic (a connection is a driver id plus plain
//! fields, exactly like [`ConnectionProfile`]):
//!
//! * **RustGrid** (`*.rgc`) — this app's own bundle: pretty-printed JSON with a `format`/`version`
//!   header. Passwords may be omitted (the export dialog's 导出密码 check box).
//! * **Navicat** (`*.ncx`) — Navicat's XML export. A connection is one `<Connection …/>` element
//!   whose attributes carry the fields; the password is hex-encoded AES-128-CBC (the
//!   `libcckeylibcckey` key / `libcciv libcciv ` IV scheme), which is what other tools such as DBX
//!   decrypt.
//! * **DBX** — DBX's plain JSON export: either a bare array of connections or an object with a
//!   `connections` array (DBX's own `format: "dbx-config"` bundle). Encrypted DBX exports are not
//!   supported and are rejected when their JSON does not carry the expected shape.
//!
//! A fourth shape is read from the OS clipboard rather than a file: **DataGrip/IntelliJ IDEA**'s
//! "Copy DataSource" payload (`#DataSourceSettings#` header lines wrapping one or more
//! `<data-source>` XML elements). [`looks_like_datagrip`] recognises it so a plain paste onto the
//! connection tree needs no format picker; [`SourceFormat::DataGrip`] parses it. DataGrip keeps
//! secrets in its own store (`<secret-storage>`), never in this payload, so the password is always
//! absent.
//!
//! A fifth shape is also clipboard-only: a single **database connection URL** — a JDBC URL
//! (`jdbc:postgresql://host/db`), an R2DBC URL (`r2dbc:postgresql://host/db`, optionally with a
//! `pool`/`failover`/`loadbalance`/`replication` modifier and a comma-separated host list), or the
//! plain `scheme://user:password@host:port/db?params` DSN shape Python/Node/Go clients read from a
//! `DATABASE_URL` environment variable (an optional `NAME=`/`export NAME=` wrapper and surrounding
//! quotes are stripped). [`looks_like_connection_url`] recognises it; [`SourceFormat::ConnectionUrl`]
//! parses it into exactly one connection, reusing the JDBC authority/query parsing built for
//! [`SourceFormat::DataGrip`]. Scoped to the engines whose JDBC/DSN shape is a plain
//! `//host:port/database?key=value` authority (PostgreSQL, MySQL, MariaDB, ClickHouse); SQL
//! Server's `;key=value;` properties and Oracle's `@host:port:sid`/TNS shapes need their own import
//! path (a DataGrip `.idea/dataSources.xml` or clipboard paste already covers both). A multi-host
//! authority keeps only its first host — RustGrid connects to one server at a time.
//!
//! `TransferConnection` is the common DTO the app turns into [`ConnectionProfile`]s; keeping the
//! parsers here means a new external format is one function, with no UI changes.

use std::collections::BTreeMap;
use std::path::Path;

use aes::Aes128;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use chacha20poly1305::aead::{Aead, Generate, KeyInit as _};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rustgrid_core::{
    ConnectionOptions, ConnectionProfile, TlsMode, TunnelAuth, TunnelKind, TunnelLayer,
};
use serde::{Deserialize, Serialize};

use crate::GroupEntry;

/// The `format` marker written into a RustGrid `.rgc` bundle.
pub const RUSTGRID_FORMAT: &str = "rustgrid-connections";
/// The RustGrid bundle schema version.
pub const RUSTGRID_VERSION: u32 = 1;
/// The default file name offered by the export dialog.
pub const RUSTGRID_FILE_NAME: &str = "rustgrid-connections.rgc";

/// Navicat 12+'s password key/IV (AES-128-CBC), the scheme DBX and other importers use.
const NAVICAT_KEY: &[u8; 16] = b"libcckeylibcckey";
const NAVICAT_IV: &[u8; 16] = b"libcciv libcciv ";
/// Navicat 11's Blowfish password key seed; its key is `SHA1` of this string.
const NAVICAT_V1_KEY_SEED: &[u8] = b"3DC5CA39";

/// One connection as read from (or written to) a transfer file. Engine-agnostic: `driver` is a
/// [`DriverId`](rustgrid_core::DriverId) string and every other field maps 1:1 onto a
/// [`ConnectionProfile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferConnection {
    /// The source profile id. Only a RustGrid `.rgc` carries it; it lets the importer rebuild the
    /// connection tree's groups and ordering. Absent for Navicat/DBX.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub driver: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(
        default,
        skip_serializing_if = "is_zero",
        deserialize_with = "port_from_any"
    )]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "ConnectionOptions::is_default")]
    pub settings: ConnectionOptions,
    /// The plaintext password, or the protected (encrypted) token as read from a file. Absent when
    /// the export left it out or the source could not be decrypted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// The optional environment colour id (`red`/`yellow`/`green`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// How a RustGrid bundle protects the passwords it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasswordProtection {
    /// Passwords are absent or already plaintext (a legacy/hand-written file).
    #[default]
    None,
    /// Passwords are XChaCha20-Poly1305-encrypted with the app's built-in key.
    Builtin,
}

/// A RustGrid `.rgc` bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionsFile {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub password_protection: PasswordProtection,
    /// The connection tree layout restricted to the exported connections (groups and their
    /// ordering). Empty for a flat bundle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupEntry>,
    #[serde(default)]
    pub connections: Vec<TransferConnection>,
}

/// The external format a file is read as, chosen from the 导入连接 submenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    RustGrid,
    Navicat,
    Dbx,
    /// DataGrip/IntelliJ IDEA's dataSources.xml or clipboard "Copy DataSource" payload.
    DataGrip,
    /// A pasted JDBC, R2DBC or plain `scheme://` database connection URL.
    ConnectionUrl,
}

/// The result of parsing a transfer file: the connections that map onto a supported engine, the
/// tree layout they came with, and how many entries were skipped (their engine is not one this app
/// implements) or had a password that could not be decrypted.
#[derive(Debug, Clone, Default)]
pub struct ParsedConnections {
    pub connections: Vec<TransferConnection>,
    pub groups: Vec<GroupEntry>,
    pub skipped: usize,
    /// Conversion diagnostics for DataGrip sources counted in `skipped`. Carries structured data
    /// (`DataGripIssue`), not an English sentence: this crate authors no user-facing text (see
    /// AGENTS.md's internationalization rule), so the app resolves each issue through `t!` and the
    /// locale files. `Display` is still provided for logs, tests and any other non-UI consumer.
    pub source_errors: Vec<DataGripSourceError>,
    pub passwords_failed: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("could not parse the connection file: {0}")]
    Parse(String),
    /// A DataGrip source could not be converted; see [`DataGripIssue`].
    #[error("{0}")]
    DataGrip(DataGripIssue),
    #[error("RustGrid cannot preserve PostgreSQL hostaddr routing when importing a URL.")]
    UnsupportedPostgresHostaddr,
}

/// One DataGrip `<data-source>` that was skipped, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataGripSourceError {
    /// The data source's own `name` attribute, when it has one.
    pub label: Option<String>,
    pub issue: DataGripIssue,
}

impl std::fmt::Display for DataGripSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.label {
            Some(label) => write!(f, "{label} — {}", self.issue),
            None => write!(f, "{}", self.issue),
        }
    }
}

/// Why a DataGrip/IntelliJ IDEA `<data-source>` (or one of its JDBC URL settings) could not be
/// converted into a RustGrid connection. This crate carries no user-facing text for these — the
/// app resolves each variant to a localized message through `t!` and the locale files; `Display`
/// exists only for logs, tests and any other non-UI consumer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataGripIssue {
    /// The XML itself could not be parsed. The underlying parser's own message stays out of the
    /// variant so the UI never surfaces English / library-locale text; use `Display` only for
    /// logs and tests.
    InvalidXml,
    /// The clipboard payload's `#DataSourceSettings#`/`#BEGIN#`/`#END#` wrapper (or a file's
    /// `<project><component>`) was not closed.
    UnclosedXmlWrapper,
    /// No `<data-source>` element was found in the document.
    NoDataSourceFound,
    /// A defensive fallback for a generic parse error that was not converted to a structured
    /// issue; should not occur in practice. Carries no free-form text so the UI can resolve it
    /// through a locale key.
    Other,
    InvalidSqlServerTcpPort,
    SqlServerNamedInstanceNeedsPort,
    /// `protocol` is `TCP` or `TCPS`.
    UnsupportedOracleUrlParameters(String),
    PostgresRequiresPemClientKey,
    NonLocalSqliteFileUriAuthority,
    UnsupportedSqliteFileUriMode,
    UnsupportedSqliteFileUriParameter,
    InvalidSqliteFilename,
    InvalidJdbcUtf8,
    InvalidSqlServerBraceQuotedProperty,
    UnsupportedPostgresSslModeAllow,
    UnknownPostgresSslMode,
    UnsupportedMariaDbSslModeAllow,
    UnknownMariaDbSslMode,
    UnsupportedMariaDbCertTrust,
    UnknownMySqlSslMode,
    /// `mode` is `request` or `authenticate`.
    UnsupportedJtdsSslMode(String),
    UnknownJtdsSslMode,
    UnsupportedSqlServerEncryptStrict,
    UnknownSqlServerEncryptValue,
    /// The macro token that could not be resolved, e.g. `$ProjectFileDir$` or `$MODULE_DIR$`.
    UnresolvedPathMacro(String),
}

impl std::fmt::Display for DataGripIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidXml => write!(f, "invalid XML"),
            Self::UnclosedXmlWrapper => write!(f, "unclosed DataGrip XML wrapper"),
            Self::NoDataSourceFound => write!(f, "no <data-source> element found"),
            Self::Other => write!(f, "could not convert this DataGrip data source"),
            Self::InvalidSqlServerTcpPort => write!(f, "Invalid SQL Server JDBC TCP port."),
            Self::SqlServerNamedInstanceNeedsPort => write!(
                f,
                "A SQL Server named instance requires an explicit TCP port in RustGrid. Add the \
                 instance's TCP port and import again."
            ),
            Self::UnsupportedOracleUrlParameters(protocol) => write!(
                f,
                "RustGrid cannot preserve Oracle JDBC {protocol} URL parameters."
            ),
            Self::PostgresRequiresPemClientKey => write!(
                f,
                "PostgreSQL requires a PEM client key. Replace the sslkey path with a PEM key \
                 and import again."
            ),
            Self::NonLocalSqliteFileUriAuthority => {
                write!(
                    f,
                    "RustGrid cannot preserve a non-local SQLite file URI authority."
                )
            }
            Self::UnsupportedSqliteFileUriMode => write!(
                f,
                "RustGrid only supports mode=ro and mode=rw in SQLite file URIs."
            ),
            Self::UnsupportedSqliteFileUriParameter => {
                write!(
                    f,
                    "RustGrid cannot preserve this SQLite file URI parameter."
                )
            }
            Self::InvalidSqliteFilename => {
                write!(f, "RustGrid requires a valid on-disk SQLite filename.")
            }
            Self::InvalidJdbcUtf8 => write!(f, "invalid UTF-8 in JDBC URL"),
            Self::InvalidSqlServerBraceQuotedProperty => {
                write!(f, "Invalid brace-quoted SQL Server JDBC property.")
            }
            Self::UnsupportedPostgresSslModeAllow => {
                write!(f, "RustGrid cannot preserve PostgreSQL JDBC sslmode=allow.")
            }
            Self::UnknownPostgresSslMode => write!(f, "unknown PostgreSQL JDBC sslmode"),
            Self::UnsupportedMariaDbSslModeAllow => {
                write!(f, "RustGrid cannot preserve MariaDB JDBC sslMode=allow.")
            }
            Self::UnknownMariaDbSslMode => write!(f, "unknown MariaDB JDBC sslMode"),
            Self::UnsupportedMariaDbCertTrust => write!(
                f,
                "RustGrid cannot preserve the custom MariaDB JDBC certificate trust settings."
            ),
            Self::UnknownMySqlSslMode => write!(f, "unknown MySQL JDBC sslMode"),
            Self::UnsupportedJtdsSslMode(mode) => {
                write!(f, "RustGrid cannot preserve jTDS ssl={mode}.")
            }
            Self::UnknownJtdsSslMode => write!(f, "Unknown jTDS ssl mode."),
            Self::UnsupportedSqlServerEncryptStrict => {
                write!(
                    f,
                    "RustGrid cannot preserve SQL Server JDBC encrypt=strict."
                )
            }
            Self::UnknownSqlServerEncryptValue => {
                write!(f, "Unknown SQL Server JDBC encrypt value.")
            }
            Self::UnresolvedPathMacro(token) => {
                write!(f, "Could not resolve the {token} path macro.")
            }
        }
    }
}

/// Parse `content` as `format`.
pub fn parse(content: &str, format: SourceFormat) -> Result<ParsedConnections, TransferError> {
    match format {
        SourceFormat::RustGrid => parse_rustgrid(content),
        SourceFormat::Navicat => parse_navicat(content),
        SourceFormat::Dbx => parse_dbx(content),
        SourceFormat::DataGrip => parse_datagrip(content, None),
        SourceFormat::ConnectionUrl => parse_connection_url(content),
    }
}

/// Parse a file's contents with the path context needed for project-relative DataGrip settings.
/// `$ProjectFileDir$` is only resolved when the file sits in a `.idea` directory (so its parent's
/// parent is the IntelliJ project root); any other location fails that macro instead of guessing.
pub fn parse_file(
    content: &str,
    format: SourceFormat,
    path: &Path,
) -> Result<ParsedConnections, TransferError> {
    if format != SourceFormat::DataGrip {
        return parse(content, format);
    }
    let absolute = std::path::absolute(path).ok();
    let project_dir = absolute.as_deref().and_then(datagrip_project_dir);
    parse_datagrip(content, project_dir)
}

/// The IntelliJ project root for a project's `.idea/dataSources.xml` (or another file directly in
/// `.idea`), or `None` when the path is elsewhere and the project root cannot be inferred.
fn datagrip_project_dir(data_sources_path: &Path) -> Option<&Path> {
    let idea_dir = data_sources_path.parent()?;
    let is_idea_dir = idea_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(".idea"));
    if !is_idea_dir {
        return None;
    }
    idea_dir.parent()
}

/// Whether `content` looks like DataGrip/IntelliJ IDEA's "Copy DataSource" clipboard payload
/// (`#DataSourceSettings#` header lines wrapping one or more `<data-source>` XML elements), so a
/// plain OS-clipboard paste onto the connection tree can be routed to [`SourceFormat::DataGrip`]
/// without the user choosing a format from a menu.
pub fn looks_like_datagrip(content: &str) -> bool {
    content.contains("#DataSourceSettings#") && content.contains("<data-source")
}

/// Whether `content` looks like a pasted database connection URL (a `jdbc:`/`r2dbc:` URL, or a
/// plain `scheme://` DSN of a supported engine), so a clipboard paste onto the connection tree can
/// be routed to [`SourceFormat::ConnectionUrl`] without a format picker, the same way
/// [`looks_like_datagrip`] recognises DataGrip's payload. Matches any `jdbc:`/`r2dbc:`-prefixed
/// text regardless of engine, so an unsupported one (SQL Server, Oracle, ...) still reports a clear
/// error from [`parse`] instead of being silently treated as an ordinary clipboard paste.
pub fn looks_like_connection_url(content: &str) -> bool {
    let lower = connection_url_body(content).to_ascii_lowercase();
    lower.starts_with("jdbc:")
        || lower.starts_with("r2dbc:")
        || lower
            .split_once("://")
            .is_some_and(|(scheme, _)| connection_url_driver(scheme).is_some())
}

/// Build a RustGrid bundle from connections already prepared for export, plus the tree layout that
/// ties them together (groups and ordering).
pub fn build_rustgrid_file(
    connections: Vec<TransferConnection>,
    groups: Vec<GroupEntry>,
) -> ConnectionsFile {
    ConnectionsFile {
        format: RUSTGRID_FORMAT.to_string(),
        version: RUSTGRID_VERSION,
        password_protection: PasswordProtection::None,
        groups,
        connections,
    }
}

/// Serialize a RustGrid bundle as pretty JSON, protecting any password it carries. The passwords
/// are encrypted (XChaCha20-Poly1305, [`PASSWORD_KEY`]) and the file is flagged so the importer
/// knows to decrypt them; a bundle with no password is written as-is.
pub fn serialize_rustgrid(file: &ConnectionsFile) -> Result<String, TransferError> {
    let mut file = file.clone();
    let mut encrypted = false;
    for connection in &mut file.connections {
        if let Some(password) = connection.password.take()
            && !password.is_empty()
        {
            connection.password = Some(encrypt_password(&password)?);
            encrypted = true;
        }
    }
    if encrypted {
        file.password_protection = PasswordProtection::Builtin;
    }
    serde_json::to_string_pretty(&file).map_err(|error| TransferError::Parse(error.to_string()))
}

/// Build a [`ConnectionProfile`] from a transfer entry, generating a fresh id. `name` is the
/// already-deduplicated name the caller chose.
pub fn to_profile(connection: &TransferConnection, id: String, name: String) -> ConnectionProfile {
    ConnectionProfile {
        id,
        name,
        driver: rustgrid_core::DriverId::new(connection.driver.clone()),
        host: connection.host.clone(),
        port: connection.port,
        username: connection.username.clone(),
        database: connection.database.clone(),
        options: connection.options.clone(),
        settings: connection.settings.clone(),
    }
}

// ---------------------------------------------------------------------------------------------
// RustGrid `.rgc`
// ---------------------------------------------------------------------------------------------

fn parse_rustgrid(content: &str) -> Result<ParsedConnections, TransferError> {
    let mut file: ConnectionsFile =
        serde_json::from_str(content).map_err(|error| TransferError::Parse(error.to_string()))?;
    if file.format != RUSTGRID_FORMAT {
        return Err(TransferError::Parse(format!(
            "unexpected format \"{}\"",
            file.format
        )));
    }
    let mut passwords_failed = 0;
    if file.password_protection == PasswordProtection::Builtin {
        for connection in &mut file.connections {
            if let Some(token) = connection.password.take() {
                match decrypt_password(&token) {
                    Some(password) => connection.password = Some(password),
                    None => passwords_failed += 1,
                }
            }
        }
    }
    Ok(ParsedConnections {
        connections: file.connections,
        groups: file.groups,
        passwords_failed,
        ..ParsedConnections::default()
    })
}

// ---------------------------------------------------------------------------------------------
// Navicat `.ncx`
// ---------------------------------------------------------------------------------------------

fn parse_navicat(content: &str) -> Result<ParsedConnections, TransferError> {
    let mut reader = quick_xml::Reader::from_str(content);
    reader.config_mut().trim_text(true);

    let mut parsed = ParsedConnections::default();
    loop {
        match reader.read_event() {
            Err(error) => return Err(TransferError::Parse(format!("invalid XML: {error}"))),
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(quick_xml::events::Event::Start(element))
            | Ok(quick_xml::events::Event::Empty(element)) => {
                if !element.name().as_ref().eq_ignore_ascii_case(b"Connection") {
                    continue;
                }
                let mut values: BTreeMap<String, String> = BTreeMap::new();
                for attribute in element.attributes().flatten() {
                    let key = normalize_key(&String::from_utf8_lossy(attribute.key.as_ref()));
                    let value = attribute
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|value| value.into_owned())
                        .unwrap_or_default();
                    values.insert(key, value);
                }
                match navicat_connection(&values) {
                    Some((connection, password_failed)) => {
                        if password_failed {
                            parsed.passwords_failed += 1;
                        }
                        parsed.connections.push(connection);
                    }
                    None => parsed.skipped += 1,
                }
            }
            _ => {}
        }
    }
    Ok(parsed)
}

/// Map one Navicat `<Connection>`'s normalized attributes onto a transfer entry plus whether a
/// password was present but could not be decrypted. Returns `None` when the engine is not one this
/// app supports.
fn navicat_connection(values: &BTreeMap<String, String>) -> Option<(TransferConnection, bool)> {
    let raw_type = pick(
        values,
        &[
            "conntype",
            "databasetype",
            "driver",
            "dbtype",
            "connectiontype",
            "type",
        ],
    )
    .unwrap_or_default();
    let port = pick(values, &["port", "serverport"])
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port > 0);
    let driver = navicat_driver(&raw_type, port)?;

    let name = pick(
        values,
        &["connectionname", "name", "connname", "caption", "title"],
    )
    .filter(|name| !name.trim().is_empty())
    .unwrap_or_else(|| driver.to_string());

    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut settings = ConnectionOptions::default();

    let host;
    let username;
    let mut database;
    if driver == "sqlite" {
        // A file engine stores its path in the profile's database field.
        let file = pick(
            values,
            &[
                "databasefile",
                "databasefilename",
                "filename",
                "filepath",
                "databasepath",
                "dbfile",
                "sqlitepath",
                "path",
                "database",
            ],
        )
        .unwrap_or_default();
        host = String::new();
        username = String::new();
        database = Some(file);
    } else {
        host = pick(
            values,
            &["host", "server", "hostname", "serverhost", "address"],
        )
        .unwrap_or_default();
        username = pick(values, &["username", "user", "uid"]).unwrap_or_default();
        database = pick(
            values,
            &[
                "database",
                "databasename",
                "initialdatabase",
                "servicename",
                "schema",
            ],
        )
        .filter(|value| !value.is_empty());
        if driver == "oracle" {
            if let Some(sid) = pick(values, &["sid"]).filter(|value| !value.is_empty()) {
                database = Some(sid);
                options.insert("oracle.connect_type".to_string(), "sid".to_string());
            } else {
                options.insert("oracle.connect_type".to_string(), "service".to_string());
            }
        }
    }

    let raw_password = pick(values, &["password"]).unwrap_or_default();
    let password = decrypt_navicat_password(&raw_password).filter(|password| !password.is_empty());
    let password_failed = !raw_password.trim().is_empty() && password.is_none();

    if truthy(pick(values, &["ssl", "usessl"]).as_deref()) {
        settings.tls.mode = TlsMode::Preferred;
    }
    if let Some(layer) = navicat_tunnel(values) {
        settings.tunnel.push(layer);
    }

    Some((
        TransferConnection {
            id: None,
            name,
            driver: driver.to_string(),
            host,
            port: port.unwrap_or(0),
            username,
            database,
            options,
            settings,
            password,
            color: None,
        },
        password_failed,
    ))
}

fn navicat_driver(raw_type: &str, port: Option<u16>) -> Option<&'static str> {
    let key = normalize_key(raw_type);
    match key.as_str() {
        "1" => Some("mysql"),
        "2" => Some("postgresql"),
        "3" => Some("sqlite"),
        "4" => Some("oracle"),
        "5" => Some("mariadb"),
        "7" => Some("sqlserver"),
        "" => None,
        _ => {
            if key.contains("mariadb") {
                Some("mariadb")
            } else if key.contains("mysql") {
                Some("mysql")
            } else if key.contains("postgres") {
                Some("postgresql")
            } else if key.contains("sqlite") {
                Some("sqlite")
            } else if key.contains("sqlserver") || key.contains("mssql") {
                Some("sqlserver")
            } else if key.contains("oracle") {
                Some("oracle")
            } else if key.contains("odbc") {
                Some("odbc")
            } else {
                port.and_then(|port| match port {
                    3306 => Some("mysql"),
                    5432 => Some("postgresql"),
                    1433 => Some("sqlserver"),
                    1521 => Some("oracle"),
                    _ => None,
                })
            }
        }
    }
}

fn navicat_tunnel(values: &BTreeMap<String, String>) -> Option<TunnelLayer> {
    let enabled = truthy(
        pick(
            values,
            &[
                "ssh",
                "usessh",
                "sshenabled",
                "enablessh",
                "usesshtunnel",
                "sshtunnelenabled",
            ],
        )
        .as_deref(),
    );
    if !enabled {
        return None;
    }
    let host = pick(values, &["sshhost", "sshtunnelhost", "tunnelhost"])?;
    let username = pick(
        values,
        &[
            "sshusername",
            "sshuser",
            "sshtunnelusername",
            "sshtunneluser",
            "tunnelusername",
        ],
    )?;
    if host.is_empty() || username.is_empty() {
        return None;
    }
    let auth_value = normalize_key(
        &pick(
            values,
            &[
                "sshauthenmethod",
                "sshauthmethod",
                "sshauthenticationmethod",
                "sshauthentication",
                "sshauth",
            ],
        )
        .unwrap_or_default(),
    );
    let key_path = pick(
        values,
        &[
            "sshprivatekey",
            "sshkeyfile",
            "sshkeypath",
            "sshidentityfile",
            "sshtunnelprivatekey",
        ],
    )
    .unwrap_or_default();
    let uses_key =
        auth_value.contains("key") || (!auth_value.contains("password") && !key_path.is_empty());
    let password = if uses_key {
        String::new()
    } else {
        pick(values, &["sshpassword", "sshtunnelpassword"])
            .as_deref()
            .and_then(decrypt_navicat_password)
            .unwrap_or_default()
    };
    let port = pick(values, &["sshport", "sshtunnelport", "tunnelport"])
        .and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
        .unwrap_or(22);
    Some(TunnelLayer {
        kind: TunnelKind::Ssh,
        host,
        port,
        username,
        password,
        key_path: if uses_key { key_path } else { String::new() },
        auth: if uses_key {
            TunnelAuth::KeyFile
        } else {
            TunnelAuth::Password
        },
    })
}

/// Decrypt a Navicat `.ncx` password field. Navicat 11 and 12+ use different ciphers, so both are
/// attempted: v2 (AES-128-CBC, Navicat 12+, where the hex is always a whole number of 16-byte
/// blocks) first, then v1 (Blowfish, Navicat 11, where the ciphertext length equals the password
/// length). A result that is not valid UTF-8 or contains a control character is rejected, so a
/// wrong cipher choice does not silently yield garbage. Returns `None` for empty, non-hex or
/// undecryptable input.
fn decrypt_navicat_password(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let ciphertext = hex::decode(trimmed).ok()?;
    if ciphertext.is_empty() {
        return None;
    }
    if ciphertext.len() % 16 == 0
        && let Some(password) = decrypt_navicat_v2(&ciphertext)
        && plausible_password(&password)
    {
        return Some(password);
    }
    decrypt_navicat_v1(&ciphertext).filter(|password| plausible_password(password))
}

/// Navicat 12+: AES-128-CBC with the fixed `libcckeylibcckey` key / `libcciv libcciv ` IV.
fn decrypt_navicat_v2(ciphertext: &[u8]) -> Option<String> {
    let plaintext = cbc::Decryptor::<Aes128>::new(NAVICAT_KEY.into(), NAVICAT_IV.into())
        .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
        .ok()?;
    String::from_utf8(plaintext).ok()
}

/// Navicat 11: Blowfish in a CFB-like chaining over ECB blocks. The key is `SHA1("3DC5CA39")` and
/// the IV is the encryption of an all-`0xFF` block (`D9 C7 C3 C8 87 0D 64 BD`).
fn decrypt_navicat_v1(ciphertext: &[u8]) -> Option<String> {
    use blowfish::Blowfish;
    use blowfish::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
    use sha1::Digest as _;

    let mut hasher = sha1::Sha1::new();
    hasher.update(NAVICAT_V1_KEY_SEED);
    let key = hasher.finalize();
    let cipher: Blowfish = Blowfish::new_from_slice(&key).ok()?;

    let block = |value: [u8; 8], decrypt: bool| -> [u8; 8] {
        let mut bytes = Block::<Blowfish>::from(value);
        if decrypt {
            cipher.decrypt_block(&mut bytes);
        } else {
            cipher.encrypt_block(&mut bytes);
        }
        let mut out = [0u8; 8];
        out.copy_from_slice(bytes.as_slice());
        out
    };

    let mut current = block([0xff; 8], false);
    let rounds = ciphertext.len() / 8;
    let leftover = ciphertext.len() % 8;
    let mut plaintext = Vec::with_capacity(ciphertext.len());
    for offset in (0..rounds * 8).step_by(8) {
        let chunk = &ciphertext[offset..offset + 8];
        let mut decrypted = block(chunk.try_into().ok()?, true);
        for (index, byte) in chunk.iter().enumerate() {
            decrypted[index] ^= current[index];
            current[index] ^= byte;
        }
        plaintext.extend_from_slice(&decrypted);
    }
    if leftover > 0 {
        current = block(current, false);
        for (index, byte) in ciphertext[rounds * 8..].iter().enumerate() {
            plaintext.push(byte ^ current[index]);
        }
    }
    String::from_utf8(plaintext).ok()
}

/// Whether a decrypted password looks like real text. Invalid UTF-8 is already rejected by
/// [`String::from_utf8`]; this additionally rejects control characters, which a mis-detected cipher
/// (e.g. AES run over a Blowfish ciphertext) would otherwise produce.
fn plausible_password(password: &str) -> bool {
    !password.is_empty() && !password.chars().any(char::is_control)
}

// ---------------------------------------------------------------------------------------------
// Password protection for the exported `.rgc` file
// ---------------------------------------------------------------------------------------------

/// A fixed key for the exported file's passwords. This is deliberately **not** a secret: it only
/// keeps passwords out of plain sight when a `.rgc` file is shared, the same idea as Navicat and
/// DBX encrypting the password field of their exports. It is not a substitute for a passphrase.
const PASSWORD_KEY: [u8; 32] = [
    0x72, 0x75, 0x73, 0x74, 0x67, 0x72, 0x69, 0x64, 0x2d, 0x63, 0x6f, 0x6e, 0x6e, 0x65, 0x63, 0x74,
    0x69, 0x6f, 0x6e, 0x73, 0x2d, 0x76, 0x31, 0x2d, 0x78, 0x63, 0x68, 0x61, 0x32, 0x30, 0x70, 0x79,
];
/// XChaCha20-Poly1305 nonce length.
const NONCE_LEN: usize = 24;

fn password_cipher() -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(&PASSWORD_KEY).expect("the export key is a valid 32-byte key")
}

/// Encrypt one password for the exported file: `base64(nonce || ciphertext || tag)`.
fn encrypt_password(plaintext: &str) -> Result<String, TransferError> {
    let nonce = XNonce::generate();
    let ciphertext = password_cipher()
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|_| TransferError::Parse("could not encrypt a password".to_string()))?;
    let mut blob = nonce.as_slice().to_vec();
    blob.extend_from_slice(&ciphertext);
    Ok(STANDARD.encode(blob))
}

/// Decrypt one password from an exported file; `None` when it is not a valid protected value.
fn decrypt_password(encoded: &str) -> Option<String> {
    let blob = STANDARD.decode(encoded).ok()?;
    if blob.len() <= NONCE_LEN {
        return None;
    }
    let nonce = XNonce::try_from(&blob[..NONCE_LEN]).ok()?;
    let plaintext = password_cipher().decrypt(&nonce, &blob[NONCE_LEN..]).ok()?;
    String::from_utf8(plaintext).ok()
}

// ---------------------------------------------------------------------------------------------
// DBX
// ---------------------------------------------------------------------------------------------

fn parse_dbx(content: &str) -> Result<ParsedConnections, TransferError> {
    let value: serde_json::Value =
        serde_json::from_str(content).map_err(|error| TransferError::Parse(error.to_string()))?;
    let array = match &value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(object) => object
            .get("connections")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                TransferError::Parse("no connections array (an encrypted export?)".to_string())
            })?,
        _ => {
            return Err(TransferError::Parse(
                "expected a connections array or object".to_string(),
            ));
        }
    };

    let mut parsed = ParsedConnections::default();
    for item in array {
        match dbx_connection(item) {
            Some(connection) => parsed.connections.push(connection),
            None => parsed.skipped += 1,
        }
    }
    Ok(parsed)
}

fn dbx_connection(value: &serde_json::Value) -> Option<TransferConnection> {
    let object = value.as_object()?;
    let db_type = get_str(object, "db_type").unwrap_or_default();
    let driver_profile = get_str(object, "driver_profile");
    let driver = dbx_driver(&db_type, driver_profile.as_deref())?;

    let name = get_str(object, "name")
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| driver.to_string());
    let mut host = get_str(object, "host").unwrap_or_default();
    let port = object.get("port").and_then(json_u16).unwrap_or(0);
    let username = get_str(object, "username").unwrap_or_default();
    let mut database = get_str(object, "database").filter(|value| !value.is_empty());

    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut settings = ConnectionOptions::default();

    if driver == "sqlite" {
        // DBX keeps a SQLite file path in `host`; the profile stores it as the database.
        database = Some(host).filter(|value| !value.is_empty());
        host = String::new();
    }
    if driver == "oracle" {
        let connect_type = match get_str(object, "oracle_connection_type").as_deref() {
            Some(value) if value.eq_ignore_ascii_case("sid") => "sid",
            _ => "service",
        };
        options.insert("oracle.connect_type".to_string(), connect_type.to_string());
    }
    if driver == "odbc"
        && let Some(connection_string) =
            get_str(object, "connection_string").filter(|value| !value.is_empty())
    {
        options.insert("odbc.connection_string".to_string(), connection_string);
    }
    if object.get("ssl").and_then(serde_json::Value::as_bool) == Some(true) {
        settings.tls.mode = TlsMode::Preferred;
    }
    if let Some(layer) = dbx_tunnel(object.get("transport_layers")) {
        settings.tunnel.push(layer);
    }

    Some(TransferConnection {
        id: None,
        name,
        driver: driver.to_string(),
        host,
        port,
        username,
        database,
        options,
        settings,
        password: get_str(object, "password").filter(|value| !value.is_empty()),
        color: get_str(object, "color").filter(|value| !value.is_empty()),
    })
}

fn dbx_driver(db_type: &str, driver_profile: Option<&str>) -> Option<&'static str> {
    let key = driver_profile
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(db_type)
        .to_ascii_lowercase();
    match key.as_str() {
        "mariadb" => Some("mariadb"),
        "mysql" => Some("mysql"),
        "postgres" | "postgresql" => Some("postgresql"),
        "sqlite" => Some("sqlite"),
        "sqlserver" | "mssql" => Some("sqlserver"),
        "oracle" => Some("oracle"),
        "odbc" | "jdbc" => Some("odbc"),
        _ => match db_type.to_ascii_lowercase().as_str() {
            "mysql" => Some("mysql"),
            "postgres" | "postgresql" => Some("postgresql"),
            "sqlite" => Some("sqlite"),
            "sqlserver" | "mssql" => Some("sqlserver"),
            "oracle" => Some("oracle"),
            "odbc" | "jdbc" => Some("odbc"),
            _ => None,
        },
    }
}

fn dbx_tunnel(value: Option<&serde_json::Value>) -> Option<TunnelLayer> {
    let array = value?.as_array()?;
    for layer in array {
        let object = layer.as_object()?;
        if get_str(object, "type").as_deref() != Some("ssh") {
            continue;
        }
        let host = get_str(object, "host")?;
        let username = get_str(object, "user")?;
        if host.is_empty() || username.is_empty() {
            continue;
        }
        let auth_method = get_str(object, "auth_method").unwrap_or_default();
        let key_path = get_str(object, "key_path").unwrap_or_default();
        let uses_key = auth_method.eq_ignore_ascii_case("key")
            || (auth_method.is_empty() && !key_path.is_empty());
        return Some(TunnelLayer {
            kind: TunnelKind::Ssh,
            host,
            port: object
                .get("port")
                .and_then(json_u16)
                .filter(|p| *p > 0)
                .unwrap_or(22),
            username,
            password: if uses_key {
                String::new()
            } else {
                get_str(object, "password").unwrap_or_default()
            },
            key_path: if uses_key { key_path } else { String::new() },
            auth: if uses_key {
                TunnelAuth::KeyFile
            } else {
                TunnelAuth::Password
            },
        });
    }
    None
}

// ---------------------------------------------------------------------------------------------
// DataGrip / IntelliJ IDEA (clipboard paste)
// ---------------------------------------------------------------------------------------------

fn parse_datagrip(
    content: &str,
    project_dir: Option<&Path>,
) -> Result<ParsedConnections, TransferError> {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_str(content);
    reader.config_mut().trim_text(true);

    let mut parsed = ParsedConnections::default();
    let mut found = false;
    let mut wrapper_depth = 0usize;
    loop {
        match reader.read_event().map_err(datagrip_xml_error)? {
            Event::Eof if wrapper_depth != 0 => {
                return Err(TransferError::DataGrip(DataGripIssue::UnclosedXmlWrapper));
            }
            Event::Eof => break,
            Event::Start(element)
                if element.name().as_ref().eq_ignore_ascii_case(b"data-source") =>
            {
                found = true;
                let name = datagrip_attr(&element, b"name");
                let fields = read_datagrip_body(&mut reader, element.name())?;
                match datagrip_connection(name.as_deref(), fields, project_dir) {
                    Ok(Some(connection)) => parsed.connections.push(connection),
                    Ok(None) => parsed.skipped += 1,
                    Err(error) => {
                        parsed.skipped += 1;
                        let issue = match error {
                            TransferError::DataGrip(issue) => issue,
                            // Generic parse fallout has no structured variant yet; keep the
                            // payload out of the issue so the UI never shows English text.
                            // `UnsupportedPostgresHostaddr` is never actually produced here —
                            // `datagrip_connection` doesn't read `hostaddr` — but the arm must
                            // stay exhaustive, so it maps to `Other` rather than being silently
                            // dropped if that ever changes.
                            TransferError::Parse(_)
                            | TransferError::UnsupportedPostgresHostaddr => DataGripIssue::Other,
                        };
                        let label = name
                            .as_deref()
                            .filter(|name| !name.trim().is_empty())
                            .map(str::to_owned);
                        parsed
                            .source_errors
                            .push(DataGripSourceError { label, issue });
                    }
                }
            }
            Event::Empty(element)
                if element.name().as_ref().eq_ignore_ascii_case(b"data-source") =>
            {
                found = true;
                parsed.skipped += 1;
            }
            Event::Start(_) => wrapper_depth += 1,
            // An End with no matching Start (malformed wrapper around `<data-source>`) must not
            // underflow `usize` — saturate instead of `-= 1`.
            Event::End(_) => wrapper_depth = wrapper_depth.saturating_sub(1),
            _ => {}
        }
    }
    if !found {
        return Err(TransferError::DataGrip(DataGripIssue::NoDataSourceFound));
    }
    Ok(parsed)
}

/// One DataGrip `<data-source>`'s children this importer reads; everything else (schema mapping,
/// working directory, the synchronize flag, ...) is ignored.
#[derive(Debug, Default)]
struct DataGripFields {
    jdbc_url: String,
    driver_ref: String,
    jdbc_driver_class: String,
    jdbc_properties: BTreeMap<String, String>,
    driver_version: Option<(u32, u32)>,
    user_name: Option<String>,
    product: String,
    dbms: String,
}

impl DataGripFields {
    fn read_database_info(&mut self, element: &quick_xml::events::BytesStart<'_>) {
        self.product = datagrip_attr(element, b"product").unwrap_or_default();
        self.dbms = datagrip_attr(element, b"dbms").unwrap_or_default();
        self.driver_version = [b"exact-driver-version".as_slice(), b"driver-version"]
            .into_iter()
            .filter_map(|key| datagrip_attr(element, key))
            .find_map(|value| {
                let mut parts = value.trim().split('.');
                Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
            });
    }
}

fn datagrip_xml_error(_error: impl std::fmt::Display) -> TransferError {
    // Drop the parser's own message: it is English / library-locale and must not reach the UI
    // through `DataGripIssue` (see AGENTS.md internationalization). Call sites still pass the
    // detail so a future logger can record it without changing every map_err.
    TransferError::DataGrip(DataGripIssue::InvalidXml)
}

/// Read direct children up to the matching end of this source.
fn read_datagrip_body(
    reader: &mut quick_xml::Reader<&[u8]>,
    root: quick_xml::name::QName<'_>,
) -> Result<DataGripFields, TransferError> {
    use quick_xml::events::Event;

    let mut fields = DataGripFields::default();
    loop {
        match reader.read_event().map_err(datagrip_xml_error)? {
            Event::End(element) if element.name() == root => return Ok(fields),
            Event::Eof | Event::End(_) => {
                return Err(datagrip_xml_error("missing </data-source>"));
            }
            Event::Start(element) => {
                let name = element.name();
                let tag = name.as_ref();
                if tag.eq_ignore_ascii_case(b"database-info") {
                    fields.read_database_info(&element);
                    reader.read_to_end(name).map_err(datagrip_xml_error)?;
                } else if tag.eq_ignore_ascii_case(b"jdbc-url") {
                    fields.jdbc_url = datagrip_element_text(reader, name)?;
                } else if tag.eq_ignore_ascii_case(b"driver-ref") {
                    fields.driver_ref = datagrip_element_text(reader, name)?;
                } else if tag.eq_ignore_ascii_case(b"jdbc-driver") {
                    fields.jdbc_driver_class = datagrip_element_text(reader, name)?;
                } else if tag.eq_ignore_ascii_case(b"jdbc-additional-properties") {
                    read_datagrip_properties(reader, name, &mut fields.jdbc_properties)?;
                } else if tag.eq_ignore_ascii_case(b"user-name") {
                    fields.user_name = Some(datagrip_element_text(reader, name)?);
                } else {
                    reader.read_to_end(name).map_err(datagrip_xml_error)?;
                }
            }
            Event::Empty(element)
                if element
                    .name()
                    .as_ref()
                    .eq_ignore_ascii_case(b"database-info") =>
            {
                fields.read_database_info(&element);
            }
            _ => {}
        }
    }
}

/// Read DataGrip's `<property name="..." value="..." />` JDBC properties.
fn read_datagrip_properties(
    reader: &mut quick_xml::Reader<&[u8]>,
    root: quick_xml::name::QName<'_>,
    properties: &mut BTreeMap<String, String>,
) -> Result<(), TransferError> {
    use quick_xml::events::Event;

    loop {
        let event = reader.read_event().map_err(datagrip_xml_error)?;
        match &event {
            Event::End(element) if element.name() == root => return Ok(()),
            Event::Eof | Event::End(_) => {
                return Err(datagrip_xml_error("missing </jdbc-additional-properties>"));
            }
            Event::Start(element) | Event::Empty(element) => {
                if element.name().as_ref().eq_ignore_ascii_case(b"property") {
                    let mut name = None;
                    let mut value = None;
                    for attribute in element.attributes() {
                        let attribute = attribute.map_err(datagrip_xml_error)?;
                        let target = match attribute.key.as_ref() {
                            b"name" => &mut name,
                            b"value" => &mut value,
                            _ => continue,
                        };
                        *target = Some(
                            attribute
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map_err(datagrip_xml_error)?
                                .into_owned(),
                        );
                    }
                    if let Some(name) = name {
                        properties
                            .insert(name.trim().to_ascii_lowercase(), value.unwrap_or_default());
                    }
                }
                if matches!(event, Event::Start(_)) {
                    reader
                        .read_to_end(element.name())
                        .map_err(datagrip_xml_error)?;
                }
            }
            _ => {}
        }
    }
}

/// One attribute's value from a `<data-source>`/`<database-info>` start tag.
fn datagrip_attr(element: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attribute in element.attributes().flatten() {
        if attribute.key.as_ref().eq_ignore_ascii_case(key) {
            return attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned());
        }
    }
    None
}

/// An element's full text content (entities unescaped), read up to its matching end tag.
fn datagrip_element_text(
    reader: &mut quick_xml::Reader<&[u8]>,
    name: quick_xml::name::QName<'_>,
) -> Result<String, TransferError> {
    let text = reader.read_text(name).map_err(datagrip_xml_error)?;
    let decoded = text.decode().map_err(datagrip_xml_error)?;
    let value = quick_xml::escape::unescape(&decoded).map_err(datagrip_xml_error)?;
    Ok(value.trim().to_string())
}

/// Map a DataGrip source onto a transfer entry, skipping unsupported engines and missing URLs.
fn datagrip_connection(
    name: Option<&str>,
    mut fields: DataGripFields,
    project_dir: Option<&Path>,
) -> Result<Option<TransferConnection>, TransferError> {
    let Some((scheme, rest)) = fields
        .jdbc_url
        .trim()
        .strip_prefix("jdbc:")
        .and_then(|url| url.split_once(':'))
    else {
        return Ok(None);
    };
    let Some(driver) = datagrip_driver(&fields, scheme) else {
        return Ok(None);
    };

    let name = name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(driver)
        .to_owned();

    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut settings = ConnectionOptions::default();
    let mut host = String::new();
    let mut port: Option<u16> = None;
    // Every match arm below assigns this unconditionally.
    let database: Option<String>;
    let mut username = fields
        .user_name
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_owned();

    match driver {
        "sqlite" => {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            let path = if let Some(uri) = path.strip_prefix("file:") {
                let (filename, read_only) = parse_sqlite_file_uri(uri)?;
                settings.read_only = read_only;
                filename
            } else {
                path.trim().to_owned()
            };
            let path = expand_datagrip_macros(&path, project_dir)?;
            if path.trim().is_empty() || path.trim() == ":memory:" || path.contains('\0') {
                return Err(TransferError::DataGrip(
                    DataGripIssue::InvalidSqliteFilename,
                ));
            }
            database = Some(path);
        }
        "sqlserver" => {
            // jTDS embeds the real sub-protocol in `rest` (`jdbc:jtds:sqlserver://...`), so the
            // scheme split above only peeled off `jtds:` — strip the embedded `sqlserver:` too
            // before looking for the `//` authority prefix.
            let rest = if scheme.eq_ignore_ascii_case("jtds") {
                rest.strip_prefix("sqlserver:").unwrap_or(rest)
            } else {
                rest
            };
            let authority = rest.strip_prefix("//").unwrap_or(rest);
            let mut parsed = parse_jdbc_semicolon(authority)?;
            if let Some(port) = parsed.port {
                parsed
                    .params
                    .entry("portnumber".to_string())
                    .or_insert_with(|| port.to_string());
            }
            let mut params: BTreeMap<_, _> = std::mem::take(&mut fields.jdbc_properties)
                .into_iter()
                .map(|(key, value)| (sqlserver_jdbc_property_key(&key).to_owned(), value))
                .collect();
            params.extend(parsed.params);

            host = parsed.host;
            if host.is_empty() {
                host = params.get("servername").cloned().unwrap_or_default();
            }
            port = params
                .get("portnumber")
                .map(|value| value.trim().parse::<u16>())
                .transpose()
                .map_err(|_| TransferError::DataGrip(DataGripIssue::InvalidSqlServerTcpPort))?;
            let instance = host
                .split_once('\\')
                .map(|(_, instance)| instance)
                .or_else(|| params.get("instancename").map(String::as_str))
                .or_else(|| {
                    scheme
                        .eq_ignore_ascii_case("jtds")
                        .then(|| params.get("instance").map(String::as_str))
                        .flatten()
                })
                .filter(|instance| !instance.is_empty());
            if let Some(instance) = instance {
                if port.is_none_or(|port| port == 0) {
                    return Err(TransferError::DataGrip(
                        DataGripIssue::SqlServerNamedInstanceNeedsPort,
                    ));
                }
                if !host.contains('\\') {
                    host = format!("{host}\\{instance}");
                }
            }
            database = parsed
                .database
                .or_else(|| params.get("databasename").cloned());
            if username.is_empty() {
                username = params.get("user").cloned().unwrap_or_default();
            }
            settings.tls.mode = jdbc_sqlserver_tls_mode(&params, &fields, scheme)?;
        }
        "oracle" => {
            let target = rest
                .split_once('@')
                .map_or(rest, |(_, target)| target)
                .trim();
            if target.starts_with('(') {
                options.insert("oracle.connect_string".to_string(), target.to_string());
                options.insert(
                    "oracle.connect_type".to_string(),
                    "connect_string".to_string(),
                );
                database = None;
            } else if let Some((protocol, address)) = target.split_once(':')
                && (protocol.eq_ignore_ascii_case("tcp") || protocol.eq_ignore_ascii_case("tcps"))
            {
                // The thin driver accepts Easy Connect strings but does not parse their
                // JDBC query options, which can include wallet and certificate settings.
                if address.contains('?') {
                    return Err(TransferError::DataGrip(
                        DataGripIssue::UnsupportedOracleUrlParameters(
                            protocol.to_ascii_uppercase(),
                        ),
                    ));
                }
                let address = address.strip_prefix("//").unwrap_or(address);
                options.insert(
                    "oracle.connect_string".to_string(),
                    format!("{}://{address}", protocol.to_ascii_lowercase()),
                );
                options.insert(
                    "oracle.connect_type".to_string(),
                    "connect_string".to_string(),
                );
                database = None;
            } else {
                let (parsed, connect_type) = parse_jdbc_oracle(target);
                host = parsed.host;
                port = parsed.port;
                database = if connect_type == "tns" {
                    options.insert(
                        "oracle.tns_alias".to_string(),
                        parsed.database.unwrap_or_default(),
                    );
                    None
                } else {
                    parsed.database
                };
                options.insert("oracle.connect_type".to_string(), connect_type.to_string());
            }
        }
        _ => {
            let (transport, authority) = if driver == "clickhouse" {
                match rest.split_once("://") {
                    Some((scheme, authority))
                        if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") =>
                    {
                        (Some(scheme), authority)
                    }
                    _ => (None, rest),
                }
            } else {
                (None, rest)
            };
            let syntax = if driver == "postgresql" {
                SlashUrlSyntax::PostgresJdbc
            } else {
                SlashUrlSyntax::Other
            };
            let parsed = parse_slash_url(authority, syntax)?;
            let mut params = std::mem::take(&mut fields.jdbc_properties);
            // Explicit JDBC URL properties take precedence over the driver's Properties defaults.
            params.extend(parsed.params);
            host = parsed.host;
            if matches!(driver, "postgresql" | "mysql" | "mariadb")
                && let Some(literal) = host
                    .strip_prefix('[')
                    .and_then(|host| host.strip_suffix(']'))
            {
                host = literal.to_owned();
            }
            port = parsed.port;
            if username.is_empty() {
                username = params.get("user").cloned().unwrap_or_default();
            }
            database = parsed.database.or_else(|| {
                (driver == "postgresql" && !username.is_empty()).then(|| username.clone())
            });
            settings.tls.mode = match driver {
                "postgresql" => jdbc_postgres_tls_mode(&params)?,
                "mysql" => jdbc_mysql_tls_mode(&params)?,
                "mariadb" => jdbc_mariadb_tls_mode(&params, fields.driver_version)?,
                "clickhouse"
                    if transport.is_some_and(|value| value.eq_ignore_ascii_case("https"))
                        || truthy_param(params.get("ssl")) =>
                {
                    port = port.or(Some(8443));
                    TlsMode::VerifyIdentity
                }
                _ if truthy_param(params.get("ssl").or_else(|| params.get("usessl"))) => {
                    TlsMode::Preferred
                }
                _ => TlsMode::Disabled,
            };
            if let Some(ca) = params.get("sslrootcert") {
                settings.tls.ca = expand_datagrip_macros(ca, project_dir)?;
            }
            if let Some(cert) = params.get("sslcert") {
                settings.tls.cert = expand_datagrip_macros(cert, project_dir)?;
            }
            if let Some(key) = params.get("sslkey") {
                let key = expand_datagrip_macros(key, project_dir)?;
                if driver == "postgresql" {
                    validate_postgres_client_key(&key)?;
                }
                settings.tls.key = key;
            }
        }
    }

    Ok(Some(TransferConnection {
        id: None,
        name,
        driver: driver.to_string(),
        host,
        port: port.unwrap_or(0),
        username,
        database,
        options,
        settings,
        // DataGrip keeps secrets in its own store (`<secret-storage>`), never in this payload.
        password: None,
        color: None,
    }))
}

/// The engine a `<data-source>` names. The JDBC driver *class* the user actually loaded is
/// authoritative for MySQL vs MariaDB: DataGrip's own `dbms`/`driver-ref` sometimes read
/// "MARIADB" for a MySQL-protocol-compatible server the user still treats as MySQL (a managed
/// MySQL service whose handshake identifies as MariaDB-compatible), but the loaded driver class
/// says which dialect was actually picked. Every other engine has no such ambiguity, so the
/// fallback chain (`driver-ref` → `dbms` → `product` → the URL's own scheme) is enough for them.
fn datagrip_driver(fields: &DataGripFields, scheme: &str) -> Option<&'static str> {
    let driver_class = normalize_key(&fields.jdbc_driver_class);
    if driver_class.contains("mariadb") {
        return Some("mariadb");
    }
    if driver_class.contains("mysql") {
        return Some("mysql");
    }
    for key in [&fields.driver_ref, &fields.dbms, &fields.product] {
        if let Some(driver) = datagrip_engine_key(&normalize_key(key)) {
            return Some(driver);
        }
    }
    datagrip_engine_key(&normalize_key(scheme))
}

fn datagrip_engine_key(key: &str) -> Option<&'static str> {
    if key.is_empty() {
        return None;
    }
    if key.contains("mariadb") {
        Some("mariadb")
    } else if key.contains("mysql") {
        Some("mysql")
    } else if key.contains("postgres") {
        Some("postgresql")
    } else if key.contains("sqlite") {
        Some("sqlite")
    } else if key.contains("sqlserver") || key.contains("jtds") || key.contains("mssql") {
        Some("sqlserver")
    } else if key.contains("oracle") {
        Some("oracle")
    } else if key.contains("clickhouse") {
        Some("clickhouse")
    } else if key.contains("redis") {
        Some("redis")
    } else {
        None
    }
}

/// A JDBC URL's authority plus whatever this importer could read from its path/parameters.
struct JdbcAuthority {
    host: String,
    port: Option<u16>,
    database: Option<String>,
    params: BTreeMap<String, String>,
}

fn validate_postgres_client_key(key: &str) -> Result<(), TransferError> {
    if Path::new(key.trim())
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "pk8" | "der" | "p12" | "pfx"
            )
        })
    {
        return Err(TransferError::DataGrip(
            DataGripIssue::PostgresRequiresPemClientKey,
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SlashUrlSyntax {
    PostgresJdbc,
    PostgresUri,
    Other,
}

/// `host[:port][/database][?key=value&key=value...]`, or just a database name for PostgreSQL.
fn parse_slash_url(rest: &str, syntax: SlashUrlSyntax) -> Result<JdbcAuthority, TransferError> {
    let postgres = syntax != SlashUrlSyntax::Other;
    let (before_query, query) = split_once_char(rest, '?');
    let (authority, path) = match before_query.strip_prefix("//") {
        Some(authority) => split_once_char(authority, '/'),
        None if postgres => ("localhost", Some(before_query)),
        None => split_once_char(before_query, '/'),
    };
    // An empty authority (`mysql://user:pass@/db`, a common Unix-socket DSN style for
    // Rails/PHP/Node clients) must not leave `host` empty — default it like libpq does for
    // PostgreSQL instead of producing a connection profile that silently can't connect.
    let authority = if authority.is_empty() {
        "localhost"
    } else {
        authority
    };
    let (host, port) = split_host_port(authority);
    let database = path
        .map(|value| value.trim_matches('/'))
        .filter(|value| !value.is_empty())
        .map(|value| {
            if syntax == SlashUrlSyntax::PostgresJdbc {
                decode_jdbc_form_component(value)
            } else {
                decode_jdbc_component(value)
            }
        })
        .transpose()?;
    let query = query.unwrap_or_default();
    let params = if syntax == SlashUrlSyntax::PostgresUri {
        // libpq percent-decodes URI keys and values and preserves literal plus signs.
        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                Ok((
                    decode_jdbc_component(key)?.to_ascii_lowercase(),
                    decode_jdbc_component(value)?,
                ))
            })
            .collect::<Result<_, TransferError>>()?
    } else {
        let mut params = parse_jdbc_query_params(query);
        for (key, value) in &mut params {
            // pgJDBC form-decodes every URL parameter, including certificate paths.
            *value = if !postgres && matches!(key.as_str(), "sslrootcert" | "sslcert" | "sslkey") {
                decode_jdbc_component(value)?
            } else {
                decode_jdbc_form_component(value)?
            };
        }
        params
    };
    Ok(JdbcAuthority {
        host,
        port,
        database,
        params,
    })
}

/// A SQLite file URI uses percent escapes, while a plain JDBC filename is literal.
fn parse_sqlite_file_uri(uri: &str) -> Result<(String, bool), TransferError> {
    let (uri, _) = split_once_char(uri, '#');
    let (filename, query) = split_once_char(uri, '?');
    let filename = if let Some(authority_path) = filename.strip_prefix("//") {
        match authority_path.find('/') {
            Some(slash) if matches!(&authority_path[..slash], "" | "localhost") => {
                &authority_path[slash..]
            }
            _ => {
                return Err(TransferError::DataGrip(
                    DataGripIssue::NonLocalSqliteFileUriAuthority,
                ));
            }
        }
    } else {
        filename
    };
    let mut read_only = false;
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match (
            decode_jdbc_component(key)?.as_str(),
            decode_jdbc_component(value)?.as_str(),
        ) {
            ("mode", "ro") => read_only = true,
            ("mode", "rw") => read_only = false,
            ("mode", _) => {
                return Err(TransferError::DataGrip(
                    DataGripIssue::UnsupportedSqliteFileUriMode,
                ));
            }
            _ => {
                return Err(TransferError::DataGrip(
                    DataGripIssue::UnsupportedSqliteFileUriParameter,
                ));
            }
        }
    }

    let filename = decode_jdbc_component(filename)?;
    if filename.is_empty() || filename == ":memory:" || filename.contains('\0') {
        return Err(TransferError::DataGrip(
            DataGripIssue::InvalidSqliteFilename,
        ));
    }
    #[cfg(windows)]
    let filename = if matches!(filename.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic())
    {
        filename[1..].to_owned()
    } else {
        filename
    };
    Ok((filename, read_only))
}

fn decode_jdbc_form_component(value: &str) -> Result<String, TransferError> {
    decode_jdbc_component(&value.replace('+', " "))
}

fn decode_jdbc_component(value: &str) -> Result<String, TransferError> {
    percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .map(|decoded| decoded.into_owned())
        .map_err(|_| TransferError::DataGrip(DataGripIssue::InvalidJdbcUtf8))
}

/// `host[:port][;key=value;key=value...]` — SQL Server's own JDBC shape, where the database name
/// is normally the `databaseName` property. jTDS's canonical shape instead puts it in a path
/// segment (`host[:port][/database][;key=value...]`), so a `/` ahead of the first `;` wins over
/// `databaseName` when both are present.
fn parse_jdbc_semicolon(rest: &str) -> Result<JdbcAuthority, TransferError> {
    let (authority, props) = split_once_char(rest, ';');
    let (host_port, path_database) = split_once_char(authority, '/');
    let (host, port) = split_host_port(host_port);
    let params = parse_sqlserver_jdbc_properties(props.unwrap_or_default())?;
    let database = path_database
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(JdbcAuthority {
        host,
        port,
        database,
        params,
    })
}

fn parse_sqlserver_jdbc_properties(
    mut raw: &str,
) -> Result<BTreeMap<String, String>, TransferError> {
    let mut params = BTreeMap::new();
    while !raw.is_empty() {
        let (key, value) = match raw.find(['=', ';']) {
            Some(index) if raw.as_bytes()[index] == b'=' => {
                let (value, rest) = parse_sqlserver_jdbc_property_value(&raw[index + 1..])?;
                let key = &raw[..index];
                raw = rest;
                (key, value)
            }
            _ => {
                let (key, rest) = split_once_char(raw, ';');
                raw = rest.unwrap_or_default();
                (key, String::new())
            }
        };
        let key = key.trim();
        if !key.is_empty() {
            let key = key.to_ascii_lowercase();
            params.insert(sqlserver_jdbc_property_key(&key).to_owned(), value);
        }
    }
    Ok(params)
}

fn sqlserver_jdbc_property_key(key: &str) -> &str {
    match key {
        "database" => "databasename",
        "port" => "portnumber",
        _ => key,
    }
}

fn parse_sqlserver_jdbc_property_value(raw: &str) -> Result<(String, &str), TransferError> {
    let Some(mut raw) = raw.trim_start().strip_prefix('{') else {
        let (value, rest) = split_once_char(raw, ';');
        return Ok((value.trim().to_owned(), rest.unwrap_or_default()));
    };
    let mut value = String::new();
    while let Some((part, tail)) = raw.split_once('}') {
        value.push_str(part);
        if let Some(rest) = tail.strip_prefix('}') {
            value.push('}');
            raw = rest;
            continue;
        }
        let tail = tail.trim_start();
        if tail.is_empty() {
            return Ok((value, ""));
        }
        if let Some(rest) = tail.strip_prefix(';') {
            return Ok((value, rest));
        }
        break;
    }
    Err(TransferError::DataGrip(
        DataGripIssue::InvalidSqlServerBraceQuotedProperty,
    ))
}

/// Oracle SID, Easy Connect service, or bare TNS alias (returned in the database slot).
fn parse_jdbc_oracle(after_at: &str) -> (JdbcAuthority, &'static str) {
    if let Some(stripped) = after_at.strip_prefix("//") {
        let (authority, service) = split_once_char(stripped, '/');
        let (host, port) = split_host_port(authority);
        let database = service
            .map(str::to_string)
            .filter(|value| !value.is_empty());
        return (
            JdbcAuthority {
                host,
                port,
                database,
                params: BTreeMap::new(),
            },
            "service",
        );
    }
    if let Some((authority, service)) = after_at.split_once('/') {
        let (host, port) = split_host_port(authority);
        return (
            JdbcAuthority {
                host,
                port,
                database: Some(service.to_string()).filter(|value| !value.is_empty()),
                params: BTreeMap::new(),
            },
            "service",
        );
    }
    if !after_at.is_empty() && !after_at.contains([':', '(']) {
        return (
            JdbcAuthority {
                host: String::new(),
                port: None,
                database: Some(after_at.to_owned()),
                params: BTreeMap::new(),
            },
            "tns",
        );
    }
    let mut parts = after_at.rsplitn(2, ':');
    let sid = parts.next().unwrap_or_default().to_string();
    let authority = parts.next().unwrap_or(after_at);
    let (host, port) = split_host_port(authority);
    (
        JdbcAuthority {
            host,
            port,
            database: Some(sid).filter(|value| !value.is_empty()),
            params: BTreeMap::new(),
        },
        "sid",
    )
}

fn split_once_char(value: &str, separator: char) -> (&str, Option<&str>) {
    match value.split_once(separator) {
        Some((before, after)) => (before, Some(after)),
        None => (value, None),
    }
}

/// `host` or `host:port` (a comma-separated failover list keeps only its first host).
fn split_host_port(authority: &str) -> (String, Option<u16>) {
    let authority = authority.split(',').next().unwrap_or(authority).trim();
    if let Some((host, port)) = authority.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
    {
        return (host.to_string(), Some(port));
    }
    (authority.to_string(), None)
}

fn parse_jdbc_query_params(raw: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    for pair in raw.split('&') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    params
}

fn jdbc_postgres_tls_mode(params: &BTreeMap<String, String>) -> Result<TlsMode, TransferError> {
    let Some(mode) = params.get("sslmode") else {
        return Ok(
            if params.get("ssl").is_some_and(|value| value.is_empty())
                || truthy_param(params.get("ssl"))
            {
                TlsMode::VerifyIdentity
            } else {
                TlsMode::Preferred
            },
        );
    };
    if mode.trim().eq_ignore_ascii_case("allow") {
        return Err(TransferError::DataGrip(
            DataGripIssue::UnsupportedPostgresSslModeAllow,
        ));
    }
    jdbc_hyphenated_tls_mode(mode).ok_or(TransferError::DataGrip(
        DataGripIssue::UnknownPostgresSslMode,
    ))
}

fn jdbc_hyphenated_tls_mode(mode: &str) -> Option<TlsMode> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "disable" => Some(TlsMode::Disabled),
        "prefer" => Some(TlsMode::Preferred),
        "require" => Some(TlsMode::Required),
        "verify-ca" => Some(TlsMode::VerifyCa),
        "verify-full" => Some(TlsMode::VerifyIdentity),
        _ => None,
    }
}

fn jdbc_mariadb_tls_mode(
    params: &BTreeMap<String, String>,
    driver_version: Option<(u32, u32)>,
) -> Result<TlsMode, TransferError> {
    let mode = if let Some(mode) = params.get("sslmode") {
        match mode.trim().to_ascii_lowercase().as_str() {
            "trust" => TlsMode::Required,
            "verify_ca" => TlsMode::VerifyCa,
            "verify_full" | "true" | "1" => TlsMode::VerifyIdentity,
            "allow" => {
                return Err(TransferError::DataGrip(
                    DataGripIssue::UnsupportedMariaDbSslModeAllow,
                ));
            }
            _ => jdbc_hyphenated_tls_mode(mode).ok_or(TransferError::DataGrip(
                DataGripIssue::UnknownMariaDbSslMode,
            ))?,
        }
    } else if let Some(use_ssl) = params.get("usessl").or_else(|| params.get("ssl")) {
        if !truthy_param(Some(use_ssl)) {
            TlsMode::Disabled
        } else if truthy_param(params.get("trustservercertificate")) {
            TlsMode::Required
        } else if truthy_param(params.get("disablesslhostnameverification")) {
            TlsMode::VerifyCa
        } else {
            TlsMode::VerifyIdentity
        }
    } else if driver_version.is_some_and(|(major, _)| major < 4) {
        TlsMode::Disabled
    } else {
        // Connector/J 4.0 switched to verified TLS. With no version, use the current default
        // rather than potentially importing a verified connection as plaintext.
        TlsMode::VerifyIdentity
    };
    if matches!(mode, TlsMode::VerifyCa | TlsMode::VerifyIdentity)
        && ["serversslcert", "truststore", "trustcertificatekeystoreurl"]
            .iter()
            .any(|key| params.contains_key(*key))
    {
        return Err(TransferError::DataGrip(
            DataGripIssue::UnsupportedMariaDbCertTrust,
        ));
    }
    Ok(mode)
}

fn jdbc_mysql_tls_mode(params: &BTreeMap<String, String>) -> Result<TlsMode, TransferError> {
    if let Some(mode) = params.get("sslmode") {
        return match mode.trim().to_ascii_lowercase().as_str() {
            "disabled" => Ok(TlsMode::Disabled),
            "preferred" => Ok(TlsMode::Preferred),
            "required" => Ok(TlsMode::Required),
            "verify_ca" => Ok(TlsMode::VerifyCa),
            "verify_identity" => Ok(TlsMode::VerifyIdentity),
            _ => Err(TransferError::DataGrip(DataGripIssue::UnknownMySqlSslMode)),
        };
    }
    if params.contains_key("usessl") && !truthy_param(params.get("usessl")) {
        Ok(TlsMode::Disabled)
    } else if truthy_param(params.get("verifyservercertificate")) {
        Ok(TlsMode::VerifyCa)
    } else if truthy_param(params.get("requiressl")) {
        Ok(TlsMode::Required)
    } else {
        Ok(TlsMode::Preferred)
    }
}

fn jdbc_sqlserver_tls_mode(
    params: &BTreeMap<String, String>,
    fields: &DataGripFields,
    scheme: &str,
) -> Result<TlsMode, TransferError> {
    if scheme.eq_ignore_ascii_case("jtds")
        || fields
            .jdbc_driver_class
            .starts_with("net.sourceforge.jtds.")
    {
        return match params
            .get("ssl")
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("off") => Ok(TlsMode::Disabled),
            Some("require") => Ok(TlsMode::Required),
            // Tiberius cannot fall back like request or validate just the CA like authenticate.
            Some(mode @ ("request" | "authenticate")) => Err(TransferError::DataGrip(
                DataGripIssue::UnsupportedJtdsSslMode(mode.to_owned()),
            )),
            Some(_) => Err(TransferError::DataGrip(DataGripIssue::UnknownJtdsSslMode)),
        };
    }

    let encrypt = match params
        .get("encrypt")
        .map(|value| value.to_ascii_lowercase())
    {
        None => {
            // Microsoft JDBC 10.2 changed the default to encrypted. Use the current default
            // when the IDE has not connected yet and has no driver version in database-info.
            fields
                .driver_version
                .is_none_or(|version| version >= (10, 2))
        }
        Some(value) if value == "true" => true,
        Some(value) if value == "false" => false,
        Some(value) if value == "strict" => {
            return Err(TransferError::DataGrip(
                DataGripIssue::UnsupportedSqlServerEncryptStrict,
            ));
        }
        Some(_) => {
            return Err(TransferError::DataGrip(
                DataGripIssue::UnknownSqlServerEncryptValue,
            ));
        }
    };
    Ok(if !encrypt {
        TlsMode::Disabled
    } else if truthy_param(params.get("trustservercertificate")) {
        TlsMode::Required
    } else {
        TlsMode::VerifyIdentity
    })
}

/// Interpret a JDBC URL boolean query/property value (`1`/`true`/`yes`/`on`).
fn truthy_param(value: Option<&String>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(ref value) if matches!(value.as_str(), "1" | "true" | "yes" | "on")
    )
}

// ---------------------------------------------------------------------------------------------
// Connection URL paste (JDBC / R2DBC / plain DSN)
// ---------------------------------------------------------------------------------------------

/// Strip an optional `NAME=`/`export NAME=` environment-variable wrapper and surrounding quotes
/// from a pasted `DATABASE_URL`-style line, leaving just the URL. The `=` before any `://` guard
/// keeps a bare URL whose query string happens to contain `=` (every one does) from being
/// mistaken for an assignment.
fn connection_url_body(content: &str) -> &str {
    let mut body = content.trim();
    if let Some(rest) = body.strip_prefix("export ") {
        body = rest.trim_start();
    }
    if let Some(eq) = body.find('=') {
        let name = &body[..eq];
        if !name.contains("://")
            && !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && name
                .chars()
                .all(|char| char.is_ascii_alphanumeric() || char == '_')
        {
            body = body[eq + 1..].trim_start();
        }
    }
    let bytes = body.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(b'"'), Some(b'"')) | (Some(b'\''), Some(b'\'')) if bytes.len() >= 2 => {
            &body[1..body.len() - 1]
        }
        _ => body,
    }
}

/// Map a connection URL's scheme (lowercased, with any `jdbc:`/`r2dbc:` wrapper and R2DBC
/// pooling/failover modifier already stripped) to the engine it names. See the module doc comment
/// for why this is narrower than [`datagrip_driver`]'s engine list.
fn connection_url_driver(scheme: &str) -> Option<&'static str> {
    match scheme {
        "postgres" | "postgresql" => Some("postgresql"),
        "mysql" => Some("mysql"),
        "mariadb" => Some("mariadb"),
        "clickhouse" | "clickhouses" => Some("clickhouse"),
        _ => None,
    }
}

/// R2DBC's own URL shape wraps the real driver name in a pooling/failover modifier
/// (`r2dbc:pool:postgresql://...`, `r2dbc:postgresql:failover://...`); find the segment that
/// isn't one of those modifiers.
fn r2dbc_scheme(prefix: &str) -> Option<&str> {
    const MODIFIERS: &[&str] = &["pool", "failover", "loadbalance", "replication"];
    prefix.split(':').find(|segment| {
        !MODIFIERS
            .iter()
            .any(|modifier| segment.eq_ignore_ascii_case(modifier))
    })
}

/// Split a connection URL's authority (`[user[:password]@]host[:port][,host2...][/database]
/// [?params]`, already past the scheme and its `://`) into userinfo and the
/// `//host[:port][,...][/database][?params]` shape [`parse_slash_url`] expects — which, unlike a
/// true JDBC URL, is never embedded with credentials.
fn strip_url_userinfo(
    authority_and_tail: &str,
) -> Result<(String, Option<String>, String), TransferError> {
    let boundary = authority_and_tail
        .find(['/', '?'])
        .unwrap_or(authority_and_tail.len());
    let (authority, tail) = authority_and_tail.split_at(boundary);
    let Some((userinfo, hostports)) = authority.rsplit_once('@') else {
        return Ok((String::new(), None, format!("//{authority_and_tail}")));
    };
    let (username, password) = match userinfo.split_once(':') {
        Some((user, password)) => (
            decode_jdbc_component(user)?,
            Some(decode_jdbc_component(password)?),
        ),
        None => (decode_jdbc_component(userinfo)?, None),
    };
    Ok((username, password, format!("//{hostports}{tail}")))
}

/// Parse a pasted database connection URL into exactly one connection, with no tree layout —
/// mirroring a single DataGrip `<data-source>` paste.
fn parse_connection_url(content: &str) -> Result<ParsedConnections, TransferError> {
    let connection = connection_url_to_transfer(connection_url_body(content))?;
    Ok(ParsedConnections {
        connections: vec![connection],
        ..ParsedConnections::default()
    })
}

/// Case-insensitively strips `prefix` (an ASCII literal) from the start of `body`, the way
/// [`looks_like_connection_url`] matches `jdbc:`/`r2dbc:` — so a non-lowercase prefix (e.g.
/// `JDBC:...`, common when copied from Java config/docs) that was detected as pasteable still
/// parses instead of falling through to the generic `scheme://` error.
fn strip_prefix_ignore_ascii_case<'a>(body: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, tail) = body.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

fn connection_url_to_transfer(body: &str) -> Result<TransferConnection, TransferError> {
    let not_recognized = || {
        TransferError::Parse("not a recognized or supported database connection URL".to_string())
    };

    let (scheme, after_scheme) =
        if let Some(after_jdbc) = strip_prefix_ignore_ascii_case(body, "jdbc:") {
            after_jdbc.split_once("://").ok_or_else(not_recognized)?
        } else if let Some(after_r2dbc) = strip_prefix_ignore_ascii_case(body, "r2dbc:") {
            let (prefix, authority) = after_r2dbc.split_once("://").ok_or_else(not_recognized)?;
            let scheme = r2dbc_scheme(prefix).ok_or_else(not_recognized)?;
            (scheme, authority)
        } else {
            body.split_once("://").ok_or_else(not_recognized)?
        };
    let lower_scheme = scheme.to_ascii_lowercase();
    let secure_clickhouse = lower_scheme == "clickhouses";
    let driver = connection_url_driver(&lower_scheme).ok_or_else(not_recognized)?;
    let r2dbc = strip_prefix_ignore_ascii_case(body, "r2dbc:").is_some();
    let syntax = match driver {
        "postgresql" if !r2dbc && strip_prefix_ignore_ascii_case(body, "jdbc:").is_none() => {
            SlashUrlSyntax::PostgresUri
        }
        "postgresql" => SlashUrlSyntax::PostgresJdbc,
        _ => SlashUrlSyntax::Other,
    };

    let (mut username, mut password, rest) = strip_url_userinfo(after_scheme)?;
    let parsed = parse_slash_url(&rest, syntax)?;
    let mut params = parsed.params;
    if driver == "postgresql" && params.contains_key("hostaddr") {
        return Err(TransferError::UnsupportedPostgresHostaddr);
    }
    if driver == "postgresql"
        && r2dbc
        && let Some(mode) = params.get_mut("sslmode")
    {
        *mode = mode.replace('_', "-");
    }

    let mut host = parsed.host;
    if let Some(literal) = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
    {
        host = literal.to_owned();
    }
    if username.is_empty() {
        username = params.get("user").cloned().unwrap_or_default();
    }
    if password.is_none() {
        password = params.get("password").cloned();
    }
    let database = parsed
        .database
        .or_else(|| (driver == "postgresql" && !username.is_empty()).then(|| username.clone()));

    let mut settings = ConnectionOptions::default();
    settings.tls.mode = match driver {
        "postgresql" => jdbc_postgres_tls_mode(&params)?,
        "mysql" => jdbc_mysql_tls_mode(&params)?,
        "mariadb" => {
            if params.contains_key("sslmode")
                || params.contains_key("usessl")
                || params.contains_key("ssl")
            {
                jdbc_mariadb_tls_mode(&params, None)?
            } else {
                // No TLS hint at all: default to opportunistic TLS like a bare MySQL DSN,
                // not `jdbc_mariadb_tls_mode`'s own no-version default (verified TLS, chosen
                // for DataGrip imports of an already-connected Connector/J 4.0+ driver).
                TlsMode::Preferred
            }
        }
        "clickhouse"
            if secure_clickhouse
                || truthy_param(params.get("ssl").or_else(|| params.get("secure"))) =>
        {
            TlsMode::VerifyIdentity
        }
        _ => TlsMode::Disabled,
    };
    if let Some(ca) = params.get("sslrootcert") {
        settings.tls.ca = ca.clone();
        // libpq verifies the CA in require mode when its root CA file exists. Keep that
        // verification enabled for an explicit CA path, even if it is unavailable at import.
        if syntax == SlashUrlSyntax::PostgresUri
            && settings.tls.mode == TlsMode::Required
            && !ca.trim().is_empty()
        {
            settings.tls.mode = TlsMode::VerifyCa;
        }
    }
    if let Some(cert) = params.get("sslcert") {
        settings.tls.cert = cert.clone();
    }
    if let Some(key) = params.get("sslkey") {
        if driver == "postgresql" {
            validate_postgres_client_key(key)?;
        }
        settings.tls.key = key.clone();
    }
    if let Some(seconds) = params
        .get("connect_timeout")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
    {
        settings.connect_timeout = Some(seconds);
    }

    let name = database
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| host.clone());

    // The engine's registered default port (8123) is for plain HTTP.
    let port = parsed.port.unwrap_or(
        if driver == "clickhouse" && settings.tls.mode == TlsMode::VerifyIdentity {
            8443
        } else {
            0
        },
    );

    Ok(TransferConnection {
        id: None,
        name,
        driver: driver.to_string(),
        host,
        port,
        username,
        database,
        options: BTreeMap::new(),
        settings,
        password,
        color: None,
    })
}

/// Expand known DataGrip path macros using the import's filesystem context. Any `$NAME$` token
/// still left afterward — an IntelliJ macro this importer does not know (`$MODULE_DIR$`,
/// `$APPLICATION_HOME_DIR$`, ...), or `$USER_HOME$` when the home directory could not be
/// resolved — fails the import instead of silently keeping the literal macro text as a bogus
/// path that only breaks later, at connect time.
fn expand_datagrip_macros(
    value: &str,
    project_dir: Option<&Path>,
) -> Result<String, TransferError> {
    let mut expanded = value.to_owned();
    if expanded.contains("$ProjectFileDir$") {
        let project_dir = project_dir.and_then(Path::to_str).ok_or_else(|| {
            TransferError::DataGrip(DataGripIssue::UnresolvedPathMacro(
                "$ProjectFileDir$".to_string(),
            ))
        })?;
        expanded = expanded.replace("$ProjectFileDir$", project_dir);
    }
    if expanded.contains("$USER_HOME$") {
        let home = directories::BaseDirs::new()
            .map(|dirs| dirs.home_dir().display().to_string())
            .ok_or_else(|| {
                TransferError::DataGrip(DataGripIssue::UnresolvedPathMacro(
                    "$USER_HOME$".to_string(),
                ))
            })?;
        expanded = expanded.replace("$USER_HOME$", &home);
    }
    if let Some(unknown) = unresolved_macro(&expanded) {
        return Err(TransferError::DataGrip(DataGripIssue::UnresolvedPathMacro(
            unknown.to_string(),
        )));
    }
    Ok(expanded)
}

/// Finds a `$NAME$` token still left in a DataGrip path after the known macros were expanded.
/// A macro name is a short identifier, so this only flags a `$...$` span that looks like one —
/// a literal `$` elsewhere in the value (a password, an escaped character) does not match. Every
/// span is scanned so a literal `$` earlier in the value cannot hide a later unknown macro.
fn unresolved_macro(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let mut search = 0;
    while let Some(offset) = value[search..].find('$') {
        let start = search + offset;
        let name_start = start + 1;
        let name_len = bytes[name_start..]
            .iter()
            .take(65)
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        if (1..=64).contains(&name_len) && bytes.get(name_start + name_len) == Some(&b'$') {
            return Some(&value[start..=name_start + name_len]);
        }
        search = name_start;
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Normalize a key/type string: lower-case and drop every non-alphanumeric character, so
/// `SSH_Host`, `sshHost` and `ssh host` all collapse to `sshhost`.
fn normalize_key(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

/// The first non-empty value among `keys`, trimmed.
fn pick(values: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = values.get(*key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Interpret a Navicat boolean flag (`1`/`true`/`yes`/`on`/`checked`).
fn truthy(value: Option<&str>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()),
        Some(ref value)
            if matches!(value.as_str(), "1" | "true" | "yes" | "y" | "on" | "checked")
    )
}

/// Read a string field from a JSON object (empty strings become `None`).
fn get_str(object: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// Read a port that may be a JSON number or a numeric string.
fn json_u16(value: &serde_json::Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

/// Accept both a JSON number and a numeric string for `port`.
fn port_from_any<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(json_u16(&value).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConnectionGroup;
    use cbc::cipher::BlockEncryptMut;

    /// Encrypt like Navicat: AES-128-CBC + PKCS7, hex-encoded (upper-case).
    fn encrypt_navicat(password: &str) -> String {
        type Enc = cbc::Encryptor<Aes128>;
        let ciphertext = Enc::new(NAVICAT_KEY.into(), NAVICAT_IV.into())
            .encrypt_padded_vec_mut::<Pkcs7>(password.as_bytes());
        hex::encode_upper(ciphertext)
    }

    #[test]
    fn rustgrid_bundle_round_trips_with_groups_and_protected_password() {
        let groups = vec![
            GroupEntry::Group(ConnectionGroup {
                id: 7,
                name: "Prod".to_string(),
                expanded: true,
                children: vec![
                    GroupEntry::Connection("conn-1".to_string()),
                    GroupEntry::Connection("conn-2".to_string()),
                ],
            }),
            GroupEntry::Connection("conn-3".to_string()),
        ];
        let file = build_rustgrid_file(
            vec![
                TransferConnection {
                    id: Some("conn-1".to_string()),
                    name: "Local MySQL".to_string(),
                    driver: "mysql".to_string(),
                    host: "127.0.0.1".to_string(),
                    port: 3306,
                    username: "root".to_string(),
                    database: Some("app".to_string()),
                    options: BTreeMap::from([("mysql.ssl".to_string(), "x".to_string())]),
                    settings: ConnectionOptions::default(),
                    password: Some("secret".to_string()),
                    color: Some("red".to_string()),
                },
                TransferConnection {
                    id: Some("conn-2".to_string()),
                    name: "B".to_string(),
                    driver: "sqlite".to_string(),
                    host: String::new(),
                    port: 0,
                    username: String::new(),
                    database: Some("/tmp/a.db".to_string()),
                    options: BTreeMap::new(),
                    settings: ConnectionOptions::default(),
                    password: None,
                    color: None,
                },
                TransferConnection {
                    id: Some("conn-3".to_string()),
                    name: "C".to_string(),
                    driver: "postgresql".to_string(),
                    host: "db".to_string(),
                    port: 5432,
                    username: "postgres".to_string(),
                    database: None,
                    options: BTreeMap::new(),
                    settings: ConnectionOptions::default(),
                    password: None,
                    color: None,
                },
            ],
            groups.clone(),
        );
        let text = serialize_rustgrid(&file).unwrap();
        // The password never appears in plaintext, but the rest of the file is readable JSON.
        assert!(!text.contains("secret"), "password must not be plaintext");
        assert!(text.contains("password_protection"));
        assert!(text.contains("\"builtin\""));

        let parsed = parse(&text, SourceFormat::RustGrid).unwrap();
        assert_eq!(parsed.connections, file.connections);
        assert_eq!(parsed.groups, groups);
        assert_eq!(parsed.skipped, 0);
        assert_eq!(parsed.passwords_failed, 0);
    }

    #[test]
    fn rustgrid_without_password_stays_password_free() {
        let file = build_rustgrid_file(
            vec![TransferConnection {
                id: None,
                name: "A".to_string(),
                driver: "postgresql".to_string(),
                host: "db".to_string(),
                port: 5432,
                username: "postgres".to_string(),
                database: None,
                options: BTreeMap::new(),
                settings: ConnectionOptions::default(),
                password: None,
                color: None,
            }],
            Vec::new(),
        );
        let text = serialize_rustgrid(&file).unwrap();
        // With no password there is nothing to protect, so the file is not flagged as protected.
        assert!(text.contains("\"password_protection\": \"none\""));
        let parsed = parse(&text, SourceFormat::RustGrid).unwrap();
        assert_eq!(parsed.connections[0].password, None);
        assert_eq!(parsed.passwords_failed, 0);
    }

    #[test]
    fn rustgrid_reports_a_password_that_cannot_be_decrypted() {
        let text = r#"{"format":"rustgrid-connections","version":1,"password_protection":"builtin","connections":[{"name":"A","driver":"mysql","password":"not-a-valid-token"}]}"#;
        let parsed = parse(text, SourceFormat::RustGrid).unwrap();
        assert_eq!(parsed.connections[0].password, None);
        assert_eq!(parsed.passwords_failed, 1);
    }

    #[test]
    fn rustgrid_rejects_foreign_format() {
        let text = r#"{"format":"other","version":1,"connections":[]}"#;
        assert!(parse(text, SourceFormat::RustGrid).is_err());
    }

    #[test]
    fn navicat_decrypts_password_and_maps_fields() {
        let password = encrypt_navicat("db-secret");
        let text = format!(
            r#"<Connections>
  <Connection ConnType="MYSQL" ConnectionName="prod" Host="10.0.0.1" Port="3307" UserName="root" Password="{password}" Database="app"/>
</Connections>"#
        );
        let parsed = parse(&text, SourceFormat::Navicat).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        let connection = &parsed.connections[0];
        assert_eq!(connection.name, "prod");
        assert_eq!(connection.driver, "mysql");
        assert_eq!(connection.host, "10.0.0.1");
        assert_eq!(connection.port, 3307);
        assert_eq!(connection.username, "root");
        assert_eq!(connection.database, Some("app".to_string()));
        assert_eq!(connection.password, Some("db-secret".to_string()));
    }

    #[test]
    fn navicat_v1_and_v2_match_reference_samples() {
        // Both samples are from `how-does-navicat-encrypt-password` and decode to the same string.
        assert_eq!(
            decrypt_navicat_password("B75D320B6211468D63EB3B67C9E85933").as_deref(),
            Some("This is a test"),
            "Navicat 12+ (AES) sample"
        );
        assert_eq!(
            decrypt_navicat_password("0EA71F51DD37BFB60CCBA219BE3A").as_deref(),
            Some("This is a test"),
            "Navicat 11 (Blowfish) sample"
        );
    }

    #[test]
    fn navicat_v1_password_imports() {
        let text = r#"<Connections>
  <Connection ConnType="MYSQL" ConnectionName="legacy" Host="db" UserName="root" Password="0EA71F51DD37BFB60CCBA219BE3A"/>
</Connections>"#;
        let parsed = parse(text, SourceFormat::Navicat).unwrap();
        assert_eq!(
            parsed.connections[0].password.as_deref(),
            Some("This is a test")
        );
    }

    #[test]
    fn navicat_without_password_and_sqlite_path() {
        let text = r#"<Connections>
  <Connection ConnType="SQLite" Name="local" DatabaseFile="C:\data\demo.db"/>
  <Connection ConnType="POSTGRESQL" Name="pg" Host="db" Port="5432"/>
</Connections>"#;
        let parsed = parse(text, SourceFormat::Navicat).unwrap();
        assert_eq!(parsed.connections.len(), 2);
        assert_eq!(parsed.connections[0].driver, "sqlite");
        assert_eq!(
            parsed.connections[0].database,
            Some("C:\\data\\demo.db".to_string())
        );
        assert!(parsed.connections[0].host.is_empty());
        assert_eq!(parsed.connections[1].password, None);
    }

    #[test]
    fn navicat_skips_unsupported_engines() {
        let text = r#"<Connections>
  <Connection ConnType="MONGODB" Name="mongo" Host="localhost" Port="27017"/>
  <Connection ConnType="ORACLE" Name="ora" Host="db" Port="1521" Database="ORCL"/>
</Connections>"#;
        let parsed = parse(text, SourceFormat::Navicat).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        assert_eq!(parsed.connections[0].driver, "oracle");
        assert_eq!(
            parsed.connections[0].options.get("oracle.connect_type"),
            Some(&"service".to_string())
        );
        assert_eq!(parsed.skipped, 1);
    }

    #[test]
    fn navicat_maps_ssh_tunnel() {
        let ssh_password = encrypt_navicat("ssh-secret");
        let text = format!(
            r#"<Connections>
  <Connection ConnType="MYSQL" Name="t" Host="db" SSH="true" SSH_Host="jump" SSH_Port="2202" SSH_UserName="deploy" SSH_AuthenMethod="PASSWORD" SSH_Password="{ssh_password}"/>
</Connections>"#
        );
        let parsed = parse(&text, SourceFormat::Navicat).unwrap();
        let tunnel = &parsed.connections[0].settings.tunnel;
        assert_eq!(tunnel.len(), 1);
        assert_eq!(tunnel[0].host, "jump");
        assert_eq!(tunnel[0].port, 2202);
        assert_eq!(tunnel[0].username, "deploy");
        assert_eq!(tunnel[0].password, "ssh-secret");
        assert_eq!(tunnel[0].auth, TunnelAuth::Password);
    }

    #[test]
    fn dbx_parses_array_and_config_bundle() {
        let text = r#"{"format":"dbx-config","connections":[
            {"name":"Local","db_type":"mysql","host":"127.0.0.1","port":3306,"username":"root","password":"pw","database":"app","color":"red"},
            {"name":"pg","db_type":"postgres","host":"db","port":"5432","username":"postgres"}
        ]}"#;
        let parsed = parse(text, SourceFormat::Dbx).unwrap();
        assert_eq!(parsed.connections.len(), 2);
        assert_eq!(parsed.connections[0].driver, "mysql");
        assert_eq!(parsed.connections[0].password, Some("pw".to_string()));
        assert_eq!(parsed.connections[0].color, Some("red".to_string()));
        assert_eq!(parsed.connections[1].driver, "postgresql");
        assert_eq!(parsed.connections[1].port, 5432);
    }

    #[test]
    fn dbx_sqlite_and_mariadb_profile() {
        let text = r#"[
            {"name":"db","db_type":"sqlite","host":"/tmp/app.db"},
            {"name":"maria","db_type":"mysql","driver_profile":"mariadb","host":"db","port":3306}
        ]"#;
        let parsed = parse(text, SourceFormat::Dbx).unwrap();
        assert_eq!(
            parsed.connections[0].database,
            Some("/tmp/app.db".to_string())
        );
        assert!(parsed.connections[0].host.is_empty());
        assert_eq!(parsed.connections[1].driver, "mariadb");
    }

    #[test]
    fn dbx_rejects_encrypted_payload() {
        let text = r#"{"format":"dbx-config-encrypted","data":"...."}"#;
        assert!(parse(text, SourceFormat::Dbx).is_err());
    }

    #[test]
    fn datagrip_is_detected_from_clipboard_text() {
        assert!(looks_like_datagrip(
            "#DataSourceSettings#\n#BEGIN#\n<data-source/>\n#END#\n"
        ));
        assert!(!looks_like_datagrip("select 1;"));
        assert!(!looks_like_datagrip(""));
    }

    #[test]
    fn datagrip_parses_postgresql_with_user_in_url() {
        let text = r#"#DataSourceSettings#
#LocalDataSource: maniacs2@os.brn.pw
#BEGIN#
<data-source source="LOCAL" name="maniacs2@os.brn.pw" uuid="83ee89bb-909f-4269-b6cf-12c7c09c0e1b"><database-info product="PostgreSQL" version="17.12 (Ubuntu 17.12-1.pgdg22.04+1)" jdbc-version="4.2" driver-name="PostgreSQL JDBC Driver" driver-version="42.7.3" dbms="POSTGRES" exact-version="17.12" exact-driver-version="42.7"><identifier-quote-string>&quot;</identifier-quote-string></database-info><case-sensitivity plain-identifiers="lower" quoted-identifiers="exact"/><driver-ref>postgresql</driver-ref><synchronize>true</synchronize><configured-by-url>true</configured-by-url><jdbc-driver>org.postgresql.Driver</jdbc-driver><jdbc-url>jdbc:postgresql://os.brn.pw:15432/maniacs2?user=maniacs2_runtime&amp;sslmode=verify-full&amp;sslrootcert=$USER_HOME$/Projects/Personal/psihi/.psihi-postgresql/server-ca.crt&amp;sslcert=$USER_HOME$/Projects/Personal/psihi/.psihi-postgresql/runtime.crt&amp;sslkey=$USER_HOME$/Projects/Personal/psihi/.psihi-postgresql/runtime.pem&amp;connectTimeout=10</jdbc-url><secret-storage>master_key</secret-storage><schema-mapping><introspection-scope><node kind="database" qname="@"><node kind="schema" qname="@"/></node></introspection-scope></schema-mapping><working-dir>$ProjectFileDir$</working-dir></data-source>
#END#
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        assert_eq!(parsed.skipped, 0);
        let connection = &parsed.connections[0];
        assert_eq!(connection.name, "maniacs2@os.brn.pw");
        assert_eq!(connection.driver, "postgresql");
        assert_eq!(connection.host, "os.brn.pw");
        assert_eq!(connection.port, 15432);
        assert_eq!(connection.database, Some("maniacs2".to_string()));
        assert_eq!(connection.username, "maniacs2_runtime");
        assert_eq!(connection.password, None);
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);
        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .display()
            .to_string();
        assert_eq!(
            connection.settings.tls.ca,
            format!("{home}/Projects/Personal/psihi/.psihi-postgresql/server-ca.crt")
        );
    }

    #[test]
    fn datagrip_maps_mysql_driver_despite_mariadb_dbms() {
        // A server identifying itself as "MARIADB" in the handshake is still mapped to "mysql"
        // when the user explicitly loaded the MySQL Connector/J driver class.
        let text = r#"#DataSourceSettings#
#LocalDataSource: berserk@os.brn.pw
#BEGIN#
<data-source source="LOCAL" name="berserk@os.brn.pw" uuid="a4fe4503-0f09-4040-b909-5cfb5a15e191"><database-info product="" version="" jdbc-version="" driver-name="" driver-version="" dbms="MARIADB"/><driver-ref>mysql.8</driver-ref><synchronize>true</synchronize><jdbc-driver>com.mysql.cj.jdbc.Driver</jdbc-driver><jdbc-url>jdbc:mysql://os.brn.pw:3306/berserk</jdbc-url><secret-storage>master_key</secret-storage><user-name>berserk</user-name><schema-mapping/><working-dir>$ProjectFileDir$</working-dir></data-source>
#END#
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "mysql");
        assert_eq!(connection.host, "os.brn.pw");
        assert_eq!(connection.port, 3306);
        assert_eq!(connection.database, Some("berserk".to_string()));
        assert_eq!(connection.username, "berserk");
    }

    #[test]
    fn datagrip_parses_mysql_with_nested_database_info_and_schema_mapping() {
        // `<database-info>` carries its own child elements (not just attributes) and
        // `<schema-mapping>` is non-empty here (unlike the other samples' `<schema-mapping/>`), so
        // this also exercises the "skip an element we don't care about" path for a *Start* event,
        // not just an *Empty* one.
        let text = r#"#DataSourceSettings#
#LocalDataSource: testdb@mysql.example.com
#BEGIN#
<data-source source="LOCAL" name="testdb@mysql.example.com" uuid="cd85a0fb-2670-4a91-bf7d-a0fe79b6be53"><database-info product="MySQL" version="8.0.46-0ubuntu0.22.04.5" jdbc-version="4.2" driver-name="MySQL Connector/J" driver-version="mysql-connector-j-9.7.0 (Revision: 0aade1f13bcc98faf7dda5c02e782481eb291f62)" dbms="MYSQL" exact-version="8.0.46" exact-driver-version="9.7"><extra-name-characters>$</extra-name-characters><identifier-quote-string>`</identifier-quote-string><jdbc-catalog-is-schema>true</jdbc-catalog-is-schema></database-info><case-sensitivity plain-identifiers="lower" quoted-identifiers="lower"/><driver-ref>mysql.8</driver-ref><synchronize>true</synchronize><jdbc-driver>com.mysql.cj.jdbc.Driver</jdbc-driver><jdbc-url>jdbc:mysql://mysql.example.com:3306/testdb</jdbc-url><secret-storage>master_key</secret-storage><user-name>testuser</user-name><schema-mapping><introspection-scope><node kind="schema" qname="@"/></introspection-scope></schema-mapping><working-dir>$ProjectFileDir$</working-dir></data-source>
#END#
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        assert_eq!(parsed.skipped, 0);
        let connection = &parsed.connections[0];
        assert_eq!(connection.name, "testdb@mysql.example.com");
        assert_eq!(connection.driver, "mysql");
        assert_eq!(connection.host, "mysql.example.com");
        assert_eq!(connection.port, 3306);
        assert_eq!(connection.database, Some("testdb".to_string()));
        assert_eq!(connection.username, "testuser");
        // DataGrip never puts the password in this payload (it stays in `<secret-storage>`'s own
        // store), so the importer must never invent one — e.g. "Ex4mple_P4ssw0rd" must stay absent.
        assert_eq!(connection.password, None);
    }

    #[test]
    fn datagrip_maps_mariadb_driver() {
        let text = r#"#DataSourceSettings#
#LocalDataSource: berserk@os.brn.pw
#BEGIN#
<data-source source="LOCAL" name="berserk@os.brn.pw" uuid="a4fe4503-0f09-4040-b909-5cfb5a15e191"><database-info product="" version="" jdbc-version="" driver-name="" driver-version="" dbms="MARIADB"/><driver-ref>mariadb</driver-ref><synchronize>true</synchronize><jdbc-driver>org.mariadb.jdbc.Driver</jdbc-driver><jdbc-url>jdbc:mariadb://os.brn.pw:3306/berserk</jdbc-url><secret-storage>master_key</secret-storage><user-name>berserk</user-name><schema-mapping/><working-dir>$ProjectFileDir$</working-dir></data-source>
#END#
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "mariadb");
        assert_eq!(connection.username, "berserk");
    }

    #[test]
    fn datagrip_parses_sqlserver_and_oracle_and_sqlite() {
        let sqlserver = r#"#DataSourceSettings#
#BEGIN#
<data-source source="LOCAL" name="mssql"><database-info product="Microsoft SQL Server" dbms="MSSQL"/><driver-ref>sqlserver</driver-ref><jdbc-driver>com.microsoft.sqlserver.jdbc.SQLServerDriver</jdbc-driver><jdbc-url>jdbc:sqlserver://db.example.com:1433;databaseName=app;encrypt=true;user=sa</jdbc-url><secret-storage>master_key</secret-storage></data-source>
#END#
"#;
        let parsed = parse(sqlserver, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "sqlserver");
        assert_eq!(connection.host, "db.example.com");
        assert_eq!(connection.port, 1433);
        assert_eq!(connection.database, Some("app".to_string()));
        assert_eq!(connection.username, "sa");
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);

        let oracle = r#"#DataSourceSettings#
#BEGIN#
<data-source source="LOCAL" name="ora"><database-info product="Oracle" dbms="ORACLE"/><driver-ref>oracle.thin</driver-ref><jdbc-url>jdbc:oracle:thin:@//ora.example.com:1521/ORCLPDB1</jdbc-url><user-name>system</user-name><secret-storage>master_key</secret-storage></data-source>
#END#

#DataSourceSettings#
#BEGIN#
<data-source source="LOCAL" name="ora-sid"><database-info product="Oracle" dbms="ORACLE"/><driver-ref>oracle.thin</driver-ref><jdbc-url>jdbc:oracle:thin:@ora.example.com:1521:ORCL</jdbc-url><user-name>system</user-name><secret-storage>master_key</secret-storage></data-source>
#END#
"#;
        let parsed = parse(oracle, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 2);
        assert_eq!(parsed.connections[0].driver, "oracle");
        assert_eq!(parsed.connections[0].host, "ora.example.com");
        assert_eq!(parsed.connections[0].port, 1521);
        assert_eq!(parsed.connections[0].database, Some("ORCLPDB1".to_string()));
        assert_eq!(
            parsed.connections[0].options.get("oracle.connect_type"),
            Some(&"service".to_string())
        );
        assert_eq!(parsed.connections[1].database, Some("ORCL".to_string()));
        assert_eq!(
            parsed.connections[1].options.get("oracle.connect_type"),
            Some(&"sid".to_string())
        );

        let sqlite = r#"#DataSourceSettings#
#BEGIN#
<data-source source="LOCAL" name="local-db"><database-info product="SQLite" dbms="SQLITE"/><driver-ref>sqlite.xerial</driver-ref><jdbc-url>jdbc:sqlite:/tmp/demo.db</jdbc-url><secret-storage>master_key</secret-storage></data-source>
#END#
"#;
        let parsed = parse(sqlite, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "sqlite");
        assert_eq!(connection.database, Some("/tmp/demo.db".to_string()));
        assert!(connection.host.is_empty());
    }

    #[test]
    fn datagrip_parses_jtds_sqlserver_urls() {
        // jTDS's own canonical shape puts the database in a path segment:
        // `jdbc:jtds:sqlserver://<server>[:<port>][/<database>][;<property>=<value>...]`
        // (jTDS FAQ, mirrored at https://sources.debian.org/src/libjtds-java/1.3.1+dfsg-1/html/faq.html;
        // RazorSQL's reference gives `jdbc:jtds:sqlserver://127.0.0.1:1433/test` as a worked example:
        // https://razorsql.com/docs/help_sqlserver.html). Some tools instead document the MS driver's
        // own `;databaseName=` property on a jTDS URL (Atlassian's jTDS-to-MS-driver migration guide:
        // https://confluence.atlassian.com/display/STASH/Transitioning+from+jTDS+to+Microsoft's+JDBC+driver),
        // so both shapes must parse.
        for (jdbc_url, host, port, database) in [
            (
                "jdbc:jtds:sqlserver://127.0.0.1:1433/test",
                "127.0.0.1",
                1433,
                "test",
            ),
            (
                "jdbc:jtds:sqlserver://localhost:1433;databaseName=stash",
                "localhost",
                1433,
                "stash",
            ),
        ] {
            let xml = format!(
                r#"<data-source source="LOCAL" name="jtds"><database-info product="Microsoft SQL Server" dbms="MSSQL"/><driver-ref>sqlserver.jtds</driver-ref><jdbc-driver>net.sourceforge.jtds.jdbc.Driver</jdbc-driver><jdbc-url>{jdbc_url}</jdbc-url><user-name>sa</user-name><secret-storage>master_key</secret-storage></data-source>"#
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.driver, "sqlserver", "{jdbc_url}");
            assert_eq!(connection.host, host, "{jdbc_url}");
            assert_eq!(connection.port, port, "{jdbc_url}");
            assert_eq!(
                connection.database,
                Some(database.to_string()),
                "{jdbc_url}"
            );
            assert_eq!(connection.username, "sa", "{jdbc_url}");
        }
    }

    #[test]
    fn datagrip_preserves_jdbc_tls_modes() {
        for (url, expected) in [
            (
                "sqlserver://db;encrypt=true;trustServerCertificate=false",
                TlsMode::VerifyIdentity,
            ),
            (
                "sqlserver://db;encrypt=true;trustServerCertificate=true",
                TlsMode::Required,
            ),
            (
                "mysql://db/app?sslMode=VERIFY_IDENTITY&amp;useSSL=false",
                TlsMode::VerifyIdentity,
            ),
            ("mysql://db/app?sslMode=VERIFY_CA", TlsMode::VerifyCa),
            ("mysql://db/app?sslMode=REQUIRED", TlsMode::Required),
            ("mysql://db/app?sslMode=PREFERRED", TlsMode::Preferred),
            (
                "mysql://db/app?sslMode=DISABLED&amp;useSSL=true",
                TlsMode::Disabled,
            ),
            ("mysql://db/app?useSSL=true", TlsMode::Preferred),
            ("mysql://db/app", TlsMode::Preferred),
            ("mysql://db/app?useSSL=false", TlsMode::Disabled),
            ("mysql://db/app?requireSSL=true", TlsMode::Required),
            (
                "mariadb://db/app?sslMode=verify-full",
                TlsMode::VerifyIdentity,
            ),
            (
                "mariadb://db/app?useSsl=true&amp;trustServerCertificate=false",
                TlsMode::VerifyIdentity,
            ),
            (
                "mariadb://db/app?useSsl=true&amp;disableSslHostnameVerification=true",
                TlsMode::VerifyCa,
            ),
            (
                "mariadb://db/app?useSsl=true&amp;trustServerCertificate=true",
                TlsMode::Required,
            ),
            (
                "mariadb://db/app?useSsl=false&amp;trustServerCertificate=true",
                TlsMode::Disabled,
            ),
            ("postgresql://db/app?ssl=true", TlsMode::VerifyIdentity),
            ("postgresql://db/app?ssl", TlsMode::VerifyIdentity),
            ("postgresql://db/app", TlsMode::Preferred),
            ("postgresql://db/app?ssl=false", TlsMode::Preferred),
            (
                "postgresql://db/app?ssl=true&amp;sslmode=disable",
                TlsMode::Disabled,
            ),
        ] {
            let xml = format!("<data-source><jdbc-url>jdbc:{url}</jdbc-url></data-source>");
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert_eq!(parsed.connections[0].settings.tls.mode, expected, "{url}");
        }
    }

    #[test]
    fn datagrip_preserves_sqlserver_jdbc_encryption_defaults_and_overrides() {
        for (metadata, properties, expected) in [
            ("", "", TlsMode::VerifyIdentity),
            (
                r#"<database-info driver-version="10.2.0.0"/>"#,
                "",
                TlsMode::VerifyIdentity,
            ),
            (
                r#"<database-info exact-driver-version="9.4"> <identifier-quote-string>&quot;</identifier-quote-string> </database-info>"#,
                "",
                TlsMode::Disabled,
            ),
            ("", ";encrypt=false", TlsMode::Disabled),
            ("", ";trustServerCertificate=true", TlsMode::Required),
        ] {
            let xml = format!(
                "<data-source>{metadata}<jdbc-url>jdbc:sqlserver://db{properties}</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert_eq!(parsed.connections[0].settings.tls.mode, expected, "{xml}");
        }
    }

    #[test]
    fn datagrip_decodes_brace_quoted_sqlserver_jdbc_properties() {
        let xml = r#"<data-source>
            <jdbc-url>jdbc:sqlserver://db;databaseName={Sales;Archive}}2026};user={ reporting };encrypt={true};trustServerCertificate=false</jdbc-url>
        </data-source>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.database.as_deref(), Some("Sales;Archive}2026"));
        assert_eq!(connection.username, " reporting ");
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);

        let unclosed = r#"<data-source><jdbc-url>jdbc:sqlserver://db;databaseName={Sales;Archive;encrypt=false</jdbc-url></data-source>"#;
        let parsed = parse(unclosed, SourceFormat::DataGrip).unwrap();
        assert!(parsed.connections.is_empty());
        assert!(parsed.source_errors[0].to_string().contains("brace-quoted"));
    }

    #[test]
    fn datagrip_preserves_sqlserver_endpoint_and_database_properties() {
        let properties = r#"<jdbc-additional-properties>
            <property name="portNumber" value="1443"/>
            <property name="database" value="development"/>
        </jdbc-additional-properties>"#;
        for (url, host, port, database) in [
            (
                "db;portNumber=1444;database=reporting",
                "db",
                1444,
                "reporting",
            ),
            (
                "db;port=1445;databaseName=reporting",
                "db",
                1445,
                "reporting",
            ),
            ("db:1446", "db", 1446, "development"),
            ("db:1446;portNumber=1445", "db", 1445, "development"),
            (";serverName=db", "db", 1443, "development"),
        ] {
            let xml = format!(
                "<data-source><jdbc-url>jdbc:sqlserver://{url}</jdbc-url>{properties}</data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.host, host, "{url}");
            assert_eq!(connection.port, port, "{url}");
            assert_eq!(connection.database.as_deref(), Some(database), "{url}");
        }
    }

    #[test]
    fn datagrip_preserves_mariadb_connector_version_tls_defaults() {
        for (metadata, query, expected) in [
            (
                r#"<database-info driver-version="3.5.11"/>"#,
                "",
                TlsMode::Disabled,
            ),
            (
                r#"<database-info driver-version="4.0.0"/>"#,
                "",
                TlsMode::VerifyIdentity,
            ),
            ("", "", TlsMode::VerifyIdentity),
            (
                r#"<database-info driver-version="4.0.0"/>"#,
                "?sslMode=disable",
                TlsMode::Disabled,
            ),
            ("", "?useSSL=false", TlsMode::Disabled),
            ("", "?sslMode=true", TlsMode::VerifyIdentity),
        ] {
            let xml = format!(
                "<data-source>{metadata}<jdbc-url>jdbc:mariadb://db/app{query}</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert_eq!(parsed.connections[0].settings.tls.mode, expected, "{xml}");
        }
    }

    #[test]
    fn datagrip_reports_mariadb_allow_without_downgrading_verification() {
        let xml =
            "<data-source><jdbc-url>jdbc:mariadb://db/app?sslMode=allow</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert!(parsed.connections.is_empty());
        assert_eq!(parsed.skipped, 1);
        assert!(
            parsed.source_errors[0]
                .to_string()
                .contains("sslMode=allow")
        );
    }

    #[test]
    fn datagrip_reports_unsupported_sqlserver_strict_encryption() {
        let xml = r#"<data-source name="reporting"><jdbc-url>jdbc:sqlserver://db;encrypt=strict;trustServerCertificate=true</jdbc-url></data-source>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.skipped, 1);
        let error = parsed.source_errors[0].to_string();
        assert!(error.contains("reporting"));
        assert!(error.contains("encrypt=strict"));
    }

    #[test]
    fn datagrip_maps_postgresql_short_urls_to_the_local_database() {
        let xml = "<data-source><jdbc-url>jdbc:postgresql:sales%20ops?user=reader&amp;sslmode=require</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.host, "localhost");
        assert_eq!(connection.database.as_deref(), Some("sales ops"));
        assert_eq!(connection.username, "reader");
        assert_eq!(connection.settings.tls.mode, TlsMode::Required);
    }

    #[test]
    fn datagrip_preserves_clickhouse_http_transport() {
        for (authority, port, mode) in [
            ("https://db:9443", 9443, TlsMode::VerifyIdentity),
            ("https://db", 8443, TlsMode::VerifyIdentity),
            ("http://db:8123", 8123, TlsMode::Disabled),
            ("//db:8123", 8123, TlsMode::Disabled),
        ] {
            let xml = format!(
                "<data-source><jdbc-url>jdbc:clickhouse:{authority}/analytics</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.host, "db");
            assert_eq!(connection.port, port);
            assert_eq!(connection.database.as_deref(), Some("analytics"));
            assert_eq!(connection.settings.tls.mode, mode);
        }
    }

    #[test]
    fn datagrip_parses_clickhouse_https_ipv6_with_an_escaped_database() {
        let xml = r#"<data-source name="warehouse">
            <jdbc-url>jdbc:clickhouse:HTTPS://[2001:db8::42]:9443/%E5%88%86%E6%9E%90%2Bops?user=reader%2Bcloud&amp;ssl=false&amp;sslrootcert=/certs/cloud%20root.pem</jdbc-url>
            <user-name>warehouse_reader</user-name>
        </data-source>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "clickhouse");
        assert_eq!(connection.host, "[2001:db8::42]");
        assert_eq!(connection.port, 9443);
        assert_eq!(connection.database.as_deref(), Some("分析+ops"));
        assert_eq!(connection.username, "warehouse_reader");
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);
        assert_eq!(connection.settings.tls.ca, "/certs/cloud root.pem");
    }

    #[test]
    fn datagrip_maps_clickhouse_ssl_query_with_no_database() {
        for (url, host, port, mode) in [
            (
                "//db.example?ssl=true",
                "db.example",
                8443,
                TlsMode::VerifyIdentity,
            ),
            (
                "//db.example:9443/?ssl=true",
                "db.example",
                9443,
                TlsMode::VerifyIdentity,
            ),
            (
                "http://db.example/?ssl=false",
                "db.example",
                0,
                TlsMode::Disabled,
            ),
        ] {
            let xml =
                format!("<data-source><jdbc-url>jdbc:clickhouse:{url}</jdbc-url></data-source>");
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.host, host, "{url}");
            assert_eq!(connection.port, port, "{url}");
            assert_eq!(connection.database, None, "{url}");
            assert_eq!(connection.settings.tls.mode, mode, "{url}");
        }
    }

    #[test]
    fn datagrip_uses_the_first_postgresql_failover_host() {
        let xml = "<data-source><jdbc-url>jdbc:postgresql://[2001:db8::15]:5544,replica.example:5432/ops%2520archive?ssl=&amp;user=ops+reader</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.host, "2001:db8::15");
        assert_eq!(connection.port, 5544);
        assert_eq!(connection.database.as_deref(), Some("ops%20archive"));
        assert_eq!(connection.username, "ops reader");
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);
    }

    #[test]
    fn datagrip_parses_oracle_short_service_and_sqlite_windows_path() {
        let xml = r#"<project>
            <data-source><jdbc-url>jdbc:oracle:thin:@[2001:db8::9]:1522/REPORTS</jdbc-url></data-source>
            <data-source><jdbc-url>jdbc:sqlite:file:C:\Data Files\local.db</jdbc-url></data-source>
        </project>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 2);
        assert_eq!(parsed.skipped, 0);
        let oracle = &parsed.connections[0];
        assert_eq!(oracle.driver, "oracle");
        assert_eq!(oracle.host, "[2001:db8::9]");
        assert_eq!(oracle.port, 1522);
        assert_eq!(oracle.database.as_deref(), Some("REPORTS"));
        assert_eq!(oracle.options["oracle.connect_type"], "service");
        let sqlite = &parsed.connections[1];
        assert_eq!(sqlite.driver, "sqlite");
        assert!(sqlite.host.is_empty());
        assert_eq!(sqlite.database.as_deref(), Some(r"C:\Data Files\local.db"));
    }

    #[test]
    fn datagrip_rejects_invalid_url_encoding_or_unknown_tls_modes() {
        for (url, message) in [
            ("clickhouse:https://db/%FF", "invalid UTF-8"),
            ("postgresql://db/app?sslrootcert=%FF", "invalid UTF-8"),
            (
                "postgresql://db/app?sslmode=verify_identity",
                "unknown PostgreSQL JDBC sslmode",
            ),
            (
                "mysql://db/app?sslMode=verify-full&amp;useSSL=false",
                "unknown MySQL JDBC sslMode",
            ),
        ] {
            let xml = format!("<data-source><jdbc-url>jdbc:{url}</jdbc-url></data-source>");
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert_eq!(parsed.skipped, 1);
            let error = parsed.source_errors[0].to_string();
            assert!(error.contains(message), "{url}: {error}");
        }
    }

    #[test]
    fn datagrip_decodes_jdbc_components_after_splitting() {
        let xml = "<data-source><jdbc-url>jdbc:postgresql://db/sales%20ops%2F2026%3Fcurrent?user=alice%2Bops&amp;sslrootcert=/certs/ca%20%26%20root%3Dprod.pem&amp;sslkey=/certs/client%20key.pem</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(
            connection.database.as_deref(),
            Some("sales ops/2026?current")
        );
        assert_eq!(connection.username, "alice+ops");
        assert_eq!(connection.settings.tls.ca, "/certs/ca & root=prod.pem");
        assert_eq!(connection.settings.tls.key, "/certs/client key.pem");
    }

    #[test]
    fn datagrip_form_decodes_postgresql_urls_but_not_xml_properties() {
        let xml = r#"<data-source>
            <jdbc-url>jdbc:postgresql://db/sales+ops%2B2026?sslmode=verify-full&amp;sslrootcert=/certs/db+staging/server-ca.pem&amp;sslcert=/certs/db%2Bstaging/client-cert.pem</jdbc-url>
            <jdbc-additional-properties><property name="sslkey" value="/certs/db+staging/client-key.pem"/></jdbc-additional-properties>
        </data-source>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.database.as_deref(), Some("sales ops+2026"));
        assert_eq!(
            connection.settings.tls.ca,
            "/certs/db staging/server-ca.pem"
        );
        assert_eq!(
            connection.settings.tls.cert,
            "/certs/db+staging/client-cert.pem"
        );
        assert_eq!(
            connection.settings.tls.key,
            "/certs/db+staging/client-key.pem"
        );
    }

    #[test]
    fn datagrip_reports_postgresql_keys_that_need_pem_replacement() {
        let xml = r#"<data-source name="reporting"><jdbc-url>jdbc:postgresql://db/app?ssl=true&amp;sslkey=/certs/client%2EPK8</jdbc-url></data-source>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.skipped, 1);
        let error = parsed.source_errors[0].to_string();
        assert!(error.contains("reporting"));
        assert!(error.contains("PEM client key"));
    }

    #[test]
    fn datagrip_rejects_incomplete_or_mismatched_sources() {
        let source = "<data-source><jdbc-url>jdbc:postgresql://db/app</jdbc-url>";
        for tail in [
            "",
            "<ignored>",
            "<ignored></wrong></data-source>",
            "</wrong>",
        ] {
            assert!(parse(&format!("{source}{tail}"), SourceFormat::DataGrip).is_err());
        }
    }

    #[test]
    fn datagrip_invalid_xml_is_structured_without_parser_text() {
        // A mismatched close tag fails as `InvalidXml` with no free-form English payload for the UI.
        let err = parse(
            r#"<data-source name="pg"><jdbc-url>jdbc:postgresql://db/app</jdbc-url></data-source></extra>"#,
            SourceFormat::DataGrip,
        )
        .unwrap_err();
        match err {
            TransferError::DataGrip(DataGripIssue::InvalidXml) => {}
            other => panic!("expected InvalidXml, got {other:?}"),
        }
        assert_eq!(err.to_string(), "invalid XML");
    }

    #[test]
    fn datagrip_skips_data_source_with_no_jdbc_url() {
        let text = r#"#DataSourceSettings#
#BEGIN#
<data-source source="LOCAL" name="empty"/>
#END#
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 0);
        assert_eq!(parsed.skipped, 1);
    }

    #[test]
    fn datagrip_imports_valid_sources_and_reports_conversion_errors() {
        let xml = r#"<project><component>
            <data-source name="strict"><jdbc-url>jdbc:sqlserver://db;encrypt=strict</jdbc-url></data-source>
            <data-source name="app">
                <jdbc-url>jdbc:postgresql://[::1]:5432/?user=app</jdbc-url>
                <jdbc-additional-properties>
                    <property name="sslmode" value="verify-full"/>
                    <property name="sslrootcert" value="/certs/my&amp;ca.pem"/>
                </jdbc-additional-properties>
            </data-source>
            <data-source name="pkcs12"><jdbc-url>jdbc:postgresql://db/app?sslkey=/certs/client.p12</jdbc-url></data-source>
        </component></project>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.skipped, 2);
        assert_eq!(parsed.source_errors.len(), 2);
        assert!(parsed.source_errors[0].to_string().contains("strict"));
        assert!(parsed.source_errors[1].to_string().contains("pkcs12"));
        assert_eq!(parsed.connections.len(), 1);
        let profile = &parsed.connections[0];
        assert_eq!(profile.host, "::1");
        assert_eq!(profile.port, 5432);
        assert_eq!(profile.database.as_deref(), Some("app"));
        assert_eq!(profile.settings.tls.mode, TlsMode::VerifyIdentity);
        assert_eq!(profile.settings.tls.ca, "/certs/my&ca.pem");

        for malformed in [
            xml.trim_end_matches("</project>").to_owned(),
            format!("{xml}</extra>"),
        ] {
            assert!(parse(&malformed, SourceFormat::DataGrip).is_err());
        }
    }

    #[test]
    fn datagrip_imports_jtds_require_and_reports_unsupported_ssl_modes() {
        for (property, supported) in [
            ("require", true),
            ("request", false),
            ("authenticate", false),
            ("unknown", false),
        ] {
            let xml = format!(
                r#"<data-source name="jtds"><jdbc-url>jdbc:jtds:sqlserver://db/app;ssl={property}</jdbc-url></data-source>"#
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            if supported {
                assert_eq!(parsed.connections[0].settings.tls.mode, TlsMode::Required);
                assert!(parsed.source_errors.is_empty());
            } else {
                assert!(parsed.connections.is_empty());
                assert_eq!(parsed.skipped, 1);
                assert!(parsed.source_errors[0].to_string().contains("jtds"));
            }
        }
    }

    #[test]
    fn datagrip_imports_mysql_ipv6_and_oracle_tns_aliases() {
        let xml = r#"<project>
            <data-source><jdbc-url>jdbc:mysql://[::1]/app</jdbc-url></data-source>
            <data-source><jdbc-url>jdbc:oracle:thin:@MY_ALIAS</jdbc-url></data-source>
        </project>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections[0].host, "::1");
        let oracle = &parsed.connections[1];
        assert!(oracle.host.is_empty());
        assert!(oracle.database.is_none());
        assert_eq!(oracle.options["oracle.connect_type"], "tns");
        assert_eq!(oracle.options["oracle.tns_alias"], "MY_ALIAS");
    }

    #[test]
    fn datagrip_preserves_oracle_tcps_transport() {
        for target in ["tcps://db:1522/app", "TCPS:db:1522/app"] {
            let xml = format!(
                "<data-source><jdbc-url>jdbc:oracle:thin:@{target}</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert!(connection.host.is_empty());
            assert!(connection.database.is_none());
            assert_eq!(connection.options["oracle.connect_type"], "connect_string");
            assert_eq!(
                connection.options["oracle.connect_string"],
                "tcps://db:1522/app"
            );
        }

        let xml = "<data-source><jdbc-url>jdbc:oracle:thin:@tcps://db:1522/app?wallet_location=/wallet</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert!(parsed.connections.is_empty());
        assert!(
            parsed.source_errors[0]
                .to_string()
                .contains("TCPS URL parameters")
        );
    }

    #[test]
    fn datagrip_preserves_explicit_oracle_tcp_transport() {
        for target in ["tcp://db:1522/app", "TCP:db:1522/app"] {
            let xml = format!(
                "<data-source><jdbc-url>jdbc:oracle:thin:@{target}</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.options["oracle.connect_type"], "connect_string");
            assert_eq!(
                connection.options["oracle.connect_string"],
                "tcp://db:1522/app"
            );
        }
    }

    #[test]
    fn datagrip_rejects_an_unknown_path_macro() {
        for url in [
            "jdbc:sqlite:$MODULE_DIR$/data/app.db",
            "jdbc:sqlite:/data/$price/$MODULE_DIR$/app.db",
        ] {
            let xml = format!("<data-source><jdbc-url>{url}</jdbc-url></data-source>");
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert!(parsed.connections.is_empty(), "{url}");
            assert!(
                parsed.source_errors[0].to_string().contains("$MODULE_DIR$"),
                "{url}"
            );
        }
    }

    #[test]
    fn datagrip_ignores_a_literal_dollar_without_a_macro() {
        let xml = "<data-source><jdbc-url>jdbc:sqlite:/data/cost$/app.db</jdbc-url></data-source>";
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        assert_eq!(
            parsed.connections[0].database.as_deref(),
            Some("/data/cost$/app.db")
        );
    }

    #[test]
    fn datagrip_requires_project_context_to_resolve_sqlite_macro() {
        let xml = "<data-source><jdbc-url>jdbc:sqlite:$ProjectFileDir$/data/app.db</jdbc-url></data-source>";
        let cwd = std::env::current_dir().unwrap();
        let project = cwd.join("example");
        let path = project.join(".idea").join("dataSources.xml");

        let file = parse_file(xml, SourceFormat::DataGrip, &path).unwrap();
        let clipboard = parse(xml, SourceFormat::DataGrip).unwrap();
        let database = file.connections[0].database.as_deref().unwrap();
        assert_eq!(Path::new(database), project.join("data/app.db"));
        assert!(clipboard.connections.is_empty());
        assert!(
            clipboard.source_errors[0]
                .to_string()
                .contains("$ProjectFileDir$")
        );

        // A copy of dataSources.xml outside a project's `.idea` directory must not guess its
        // grandparent as the project root: the macro stays unresolved instead.
        for outside in [
            project.join("dataSources.xml"),
            project.join("config").join("dataSources.xml"),
        ] {
            let parsed = parse_file(xml, SourceFormat::DataGrip, &outside).unwrap();
            assert!(parsed.connections.is_empty());
            assert_eq!(parsed.skipped, 1);
            assert!(
                parsed.source_errors[0]
                    .to_string()
                    .contains("$ProjectFileDir$")
            );
        }
    }

    #[test]
    fn datagrip_preserves_sqlite_file_uri_paths_and_read_only_mode() {
        let xml = r#"<project>
            <data-source><jdbc-url>jdbc:sqlite:file://localhost/data/sales%20ops%3F+2026.db?mode=ro</jdbc-url></data-source>
            <data-source><jdbc-url>jdbc:sqlite:file:/data/main.db?mode=rw</jdbc-url></data-source>
            <data-source><jdbc-url>jdbc:sqlite:/data/literal%20name.db</jdbc-url></data-source>
        </project>"#;
        let parsed = parse(xml, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.skipped, 0);
        for (connection, (filename, read_only)) in parsed.connections.iter().zip([
            ("/data/sales ops?+2026.db", true),
            ("/data/main.db", false),
            ("/data/literal%20name.db", false),
        ]) {
            assert_eq!(connection.database.as_deref(), Some(filename));
            assert_eq!(connection.settings.read_only, read_only);
        }
        assert_eq!(parsed.connections.len(), 3);
    }

    #[test]
    fn datagrip_preserves_oracle_connect_descriptor() {
        let descriptor = "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=db)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=app)))";
        let xml = format!(
            "<data-source><jdbc-url>jdbc:oracle:thin:@{descriptor}</jdbc-url></data-source>"
        );
        let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.options["oracle.connect_type"], "connect_string");
        assert_eq!(connection.options["oracle.connect_string"], descriptor);
        assert!(connection.host.is_empty());
        assert!(connection.database.is_none());
    }

    #[test]
    fn datagrip_preserves_sqlserver_instance_with_explicit_port() {
        for target in [
            "db:1544;instanceName=REPORTING",
            "db;instanceName=REPORTING;portNumber=1544",
            r"db\REPORTING:1544",
        ] {
            let xml = format!(
                "<data-source><jdbc-url>jdbc:sqlserver://{target}</jdbc-url></data-source>"
            );
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert_eq!(parsed.connections[0].host, r"db\REPORTING");
            assert_eq!(parsed.connections[0].port, 1544);
        }
    }

    #[test]
    fn datagrip_reports_unsupported_jdbc_settings() {
        for (url, diagnostic) in [
            (
                "sqlite:file:/data/app.db?mode=memory",
                "mode=ro and mode=rw",
            ),
            ("sqlite:file:/data/app.db?mode=rwc", "mode=ro and mode=rw"),
            ("sqlite::memory:", "valid on-disk SQLite filename"),
            ("sqlite:", "valid on-disk SQLite filename"),
            ("sqlserver://db;instanceName=REPORTING", "explicit TCP port"),
            (r"sqlserver://db\REPORTING", "explicit TCP port"),
            ("postgresql://db/app?sslmode=allow", "sslmode=allow"),
            (
                "mariadb://db/app?useSsl=true&amp;serverSslCert=custom.pem",
                "certificate trust",
            ),
        ] {
            let xml = format!("<data-source><jdbc-url>jdbc:{url}</jdbc-url></data-source>");
            let parsed = parse(&xml, SourceFormat::DataGrip).unwrap();
            assert!(parsed.connections.is_empty(), "{url}");
            assert_eq!(parsed.skipped, 1, "{url}");
            assert!(
                parsed.source_errors[0].to_string().contains(diagnostic),
                "{url}"
            );
        }
    }

    #[test]
    fn datagrip_rejects_text_with_no_data_source() {
        assert!(parse("not xml at all", SourceFormat::DataGrip).is_err());
    }

    #[test]
    fn datagrip_parses_an_idea_data_sources_xml_file() {
        // A project's `.idea/dataSources.xml`: no `#DataSourceSettings#`/`#BEGIN#`/`#END#`
        // clipboard markers, wrapped in `<project><component>` instead, no `<database-info>`
        // (IntelliJ never connected, so it has no server metadata) and an unrelated
        // `<jdbc-additional-properties>` entry this importer ignores. The same
        // `SourceFormat::DataGrip` parser handles both shapes.
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="DataSourceManagerImpl" format="xml" multifile-model="true">
    <data-source source="LOCAL" name="appdb@localhost" uuid="8c922e93-7887-4b8d-8452-8092c949fc23">
      <driver-ref>postgresql</driver-ref>
      <synchronize>true</synchronize>
      <configured-by-url>true</configured-by-url>
      <jdbc-driver>org.postgresql.Driver</jdbc-driver>
      <jdbc-url>jdbc:postgresql://localhost:61247/appdb</jdbc-url>
      <jdbc-additional-properties>
        <property name="com.intellij.clouds.kubernetes.db.enabled" value="false" />
      </jdbc-additional-properties>
      <working-dir>$ProjectFileDir$</working-dir>
    </data-source>
    <data-source source="LOCAL" name="otherdb@localhost" uuid="3aa8020d-4cdc-4ed3-b318-b34ec98d9ceb">
      <driver-ref>postgresql</driver-ref>
      <synchronize>true</synchronize>
      <configured-by-url>true</configured-by-url>
      <jdbc-driver>org.postgresql.Driver</jdbc-driver>
      <jdbc-url>jdbc:postgresql://localhost:61247/otherdb</jdbc-url>
      <jdbc-additional-properties>
        <property name="com.intellij.clouds.kubernetes.db.enabled" value="false" />
      </jdbc-additional-properties>
      <working-dir>$ProjectFileDir$</working-dir>
    </data-source>
  </component>
</project>
"#;
        let parsed = parse(text, SourceFormat::DataGrip).unwrap();
        assert_eq!(parsed.skipped, 0);
        assert_eq!(parsed.connections.len(), 2);
        assert_eq!(parsed.connections[0].name, "appdb@localhost");
        assert_eq!(parsed.connections[0].driver, "postgresql");
        assert_eq!(parsed.connections[0].host, "localhost");
        assert_eq!(parsed.connections[0].port, 61247);
        assert_eq!(parsed.connections[0].database, Some("appdb".to_string()));
        assert_eq!(parsed.connections[1].name, "otherdb@localhost");
        assert_eq!(parsed.connections[1].database, Some("otherdb".to_string()));
    }

    #[test]
    fn connection_url_is_detected_in_jdbc_r2dbc_and_dsn_forms() {
        assert!(looks_like_connection_url("jdbc:postgresql://host:5432/db"));
        assert!(looks_like_connection_url(
            "r2dbc:postgresql:failover://host1,host2/db"
        ));
        assert!(looks_like_connection_url("postgresql://host/db"));
        assert!(looks_like_connection_url(
            r#"DATABASE_URL="postgresql://host/db""#
        ));
        assert!(looks_like_connection_url(
            "export DATABASE_URL=postgresql://host/db"
        ));
        assert!(!looks_like_connection_url("select 1;"));
        assert!(!looks_like_connection_url(""));
        assert!(!looks_like_connection_url(
            "#DataSourceSettings#\n#BEGIN#\n<data-source/>\n#END#\n"
        ));
    }

    #[test]
    fn connection_url_parses_a_database_url_env_line_with_tls_and_timeout() {
        let text = r#"DATABASE_URL="postgresql://maniacs2_runtime@os.brn.pw:15432/maniacs2?sslmode=verify-full&sslrootcert=%2Fopt%2Fmaniacs2%2Ftls%2Fserver-ca.crt&sslcert=%2Fopt%2Fmaniacs2%2Ftls%2Fruntime.crt&sslkey=%2Fopt%2Fmaniacs2%2Ftls%2Fruntime.key&connect_timeout=10""#;
        let parsed = parse(text, SourceFormat::ConnectionUrl).unwrap();
        assert_eq!(parsed.connections.len(), 1);
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "postgresql");
        assert_eq!(connection.host, "os.brn.pw");
        assert_eq!(connection.port, 15432);
        assert_eq!(connection.database, Some("maniacs2".to_string()));
        assert_eq!(connection.username, "maniacs2_runtime");
        assert_eq!(connection.password, None);
        assert_eq!(connection.name, "maniacs2");
        assert_eq!(connection.settings.tls.mode, TlsMode::VerifyIdentity);
        assert_eq!(
            connection.settings.tls.ca,
            "/opt/maniacs2/tls/server-ca.crt"
        );
        assert_eq!(
            connection.settings.tls.cert,
            "/opt/maniacs2/tls/runtime.crt"
        );
        assert_eq!(connection.settings.tls.key, "/opt/maniacs2/tls/runtime.key");
        assert_eq!(connection.settings.connect_timeout, Some(10));
    }

    #[test]
    fn connection_url_plain_postgres_require_preserves_explicit_ca_verification() {
        for (url, mode, ca) in [
            (
                "postgresql://host/db?sslmode=require&sslrootcert=/certs/root.pem",
                TlsMode::VerifyCa,
                "/certs/root.pem",
            ),
            (
                "jdbc:postgresql://host/db?sslmode=require&sslrootcert=/certs/root.pem",
                TlsMode::Required,
                "/certs/root.pem",
            ),
            (
                "postgresql://host/db?sslmode=require",
                TlsMode::Required,
                "",
            ),
        ] {
            let parsed = parse(url, SourceFormat::ConnectionUrl).unwrap();
            let tls = &parsed.connections[0].settings.tls;
            assert_eq!(tls.mode, mode, "{url}");
            assert_eq!(tls.ca, ca, "{url}");
        }
    }

    #[test]
    fn connection_url_rejects_postgres_hostaddr() {
        for url in [
            "postgresql://remote.example/db?hostaddr=127.0.0.1&sslmode=verify-full",
            "postgresql:///db?host%61ddr=127.0.0.1",
        ] {
            assert!(matches!(
                parse(url, SourceFormat::ConnectionUrl),
                Err(TransferError::UnsupportedPostgresHostaddr)
            ));
        }
    }

    #[test]
    fn connection_url_preserves_plain_postgres_plus_signs() {
        let parsed = parse(
            "postgresql://host/sales+archive%2B2026?password=a+b%2Bc&sslrootcert=/ca+root.pem",
            SourceFormat::ConnectionUrl,
        )
        .unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.database.as_deref(), Some("sales+archive+2026"));
        assert_eq!(connection.password.as_deref(), Some("a+b+c"));
        assert_eq!(connection.settings.tls.ca, "/ca+root.pem");
    }

    #[test]
    fn connection_url_diagnoses_unsupported_postgres_client_keys() {
        for key in ["client%2Epk8", "client.DER", "client.p12", "client.pfx"] {
            let url = format!("jdbc:postgresql://host/db?sslmode=verify-full&sslkey=/certs/{key}");
            assert!(matches!(
                parse(&url, SourceFormat::ConnectionUrl),
                Err(TransferError::DataGrip(
                    DataGripIssue::PostgresRequiresPemClientKey
                ))
            ));
        }
    }

    #[test]
    fn connection_url_parses_a_bare_jdbc_postgresql_url() {
        let parsed = parse(
            "jdbc:postgresql://10.10.90.92:5432/cpg_alicia_merchant_mapping",
            SourceFormat::ConnectionUrl,
        )
        .unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "postgresql");
        assert_eq!(connection.host, "10.10.90.92");
        assert_eq!(connection.port, 5432);
        assert_eq!(
            connection.database,
            Some("cpg_alicia_merchant_mapping".to_string())
        );
        assert!(connection.username.is_empty());
        assert_eq!(connection.password, None);
    }

    #[test]
    fn connection_url_prefix_detection_matches_parsing_case_insensitively() {
        for url in [
            "JDBC:postgresql://host/db",
            "Jdbc:postgresql://host/db",
            "R2DBC:postgresql://host/db",
            "R2dbc:postgresql:failover://host/db",
        ] {
            assert!(looks_like_connection_url(url), "{url}");
            let parsed = parse(url, SourceFormat::ConnectionUrl).unwrap();
            assert_eq!(parsed.connections[0].driver, "postgresql", "{url}");
        }
    }

    #[test]
    fn connection_url_defaults_host_when_authority_is_empty() {
        for (url, driver) in [
            ("mysql://user:pass@/mydb", "mysql"),
            ("mariadb://user:pass@/mydb", "mariadb"),
            ("clickhouse://user:pass@/mydb", "clickhouse"),
        ] {
            let parsed = parse(url, SourceFormat::ConnectionUrl).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.driver, driver, "{url}");
            assert_eq!(connection.host, "localhost", "{url}");
            assert_eq!(connection.database, Some("mydb".to_string()), "{url}");
        }
    }

    #[test]
    fn connection_url_parses_r2dbc_failover_using_only_the_first_host() {
        let parsed = parse(
            "r2dbc:postgresql:failover://user:foo@host1:5433,host2:5432,host3/dbname?targetServerType=primary",
            SourceFormat::ConnectionUrl,
        )
        .unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.driver, "postgresql");
        assert_eq!(connection.host, "host1");
        assert_eq!(connection.port, 5433);
        assert_eq!(connection.database, Some("dbname".to_string()));
        assert_eq!(connection.username, "user");
        assert_eq!(connection.password, Some("foo".to_string()));
    }

    #[test]
    fn connection_url_accepts_postgres_r2dbc_verification_modes() {
        for (mode, expected) in [
            ("VERIFY_FULL", TlsMode::VerifyIdentity),
            ("VERIFY_CA", TlsMode::VerifyCa),
        ] {
            let url = format!("r2dbc:postgresql://host/db?sslMode={mode}");
            let parsed = parse(&url, SourceFormat::ConnectionUrl).unwrap();
            assert_eq!(parsed.connections[0].settings.tls.mode, expected);
        }
    }

    #[test]
    fn connection_url_rejects_unsupported_engines_and_garbage() {
        assert!(matches!(
            parse(
                "jdbc:sqlserver://host:1433;databaseName=db",
                SourceFormat::ConnectionUrl
            ),
            Err(TransferError::Parse(_))
        ));
        assert!(matches!(
            parse("not a url at all", SourceFormat::ConnectionUrl),
            Err(TransferError::Parse(_))
        ));
    }

    #[test]
    fn connection_url_clickhouse_tls_defaults_to_https_port() {
        for (url, port) in [
            ("clickhouses://host/db", 8443),
            ("jdbc:clickhouse://host/db?ssl=true", 8443),
            ("clickhouse://host/db?secure=true", 8443),
            ("jdbc:clickhouse://host:9443/db?ssl=true", 9443),
        ] {
            let parsed = parse(url, SourceFormat::ConnectionUrl).unwrap();
            let connection = &parsed.connections[0];
            assert_eq!(connection.driver, "clickhouse");
            assert_eq!(connection.port, port, "{url}");
            assert_eq!(
                connection.settings.tls.mode,
                TlsMode::VerifyIdentity,
                "{url}"
            );
        }
    }

    #[test]
    fn connection_url_clickhouse_plain_scheme_stays_unencrypted_by_default() {
        let parsed = parse("clickhouse://host/db", SourceFormat::ConnectionUrl).unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.port, 0);
        assert_eq!(connection.settings.tls.mode, TlsMode::Disabled);
    }

    #[test]
    fn connection_url_reads_a_password_passed_as_a_query_parameter() {
        let parsed = parse(
            "clickhouse://host:8123/db?user=default&password=secret",
            SourceFormat::ConnectionUrl,
        )
        .unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.username, "default");
        assert_eq!(connection.password, Some("secret".to_string()));
    }

    #[test]
    fn connection_url_bare_mariadb_dsn_defaults_to_preferred_tls_like_mysql() {
        let parsed = parse(
            "mariadb://user:pass@host:3306/db",
            SourceFormat::ConnectionUrl,
        )
        .unwrap();
        let connection = &parsed.connections[0];
        assert_eq!(connection.settings.tls.mode, TlsMode::Preferred);
    }
}
