//! Reading a pasted connection string: URLs (including SQLAlchemy and Go spellings), JDBC URLs,
//! ADO.NET / ODBC `key=value;` lists, libpq `key=value` lists, Oracle Easy Connect and TNS
//! descriptors, and SQLite paths.
//!
//! The text holds a password, so no error or `Debug` output ever repeats it.

use std::collections::BTreeMap;
use std::fmt;

use rustgrid_core::TlsMode;

use crate::transfer::{
    datagrip_engine_key, normalize_key, parse_jdbc_oracle, parse_sqlserver_jdbc_properties,
};

/// What a connection string says. `None` means it does not mention the value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ParsedConnection {
    /// The engine id (`mysql`, `postgresql`, ...).
    pub driver: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// The database, or the file path for SQLite.
    pub database: Option<String>,
    pub tls: Option<TlsMode>,
    pub tls_ca: Option<String>,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub read_only: Option<bool>,
    /// Engine-specific values, keyed like `ConnectionProfile::options`.
    pub options: BTreeMap<String, String>,
    /// The names (never the values) of parameters that were not understood, plus the extra hosts
    /// of a multi-host list.
    pub ignored: Vec<String>,
}

impl fmt::Debug for ParsedConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedConnection")
            .field("driver", &self.driver)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("database", &self.database)
            .field("tls", &self.tls)
            .field("read_only", &self.read_only)
            .field("options", &self.options.keys())
            .field("ignored", &self.ignored)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStringError {
    Empty,
    /// Not a connection string this module can read.
    Unrecognized,
    /// A URL whose scheme names something else (`db2`, `mongodb+srv`, ...).
    UnsupportedEngine(String),
    /// Usually a password with an unescaped `/`, `?` or `:`.
    InvalidPort,
    MissingHost,
}

type Result<T> = std::result::Result<T, ConnectionStringError>;

/// One parameter: its normalised name, its value and its name as written.
struct Param {
    key: String,
    value: String,
    name: String,
}

impl Param {
    fn new(name: &str, value: String) -> Self {
        Self {
            key: normalize_key(name),
            value,
            name: name.trim().to_string(),
        }
    }
}

/// Read `text`. `current_driver` is the engine the user is configuring; it settles what the text
/// leaves open (`Server=...;Database=...` fits several engines, `mysql://` also means MariaDB).
pub fn parse_connection_string(text: &str, current_driver: &str) -> Result<ParsedConnection> {
    let text = unquote(text.trim()).trim();
    if text.is_empty() {
        return Err(ConnectionStringError::Empty);
    }
    if let Some(rest) = strip_prefix_ci(text, "jdbc:") {
        return parse_jdbc(rest);
    }
    if let Some((scheme, rest)) = text.split_once("://")
        && is_scheme(scheme)
    {
        return parse_url(scheme, rest, current_driver);
    }
    if let Some(rest) = strip_prefix_ci(text, "sqlite:") {
        return parse_sqlite(rest, true);
    }
    if text.starts_with('(') && text.to_ascii_lowercase().contains("description") {
        let mut parsed = new("oracle");
        oracle_target(&mut parsed, text)?;
        return Ok(parsed);
    }
    if current_driver == "oracle"
        && let Some(at) = text.rfind('@')
        && text.find('=').is_none_or(|equals| at < equals)
    {
        return parse_oracle(text);
    }
    if let Some(params) = libpq_params(text) {
        let mut parsed = new("postgresql");
        apply(&mut parsed, params)?;
        return finish(parsed);
    }
    if text.contains('=') {
        return parse_pairs(text, current_driver);
    }
    if current_driver == "sqlite" {
        return parse_sqlite(text, false);
    }
    Err(ConnectionStringError::Unrecognized)
}

fn new(driver: &str) -> ParsedConnection {
    ParsedConnection {
        driver: driver.to_string(),
        ..Default::default()
    }
}

