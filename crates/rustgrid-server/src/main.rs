//! Headless server that runs a RustGrid connection for a remote client over stdin/stdout. Stdout
//! carries only protocol bytes; diagnostics go to stderr, which SSH relays to the client.

use std::sync::Arc;

use rustgrid_core::{BuiltinDriverSource, DriverRegistry};
use tracing_subscriber::EnvFilter;

#[cfg(unix)]
mod mcp_transport;

/// The drivers of `RustGrid` itself, minus ODBC unless the feature is on.
fn builtin_registry() -> DriverRegistry {
    let drivers = BuiltinDriverSource::new()
        .with(Arc::new(rustgrid_mysql::MysqlDriver::new()))
        .with(Arc::new(rustgrid_mysql::MariaDbDriver::new()))
        .with(Arc::new(rustgrid_sqlite::SqliteDriver::new()))
        .with(Arc::new(rustgrid_sqlserver::SqlServerDriver::new()))
        .with(Arc::new(rustgrid_postgresql::PostgresDriver::new()))
        .with(Arc::new(rustgrid_oracle::OracleDriver::new()))
        .with(Arc::new(rustgrid_clickhouse::ClickHouseDriver::new()))
        .with(Arc::new(rustgrid_redis::RedisDriver::new()))
        .with(Arc::new(rustgrid_mongodb::MongoDriver::new()));
    #[cfg(feature = "driver-odbc")]
    let drivers = drivers.with(Arc::new(rustgrid_odbc::OdbcDriver::new()));
    let mut registry = DriverRegistry::new();
    registry.register_source(&drivers);
    registry
}

#[tokio::main]
async fn main() {
    let mode = std::env::args().nth(1);
    match mode.as_deref() {
        Some("stdio") => {}
        #[cfg(unix)]
        Some("bridge") => {
            let path = match mcp_transport::socket_path() {
                Ok(path) => path,
                Err(error) => {
                    eprintln!("rustgrid-server: {error}");
                    std::process::exit(1);
                }
            };
            let ended = mcp_transport::bridge(path).await;
            if let Err(error) = &ended {
                eprintln!("rustgrid-server: {error}");
            }
            // Leave now: a blocking read of stdin must not keep an orphan alive.
            std::process::exit(i32::from(ended.is_err()));
        }
        #[cfg(unix)]
        Some("mcp") => {
            let path = match mcp_transport::socket_path() {
                Ok(path) => path,
                Err(error) => {
                    eprintln!("rustgrid-server: {error}");
                    std::process::exit(1);
                }
            };
            let ended = mcp_transport::mcp_proxy(path).await;
            if let Err(error) = &ended {
                eprintln!("rustgrid-server: {error}");
            }
            // Leave now: a blocking read of stdin must not keep the agent waiting for an answer
            // after the application has gone.
            std::process::exit(i32::from(ended.is_err()));
        }
        Some("--version") => {
            println!("rustgrid-server {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {
            eprintln!("usage: rustgrid-server stdio | bridge | mcp | --version");
            std::process::exit(2);
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    let served =
        rustgrid_remote::serve(builtin_registry(), tokio::io::stdin(), tokio::io::stdout()).await;
    if let Err(error) = &served {
        tracing::warn!(%error, "remote session ended");
    }
    // Leave now: a blocking read of stdin or a driver thread must not keep an orphan alive.
    std::process::exit(i32::from(served.is_err()));
}