fn unquote(text: &str) -> &str {
    for quote in ['"', '\'', '`'] {
        if let Some(inner) = text
            .strip_prefix(quote)
            .and_then(|text| text.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

/// A URL scheme per RFC 3986; anything else before `://` is part of some other text.
fn is_scheme(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_'))
}

fn decode(text: &str) -> String {
    percent_encoding::percent_decode_str(text)
        .decode_utf8()
        .map_or_else(|_| text.to_string(), |text| text.into_owned())
}

fn some(text: impl Into<String>) -> Option<String> {
    Some(text.into()).filter(|text| !text.is_empty())
}

fn truthy(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "on" | "sspi"
    )
}

fn port(text: &str) -> Result<u16> {
    text.trim()
        .parse()
        .map_err(|_| ConnectionStringError::InvalidPort)
}

// ----- URLs ------------------------------------------------------------------------------------

fn parse_url(scheme: &str, rest: &str, current: &str) -> Result<ParsedConnection> {
    let lower = scheme.to_ascii_lowercase();
    // `mysql+pymysql` names a client library; `mongodb+srv` is a DNS lookup no driver here does.
    let base = match lower.as_str() {
        "mongodb+srv" => lower.as_str(),
        _ => lower.split('+').next().unwrap_or_default(),
    };
    let driver = match base {
        "mysql" if current == "mariadb" => "mariadb",
        "mysql" | "mariadb" | "sqlserver" | "oracle" | "sqlite" | "redis" | "mongodb"
        | "clickhouse" => base,
        "postgres" | "postgresql" => "postgresql",
        "mssql" => "sqlserver",
        "rediss" => "redis",
        "http" | "https" if current == "clickhouse" => "clickhouse",
        _ => return Err(ConnectionStringError::UnsupportedEngine(lower)),
    };
    if driver == "sqlite" {
        return parse_sqlite(rest, true);
    }
    if driver == "sqlserver"
        && let Some((_, properties)) = rest.split_once(';')
        && properties.contains('=')
        && !properties.contains('@')
    {
        return parse_sqlserver_properties(rest);
    }
    parse_authority(driver, rest, matches!(base, "rediss" | "https"))
}

/// `[user[:password]@]host[:port][,host...][/database][?key=value&...]`.
fn parse_authority(driver: &str, body: &str, secure: bool) -> Result<ParsedConnection> {
    let body: String = body.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    let mut parsed = new(driver);
    let (before_query, query) = body.split_once('?').unwrap_or((&body, ""));
    let (authority, path) = before_query.split_once('/').unwrap_or((before_query, ""));
    let hosts = match authority.rsplit_once('@') {
        Some((user, hosts)) => {
            let (user, password) = match user.split_once(':') {
                Some((user, password)) => (user, Some(password)),
                None => (user, None),
            };
            parsed.username = some(decode(user));
            parsed.password = password.map(decode);
            hosts
        }
        // `user:pa/ss@host`: the `/` cut the password in half.
        None if path.contains('@') => return Err(ConnectionStringError::InvalidPort),
        None => authority,
    };
    let mut hosts = hosts.split(',');
    set_host(&mut parsed, hosts.next().unwrap_or_default())?;
    parsed.ignored = hosts
        .filter(|host| !host.is_empty())
        .map(str::to_string)
        .collect();

    let params: Vec<_> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Param::new(&decode(name), decode(&value.replace('+', " ")))
        })
        .collect();
    let path = decode(path.trim_matches('/'));
    // go-mssqldb: `sqlserver://host/instance?database=name`.
    if driver == "sqlserver"
        && !path.is_empty()
        && params.iter().any(|param| param.key == "database")
    {
        parsed.host = parsed.host.map(|host| format!("{host}\\{path}"));
    } else {
        parsed.database = some(path);
    }
    if secure {
        parsed.tls = Some(TlsMode::VerifyIdentity);
        if driver == "clickhouse" {
            parsed.port = parsed.port.or(Some(8443));
        }
    }
    apply(&mut parsed, params)?;
    if driver == "oracle" && parsed.database.is_some() {
        parsed
            .options
            .entry("oracle.connect_type".into())
            .or_insert_with(|| "service".into());
    }
    finish(parsed)
}

/// `host`, `host:port` or `[ipv6]:port`. An empty text leaves the host unset.
fn set_host(parsed: &mut ParsedConnection, text: &str) -> Result<()> {
    let text = text.trim();
    let (host, port_text) = if let Some(rest) = text.strip_prefix('[') {
        let (literal, tail) = rest
            .split_once(']')
            .ok_or(ConnectionStringError::Unrecognized)?;
        let host = match parsed.driver.as_str() {
            "mysql" | "mariadb" | "postgresql" => literal.to_string(),
            _ => format!("[{literal}]"),
        };
        (host, tail.strip_prefix(':').unwrap_or_default())
    } else {
        match text.split_once(':') {
            // More than one colon without brackets is a bare IPv6 address.
            Some((host, tail)) if !tail.contains(':') => (host.to_string(), tail),
            _ => (text.to_string(), ""),
        }
    };
    // A host with these is a piece of text this parser misread; never show it as a server.
    if host.contains(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '@' | '(' | ')' | ';'))
    {
        return Err(ConnectionStringError::Unrecognized);
    }
    if !port_text.is_empty() {
        parsed.port = Some(port(port_text)?);
    }
    parsed.host = some(host);
    Ok(())
}

/// SqlClient's `Data Source`: `tcp:host\instance,1433`, with `.` and `(local)` for this machine.
fn set_sqlserver_host(parsed: &mut ParsedConnection, text: &str) -> Result<()> {
    let text = strip_prefix_ci(text.trim(), "tcp:").unwrap_or(text.trim());
    let (address, port_text) = match text.split_once(',') {
        Some((address, port)) => (address.trim(), Some(port)),
        None => (text, None),
    };
    let (host, instance) = match address.split_once('\\') {
        Some((host, instance)) => (host, format!("\\{instance}")),
        None => (address, String::new()),
    };
    let host = match host.to_ascii_lowercase().as_str() {
        "." | "(local)" => "localhost",
        _ => host,
    };
    set_host(parsed, &format!("{host}{instance}"))?;
    if let Some(text) = port_text {
        parsed.port = Some(port(text)?);
    }
    Ok(())
}

// ----- JDBC ------------------------------------------------------------------------------------

fn parse_jdbc(text: &str) -> Result<ParsedConnection> {
    let (scheme, rest) = text
        .split_once(':')
        .filter(|(scheme, _)| is_scheme(scheme))
        .ok_or(ConnectionStringError::Unrecognized)?;
    let scheme = scheme.to_ascii_lowercase();
    let after_slashes = rest.strip_prefix("//").unwrap_or(rest);
    match scheme.as_str() {
        "sqlserver" => parse_sqlserver_properties(after_slashes),
        "jtds" => {
            let rest = strip_prefix_ci(rest, "sqlserver:")
                .ok_or_else(|| ConnectionStringError::UnsupportedEngine("jtds".into()))?;
            parse_sqlserver_properties(rest.strip_prefix("//").unwrap_or(rest))
        }
        "oracle" => {
            let rest = ["thin:", "oci:", "oci8:"]
                .iter()
                .find_map(|kind| strip_prefix_ci(rest, kind))
                .unwrap_or(rest);
            parse_oracle(rest)
        }
        "sqlite" => {
            let absolute = after_slashes.strip_prefix('/');
            let path = absolute.filter(|path| path.starts_with('/'));
            parse_sqlite(path.unwrap_or(after_slashes), false)
        }
        "clickhouse" | "ch" => match rest.split_once("://") {
            Some((transport, body)) if is_scheme(transport) => {
                parse_url(transport, body, "clickhouse")
            }
            _ => parse_authority("clickhouse", after_slashes, false),
        },
        // `jdbc:postgresql:name` has no server part at all.
        "postgresql" if !rest.starts_with('/') => {
            parse_authority("postgresql", &format!("/{rest}"), false)
        }
        "postgresql" | "mysql" | "mariadb" | "redis" | "mongodb" => {
            parse_authority(&scheme, after_slashes, false)
        }
        _ => Err(ConnectionStringError::UnsupportedEngine(scheme)),
    }
}

/// `host[\instance][:port][/database][;key=value...]`, the Microsoft and jTDS JDBC shape.
fn parse_sqlserver_properties(text: &str) -> Result<ParsedConnection> {
    let mut parsed = new("sqlserver");
    let (authority, properties) = text.split_once(';').unwrap_or((text, ""));
    let (address, database) = authority.split_once('/').unwrap_or((authority, ""));
    set_host(&mut parsed, address)?;
    parsed.database = some(database);
    let properties = parse_sqlserver_jdbc_properties(properties)
        .map_err(|_| ConnectionStringError::Unrecognized)?;
    let params = properties
        .into_iter()
        .map(|(name, value)| Param::new(&name, value))
        .collect();
    apply(&mut parsed, params)?;
    finish(parsed)
}

// ----- Oracle ----------------------------------------------------------------------------------

/// `[user/password]@target`, where the target is anything [`oracle_target`] reads.
fn parse_oracle(text: &str) -> Result<ParsedConnection> {
    let mut parsed = new("oracle");
    let (credentials, target) = text.rsplit_once('@').unwrap_or(("", text));
    let (user, password) = credentials.split_once('/').unwrap_or((credentials, ""));
    parsed.username = some(user);
    parsed.password = some(unquote(password));
    oracle_target(&mut parsed, target)?;
    Ok(parsed)
}

fn oracle_target(parsed: &mut ParsedConnection, target: &str) -> Result<()> {
    let target = target.trim();
    let mut connect = |kind: &str, option: Option<(&str, String)>| {
        parsed
            .options
            .insert("oracle.connect_type".into(), kind.into());
        if let Some((key, value)) = option {
            parsed.options.insert(key.into(), value);
        }
    };
    if target.is_empty() {
        return Err(ConnectionStringError::MissingHost);
    }
    if target.starts_with('(') {
        connect(
            "connect_string",
            Some(("oracle.connect_string", target.into())),
        );
        return Ok(());
    }
    let (address, query) = target.split_once('?').unwrap_or((target, ""));
    for protocol in ["tcps", "tcp"] {
        if let Some(rest) = strip_prefix_ci(address, protocol).and_then(|r| r.strip_prefix(':')) {
            let rest = rest.strip_prefix("//").unwrap_or(rest);
            connect(
                "connect_string",
                Some(("oracle.connect_string", format!("{protocol}://{rest}"))),
            );
            ignore_query(parsed, query);
            return Ok(());
        }
    }
    let (authority, kind) = parse_jdbc_oracle(address);
    if kind == "tns" {
        connect(
            "tns",
            Some(("oracle.tns_alias", authority.database.unwrap_or_default())),
        );
        return Ok(());
    }
    connect(kind, None);
    set_host(parsed, &authority.host)?;
    if parsed.host.is_none() {
        return Err(ConnectionStringError::MissingHost);
    }
    parsed.port = authority.port.or(parsed.port);
    parsed.database = authority.database;
    ignore_query(parsed, query);
    Ok(())
}

fn ignore_query(parsed: &mut ParsedConnection, query: &str) {
    parsed.ignored.extend(
        query
            .split('&')
            .filter_map(|pair| some(pair.split('=').next().unwrap_or_default())),
    );
}

// ----- SQLite ----------------------------------------------------------------------------------

/// The part after `sqlite:` (or a bare path). Only a real URL is percent-decoded: a JDBC or plain
/// file name is literal.
fn parse_sqlite(text: &str, url: bool) -> Result<ParsedConnection> {
    let mut parsed = new("sqlite");
    let path = strip_prefix_ci(text, "file:").unwrap_or(text);
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut path = if url { decode(path) } else { path.to_string() };
    // SQLAlchemy writes an absolute path with a fourth slash, and `/C:/data.db` is `C:/data.db`.
    if url && path.starts_with("//") {
        path.remove(0);
    }
    if matches!(path.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic()) {
        path.remove(0);
    }
    if path.contains(":memory:") {
        return Err(ConnectionStringError::Unrecognized);
    }
    parsed.database = some(path);
    let params = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Param::new(name, decode(value))
        })
        .collect();
    apply(&mut parsed, params)?;
    finish(parsed)
}

// ----- key=value lists -------------------------------------------------------------------------

/// ADO.NET, Npgsql, MySqlConnector and ODBC: `Server=...;Database=...;User Id=...`.
fn parse_pairs(text: &str, current: &str) -> Result<ParsedConnection> {
    let mut params = pairs(text, false).ok_or(ConnectionStringError::Unrecognized)?;
    let find = |key: &str| {
        params
            .iter()
            .find(|param| param.key == key)
            .map(|param| param.value.as_str())
    };
    let driver = if let Some(engine) =
        find("driver").and_then(|driver| datagrip_engine_key(&normalize_key(driver)))
    {
        engine
    } else if [
        "multipleactiveresultsets",
        "integratedsecurity",
        "trustedconnection",
    ]
    .iter()
    .any(|key| find(key).is_some())
        || ["server", "datasource"]
            .iter()
            .any(|key| find(key).is_some_and(|server| strip_prefix_ci(server, "tcp:").is_some()))
    {
        "sqlserver"
    } else {
        current
    };
    let mut parsed = new(driver);
    let is_target = |key: &str| matches!(key, "datasource" | "server" | "host");
    if driver == "sqlite" {
        for param in &mut params {
            if matches!(param.key.as_str(), "datasource" | "filename") {
                param.key = "database".into();
            }
        }
        // Only an encrypted file has a password.
        if params
            .iter()
            .any(|param| param.key == "password" && !param.value.is_empty())
        {
            parsed
                .options
                .insert("sqlite.encryption".into(), "sqlcipher4".into());
        }
    } else if driver == "oracle"
        && let Some(index) = params.iter().position(|param| is_target(&param.key))
    {
        let target = params.remove(index);
        oracle_target(&mut parsed, &target.value)?;
    }
    let total = params.len();
    apply(&mut parsed, params)?;
    match finish(parsed) {
        Err(_) if total == 0 => Err(ConnectionStringError::Unrecognized),
        other => other,
    }
}

/// `host=... port=... dbname=...`, or `None` when the text is another kind of list.
fn libpq_params(text: &str) -> Option<Vec<Param>> {
    // The keys must be separated by spaces before any `;`, which may be part of a password.
    let start = text.split(';').next().unwrap_or_default();
    let names: Vec<_> = pairs(start, true)
        // The `;` sits inside a quoted value.
        .or_else(|| pairs(text, true))?
        .into_iter()
        .map(|param| param.name)
        .collect();
    let known = ["host", "hostaddr", "port", "dbname", "user"];
    let matches = names
        .iter()
        .filter(|name| known.contains(&name.as_str()))
        .count();
    (matches >= 2).then(|| pairs(text, true)).flatten()
}

/// Split a `key=value` list. With `spaces` the separator is white space and `\` escapes (libpq),
/// otherwise it is `;` and a value may be quoted with `'`, `"` or `{}` (doubled to escape).
fn pairs(text: &str, spaces: bool) -> Option<Vec<Param>> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars
            .next_if(|c| c.is_whitespace() || (!spaces && *c == ';'))
            .is_some()
        {}
        if chars.peek().is_none() {
            return Some(out);
        }
        let mut name = String::new();
        loop {
            match chars.next()? {
                '=' => break,
                ';' => return None,
                c => name.push(c),
            }
        }
        if name.trim().is_empty() || (spaces && name.trim().contains(char::is_whitespace)) {
            return None;
        }
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let quote = match chars.peek() {
            Some('\'') => Some('\''),
            Some('"') if !spaces => Some('"'),
            Some('{') if !spaces => Some('}'),
            _ => None,
        };
        let mut value = String::new();
        if let Some(quote) = quote {
            chars.next();
            loop {
                match chars.next()? {
                    '\\' if spaces => value.push(chars.next()?),
                    c if c == quote => {
                        if !spaces && chars.next_if_eq(&quote).is_some() {
                            value.push(quote);
                        } else {
                            break;
                        }
                    }
                    c => value.push(c),
                }
            }
            // Only the separator may follow a closing quote.
            if !spaces {
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                if chars.peek().is_some_and(|c| *c != ';') {
                    return None;
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| {
                if spaces {
                    !c.is_whitespace()
                } else {
                    *c != ';'
                }
            }) {
                if spaces && c == '\\' {
                    value.push(chars.next()?);
                } else {
                    value.push(c);
                }
            }
            value.truncate(value.trim_end().len());
        }
        out.push(Param::new(&name, value));
    }
}

// ----- Parameters ------------------------------------------------------------------------------

/// Move the parameters into `parsed`. What the URL's own parts already set wins.
fn apply(parsed: &mut ParsedConnection, params: Vec<Param>) -> Result<()> {
    let sqlserver = parsed.driver == "sqlserver";
    let mongodb = parsed.driver == "mongodb";
    let mut tls = Vec::new();
    let mut instance = None;
    for param in params {
        let Param { key, value, name } = param;
        let option = |parsed: &mut ParsedConnection, key: &str, value: &str| {
            parsed.options.insert(key.into(), value.into());
        };
        match key.as_str() {
            "driver" => {}
            "server" | "host" | "hostname" | "hostaddr" | "datasource" | "address" | "addr"
            | "networkaddress" | "servername"
                if parsed.host.is_none() && parsed.driver != "sqlite" =>
            {
                if sqlserver {
                    set_sqlserver_host(parsed, &value)?;
                } else {
                    set_host(parsed, &value)?;
                }
            }
            "port" | "portnumber" => {
                if parsed.port.is_none() && !value.is_empty() {
                    parsed.port = Some(port(&value)?);
                }
            }
            "user" | "username" | "userid" | "uid" => {
                if parsed.username.is_none() {
                    parsed.username = some(value);
                }
            }
            "password" | "pwd" => {
                if parsed.password.is_none() {
                    parsed.password = some(value);
                }
            }
            "database" | "databasename" | "dbname" | "initialcatalog" => {
                if parsed.database.is_none() {
                    parsed.database = some(value);
                }
            }
            "instancename" | "instance" if sqlserver => instance = some(value),
            "integratedsecurity" | "trustedconnection" if sqlserver => {
                if truthy(&value) {
                    option(parsed, "sqlserver.authentication", "windows");
                }
            }
            "applicationname" | "app" if sqlserver => {
                option(parsed, "sqlserver.application_name", &value);
            }
            "servicename" | "sid" if parsed.driver == "oracle" => {
                let kind = if key == "sid" { "sid" } else { "service" };
                option(parsed, "oracle.connect_type", kind);
                parsed.database = some(value);
            }
            "authsource" if mongodb => option(parsed, "mongodb.auth_source", &value),
            "replicaset" if mongodb => option(parsed, "mongodb.replica_set", &value),
            "readpreference" if mongodb => option(parsed, "mongodb.read_preference", &value),
            "readonly" => parsed.read_only = Some(truthy(&value)),
            "mode" if parsed.driver == "sqlite" => {
                parsed.read_only = Some(matches!(
                    value.to_ascii_lowercase().as_str(),
                    "ro" | "readonly"
                ));
            }
            "sslrootcert" | "sslca" | "tlscafile" => parsed.tls_ca = some(value),
            "sslcert" => parsed.tls_cert = some(value),
            "sslkey" => parsed.tls_key = some(value),
            "sslmode"
            | "encrypt"
            | "ssl"
            | "tls"
            | "usessl"
            | "secure"
            | "usencryption"
            | "trustservercertificate"
            | "tlsinsecure"
            | "tlsallowinvalidcertificates"
            | "tlsallowinvalidhostnames"
            | "disablesslhostnameverification"
            | "verifyservercertificate" => tls.push(Param { key, value, name }),
            _ => ignore(parsed, name),
        }
    }
    if let (Some(instance), Some(host)) = (instance, parsed.host.as_mut())
        && !host.contains('\\')
    {
        host.push('\\');
        host.push_str(&instance);
    }
    apply_tls(parsed, &tls);
    Ok(())
}

fn ignore(parsed: &mut ParsedConnection, name: String) {
    if !name.is_empty() && !parsed.ignored.contains(&name) {
        parsed.ignored.push(name);
    }
}

fn apply_tls(parsed: &mut ParsedConnection, params: &[Param]) {
    let on = |key: &str| {
        params
            .iter()
            .any(|param| param.key == key && truthy(&param.value))
    };
    let trusted =
        on("trustservercertificate") || on("tlsinsecure") || on("tlsallowinvalidcertificates");
    let any_host = on("tlsallowinvalidhostnames") || on("disablesslhostnameverification");
    let switch = params
        .iter()
        .find(|param| param.key == "sslmode")
        .or_else(|| {
            params.iter().find(|param| {
                matches!(
                    param.key.as_str(),
                    "encrypt" | "ssl" | "tls" | "usessl" | "secure" | "usencryption"
                )
            })
        });
    let Some(switch) = switch else {
        // SqlClient encrypts by default, so trusting the certificate alone says it is encrypted.
        if trusted && parsed.driver == "sqlserver" {
            parsed.tls = Some(TlsMode::Required);
        }
        return;
    };
    let value = normalize_key(&switch.value);
    let mode = if switch.key == "sslmode" {
        match value.as_str() {
            "disable" | "disabled" | "none" | "off" | "false" => Some(TlsMode::Disabled),
            "prefer" | "preferred" => Some(TlsMode::Preferred),
            "require" | "required" | "trust" | "true" => Some(TlsMode::Required),
            "verifyca" => Some(TlsMode::VerifyCa),
            "verifyfull" | "verifyidentity" => Some(TlsMode::VerifyIdentity),
            _ => None,
        }
    } else {
        match value.as_str() {
            "false" | "no" | "0" | "off" | "optional" => Some(TlsMode::Disabled),
            "true" | "yes" | "1" | "on" | "" | "require" | "mandatory" | "strict" => {
                Some(if trusted {
                    TlsMode::Required
                } else if any_host {
                    TlsMode::VerifyCa
                } else if parsed.driver == "mysql" && switch.key == "usessl" {
                    // Connector/J's `useSSL` checks the certificate only when asked to.
                    if on("verifyservercertificate") {
                        TlsMode::VerifyCa
                    } else {
                        TlsMode::Required
                    }
                } else {
                    TlsMode::VerifyIdentity
                })
            }
            _ => None,
        }
    };
    if mode.is_none() || value == "strict" {
        ignore(parsed, switch.name.clone());
    }
    if mode.is_some() {
        parsed.tls = mode;
    }
}

/// Check that the text named a server (or a file) at all.
fn finish(mut parsed: ParsedConnection) -> Result<ParsedConnection> {
    let found = match parsed.driver.as_str() {
        "sqlite" => parsed.database.is_some(),
        "postgresql" => {
            parsed.host.get_or_insert_with(|| "localhost".into());
            true
        }
        "oracle" => parsed.host.is_some() || parsed.options.contains_key("oracle.connect_type"),
        _ => parsed.host.is_some(),
    };
    if found {
        Ok(parsed)
    } else {
        Err(ConnectionStringError::MissingHost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls_and_decoding() {
        let p = parse_connection_string("mysql://u:p%40ss@db:3306/name?password=ignored", "mysql")
            .unwrap();
        assert_eq!(p.username.as_deref(), Some("u"));
        assert_eq!(p.password.as_deref(), Some("p@ss"));
        assert_eq!(p.database.as_deref(), Some("name"));
        let p = parse_connection_string("mysql://u:p@ss@host/db", "mysql").unwrap();
        assert_eq!(p.password.as_deref(), Some("p@ss"));
        assert_eq!(
            parse_connection_string("postgresql://[::1]:5432/db", "postgresql")
                .unwrap()
                .host
                .as_deref(),
            Some("::1")
        );
        let p = parse_connection_string("mysql://a:1,b:2/db", "mysql").unwrap();
        assert_eq!(p.ignored, vec!["b:2"]);
    }
    #[test]
    fn schemes_tls_and_errors() {
        assert_eq!(
            parse_connection_string("rediss://host/0", "redis")
                .unwrap()
                .tls,
            Some(TlsMode::VerifyIdentity)
        );
        assert_eq!(
            parse_connection_string("https://host", "clickhouse")
                .unwrap()
                .port,
            Some(8443)
        );
        assert_eq!(
            parse_connection_string("postgres://host?sslmode=verify-ca", "postgresql")
                .unwrap()
                .tls,
            Some(TlsMode::VerifyCa)
        );
        assert_eq!(
            parse_connection_string("mysql://host:x/db", "mysql"),
            Err(ConnectionStringError::InvalidPort)
        );
        assert_eq!(
            parse_connection_string("mongodb+srv://x", "mongodb"),
            Err(ConnectionStringError::UnsupportedEngine(
                "mongodb+srv".into()
            ))
        );
        assert_eq!(
            parse_connection_string("mysql:///db", "mysql"),
            Err(ConnectionStringError::MissingHost)
        );
        assert_eq!(
            parse_connection_string(" ", "mysql"),
            Err(ConnectionStringError::Empty)
        );
        assert_eq!(
            parse_connection_string("wat", "mysql"),
            Err(ConnectionStringError::Unrecognized)
        );
    }
    #[test]
    fn jdbc_and_oracle() {
        let p = parse_connection_string("jdbc:postgresql:mydb", "postgresql").unwrap();
        assert_eq!(p.host.as_deref(), Some("localhost"));
        assert_eq!(p.database.as_deref(), Some("mydb"));
        let p = parse_connection_string("jdbc:oracle:thin:@tns_alias", "oracle").unwrap();
        assert_eq!(p.database, None);
        assert_eq!(
            p.options.get("oracle.connect_type").map(String::as_str),
            Some("tns")
        );
        assert_eq!(
            p.options.get("oracle.tns_alias").map(String::as_str),
            Some("tns_alias")
        );
        let p = parse_connection_string("jdbc:oracle:thin:user/pw@//db:1521/service", "oracle")
            .unwrap();
        assert_eq!(p.username.as_deref(), Some("user"));
        assert_eq!(
            p.options.get("oracle.connect_type").map(String::as_str),
            Some("service")
        );
    }
    #[test]
    fn key_value_and_sqlite() {
        let p=parse_connection_string("Server=tcp:db,1433;Database=app;User Id=me;Password={a;}}b};Integrated Security=SSPI;Application Name=RG","mysql").unwrap();
        assert_eq!(p.driver, "sqlserver");
        assert_eq!(p.password.as_deref(), Some("a;}b"));
        assert_eq!(p.port, Some(1433));
        assert_eq!(
            p.options
                .get("sqlserver.authentication")
                .map(String::as_str),
            Some("windows")
        );
        assert_eq!(
            p.options
                .get("sqlserver.application_name")
                .map(String::as_str),
            Some("RG")
        );
        let p = parse_connection_string("sqlite:///C:/x/y.db?mode=ro", "sqlite").unwrap();
        assert_eq!(p.database.as_deref(), Some("C:/x/y.db"));
        assert_eq!(p.read_only, Some(true));
    }
    #[test]
    fn supported_engine_urls_and_libpq() {
        for (url, current, driver) in [
            ("mariadb://h/db", "mysql", "mariadb"),
            ("postgres://h/db", "postgresql", "postgresql"),
            ("mssql://h/db", "sqlserver", "sqlserver"),
            ("redis://h/2", "redis", "redis"),
            (
                "mongodb://h/db?authSource=admin&replicaSet=rs0&readPreference=nearest",
                "mongodb",
                "mongodb",
            ),
            ("clickhouse://h/db", "clickhouse", "clickhouse"),
            ("mysql+pymysql://h/db", "mysql", "mysql"),
            ("mysql://h/db", "mariadb", "mariadb"),
        ] {
            assert_eq!(
                parse_connection_string(url, current).unwrap().driver,
                driver
            );
        }
        let p = parse_connection_string(
            "host=db port=5433 dbname=app user=me password='a b' sslmode=require",
            "mysql",
        )
        .unwrap();
        assert_eq!(p.driver, "postgresql");
        assert_eq!(p.port, Some(5433));
        assert_eq!(p.password.as_deref(), Some("a b"));
        assert_eq!(
            parse_connection_string("jdbc:sqlite:////var/lib/data.db", "sqlite")
                .unwrap()
                .database
                .as_deref(),
            Some("/var/lib/data.db")
        );
        assert_eq!(
            parse_connection_string("jdbc:mysql://h:3306/db", "mysql")
                .unwrap()
                .database
                .as_deref(),
            Some("db")
        );
    }
    #[test]
    fn tls_mode_table() {
        for (value, expected) in [
            ("disable", TlsMode::Disabled),
            ("preferred", TlsMode::Preferred),
            ("require", TlsMode::Required),
            ("verify-ca", TlsMode::VerifyCa),
            ("verify-full", TlsMode::VerifyIdentity),
        ] {
            let url = format!("postgresql://h/db?sslmode={value}");
            assert_eq!(
                parse_connection_string(&url, "postgresql").unwrap().tls,
                Some(expected)
            );
        }
    }
    #[test]
    fn debug_redacts() {
        let p = ParsedConnection {
            password: Some("secret".into()),
            ..Default::default()
        };
        let d = format!("{p:?}");
        assert!(!d.contains("secret"));
        assert!(d.contains("REDACTED"));
    }

    fn read(text: &str, current: &str) -> ParsedConnection {
        parse_connection_string(text, current).unwrap_or_else(|error| panic!("{text}: {error:?}"))
    }

    fn values(parsed: &ParsedConnection) -> (&str, u16, &str, &str, &str) {
        (
            parsed.host.as_deref().unwrap_or(""),
            parsed.port.unwrap_or(0),
            parsed.username.as_deref().unwrap_or(""),
            parsed.password.as_deref().unwrap_or(""),
            parsed.database.as_deref().unwrap_or(""),
        )
    }

    #[test]
    fn passwords_survive_every_format() {
        for (text, current, password) in [
            ("mysql://u:contrase%C3%B1a@h/d", "mysql", "contraseña"),
            ("mysql://u:contraseña@h/d", "mysql", "contraseña"),
            ("mysql://u:a+b@h/d", "mysql", "a+b"),
            ("mysql://u:a:b#c@h/d", "mysql", "a:b#c"),
            (
                "Server=h;Uid=u;Pwd=contraseña=;Database=d",
                "mysql",
                "contraseña=",
            ),
            ("Server=h;Uid=u;Pwd='a;''ñ';Database=d", "mysql", "a;'ñ"),
            ("Server=h;Uid=u;Pwd=\"a;b\" ;Database=d", "mysql", "a;b"),
            (
                "host=h dbname=d user=u password='a \\'ñ;b'",
                "mysql",
                "a 'ñ;b",
            ),
            ("host=h dbname=d user=u password=a;b", "mysql", "a;b"),
            ("jdbc:mysql://h/d?user=u&password=a%26b", "mysql", "a&b"),
            (
                "jdbc:sqlserver://h;databaseName=d;user=u;password={a;}}b}",
                "sqlserver",
                "a;}b",
            ),
            ("jdbc:oracle:thin:u/p@ss@//h/d", "oracle", "p@ss"),
        ] {
            let parsed = read(text, current);
            assert_eq!(values(&parsed), ("h", 0, "u", password, "d"), "{text}");
        }
    }

    #[test]
    fn servers_and_ports() {
        for (text, current, expected) in [
            (
                "mysql://h:3307?ssl-mode=REQUIRED",
                "mysql",
                ("h", 3307, "", "", ""),
            ),
            (
                "jdbc:mariadb://h:3307,b:1/d",
                "mysql",
                ("h", 3307, "", "", "d"),
            ),
            ("jdbc:postgresql://u@h/d", "mysql", ("h", 0, "u", "", "d")),
            ("postgresql:///d", "mysql", ("localhost", 0, "", "", "d")),
            ("redis://:pw@h:6380/2", "redis", ("h", 6380, "", "pw", "2")),
            ("redis://[::1]:6380", "redis", ("[::1]", 6380, "", "", "")),
            (
                "sqlserver://u:p@h:1444/inst?database=d",
                "sqlserver",
                ("h\\inst", 1444, "u", "p", "d"),
            ),
            (
                "mssql+pyodbc://u:p@h/d?driver=X",
                "sqlserver",
                ("h", 0, "u", "p", "d"),
            ),
            (
                "jdbc:sqlserver://h\\inst:1444;database=d",
                "sqlserver",
                ("h\\inst", 1444, "", "", "d"),
            ),
            (
                "jdbc:sqlserver://;serverName=h;portNumber=1444",
                "sqlserver",
                ("h", 1444, "", "", ""),
            ),
            (
                "jdbc:jtds:sqlserver://h:1444/d;instance=i",
                "sqlserver",
                ("h\\i", 1444, "", "", "d"),
            ),
            (
                "Data Source=.\\SQLEXPRESS,1444;Initial Catalog=d",
                "sqlserver",
                ("localhost\\SQLEXPRESS", 1444, "", "", "d"),
            ),
            (
                "Host=h;Port=5433;Username=u;Password=p;Database=d",
                "postgresql",
                ("h", 5433, "u", "p", "d"),
            ),
            (
                "Driver={ODBC Driver 18 for SQL Server};Server=h,1444;UID=u;PWD=p",
                "mysql",
                ("h", 1444, "u", "p", ""),
            ),
            (
                "clickhouse://default:@h:8123/d",
                "clickhouse",
                ("h", 8123, "default", "", "d"),
            ),
            (
                "jdbc:ch:https://h/d",
                "clickhouse",
                ("h", 8443, "", "", "d"),
            ),
            (
                "oracle://u:p@h:1521/?service_name=s",
                "oracle",
                ("h", 1521, "u", "p", "s"),
            ),
            (
                "jdbc:oracle:thin:@h:1521:ORCL",
                "oracle",
                ("h", 1521, "", "", "ORCL"),
            ),
            ("u/p@h:1521/s", "oracle", ("h", 1521, "u", "p", "s")),
            (
                "Data Source=h:1521/s;User Id=u;Password=p",
                "oracle",
                ("h", 1521, "u", "p", "s"),
            ),
        ] {
            assert_eq!(values(&read(text, current)), expected, "{text}");
        }
    }

    #[test]
    fn oracle_descriptors_are_kept_whole() {
        let descriptor =
            "(DESCRIPTION = (ADDRESS = (HOST = h)(PORT = 1521)) (CONNECT_DATA = (SID = x)))";
        for text in [
            descriptor.to_string(),
            format!("jdbc:oracle:thin:u/p@{descriptor}"),
            format!("Data Source={descriptor};User Id=u;Password=p"),
        ] {
            let parsed = read(&text, "oracle");
            assert_eq!(parsed.options["oracle.connect_type"], "connect_string");
            assert_eq!(parsed.options["oracle.connect_string"], descriptor);
            assert_eq!(parsed.host, None);
        }
        let parsed = read("jdbc:oracle:thin:@tcps://h:2484/s?ssl_x=1", "oracle");
        assert_eq!(parsed.options["oracle.connect_string"], "tcps://h:2484/s");
        assert_eq!(parsed.ignored, vec!["ssl_x"]);
    }

    #[test]
    fn sqlite_paths() {
        for (text, path) in [
            ("sqlite:data.db", "data.db"),
            ("sqlite://data.db", "data.db"),
            ("sqlite:///srv/my%20data.db", "/srv/my data.db"),
            ("sqlite:////srv/data.db", "/srv/data.db"),
            ("sqlite:///C:\\x\\y.db", "C:\\x\\y.db"),
            ("jdbc:sqlite:/srv/100%25.db", "/srv/100%25.db"),
            ("jdbc:sqlite:///srv/data.db", "/srv/data.db"),
            ("jdbc:sqlite:C:/x/y.db", "C:/x/y.db"),
            (
                "Data Source=/srv/my data.db;Mode=ReadOnly",
                "/srv/my data.db",
            ),
            ("/srv/data.db", "/srv/data.db"),
        ] {
            assert_eq!(
                read(text, "sqlite").database.as_deref(),
                Some(path),
                "{text}"
            );
        }
        let parsed = read("Data Source=a.db;Password=k", "sqlite");
        assert_eq!(parsed.options["sqlite.encryption"], "sqlcipher4");
        assert_eq!(parsed.password.as_deref(), Some("k"));
    }

    #[test]
    fn tls_switches() {
        for (text, current, tls) in [
            ("mysql://h/d", "mysql", None),
            (
                "mysql://h/d?ssl-mode=VERIFY_IDENTITY",
                "mysql",
                Some(TlsMode::VerifyIdentity),
            ),
            (
                "jdbc:mysql://h/d?useSSL=true",
                "mysql",
                Some(TlsMode::Required),
            ),
            (
                "Server=h;Encrypt=True;TrustServerCertificate=True",
                "sqlserver",
                Some(TlsMode::Required),
            ),
            (
                "Server=h;TrustServerCertificate=True",
                "sqlserver",
                Some(TlsMode::Required),
            ),
            (
                "Server=h;Encrypt=False",
                "sqlserver",
                Some(TlsMode::Disabled),
            ),
            (
                "Server=h;Encrypt=Strict",
                "sqlserver",
                Some(TlsMode::VerifyIdentity),
            ),
            (
                "Host=h;SSL Mode=VerifyFull",
                "postgresql",
                Some(TlsMode::VerifyIdentity),
            ),
            (
                "mongodb://h/?tls=true&tlsAllowInvalidCertificates=true",
                "mongodb",
                Some(TlsMode::Required),
            ),
        ] {
            assert_eq!(read(text, current).tls, tls, "{text}");
        }
        let parsed = read("postgres://h/d?sslmode=allow&a=1&a=2", "postgresql");
        assert_eq!(parsed.tls, None);
        assert_eq!(parsed.ignored, vec!["a", "sslmode"]);
    }

    /// The password is in the text, so an error may carry nothing but a scheme name.
    #[test]
    fn unreadable_text_is_rejected_without_repeating_it() {
        for (text, error) in [
            ("mysql://u:sec/ret@h/d", ConnectionStringError::InvalidPort),
            (
                "mysql://u:123/secret@h/d",
                ConnectionStringError::InvalidPort,
            ),
            ("Server=h:secret", ConnectionStringError::InvalidPort),
            ("Uid=u;Pwd=secret", ConnectionStringError::MissingHost),
            ("secret@x y://h", ConnectionStringError::Unrecognized),
            ("Server=a b secret", ConnectionStringError::Unrecognized),
            ("Server=h;Pwd='secret", ConnectionStringError::Unrecognized),
            ("sqlite::memory:", ConnectionStringError::Unrecognized),
            (
                "https://h",
                ConnectionStringError::UnsupportedEngine("https".into()),
            ),
            (
                "jdbc:db2://h/d",
                ConnectionStringError::UnsupportedEngine("db2".into()),
            ),
        ] {
            assert_eq!(parse_connection_string(text, "mysql"), Err(error), "{text}");
        }
    }
}
