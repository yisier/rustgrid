//! Runs a database connection on another machine: the wire protocol, the client-side
//! [`rustgrid_core::Connection`] proxy, and the server loop behind `rustgrid-server`.

pub mod bridge;
mod client;
mod link;
mod protocol;
mod server;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use rustgrid_core::{Connection, ConnectionConfig, Driver, Result};

pub use rustgrid_tunnel::remote::BANNER_PREFIX;
pub use rustgrid_tunnel::remote::run_askpass;
pub use server::serve;

/// Bumped when the frame format changes. Model changes are covered by the version in the banner.
pub const PROTOCOL_VERSION: u32 = 1;

static BINARY_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// What a server announces after the banner prefix; client and server must agree exactly.
pub fn banner() -> String {
    format!("{PROTOCOL_VERSION} {}", env!("CARGO_PKG_VERSION"))
}

/// Open the application bridge process on a remote host and require an exact protocol banner.
pub async fn open_bridge(
    options: &rustgrid_core::RemoteOptions,
    connect_timeout: Duration,
) -> Result<rustgrid_tunnel::remote::RemoteStream> {
    let stream = rustgrid_tunnel::remote::open_bridge(
        options,
        BINARY_DIRS.get().map(Vec::as_slice).unwrap_or_default(),
        env!("CARGO_PKG_VERSION"),
        connect_timeout,
    )
    .await?;
    let expected = banner();
    if stream.banner != expected {
        return Err(rustgrid_core::Error::Connection(format!(
            "remote MCP bridge version mismatch: expected {expected}, received {}",
            stream.banner
        )));
    }
    Ok(stream)
}

/// Where to look for the `rustgrid-server-linux-*` binaries that are installed on remote hosts.
/// Only the first call counts.
pub fn set_binary_dirs(dirs: Vec<PathBuf>) {
    let _ = BINARY_DIRS.set(dirs);
}

/// Open a connection where its settings say it should run: in this process through `driver`, or
/// on an SSH host.
pub async fn connect(
    driver: &dyn Driver,
    config: &ConnectionConfig,
) -> Result<Box<dyn Connection>> {
    let options = &config.settings.remote;
    if !options.enabled {
        return driver.connect(config).await;
    }
    if options.workspace_id.is_some() {
        return Err(rustgrid_core::Error::Connection(
            "the workspace's SSH settings were not applied".to_string(),
        ));
    }
    let connector = link::SshConnector {
        options: options.clone(),
        binary_dirs: BINARY_DIRS.get().cloned().unwrap_or_default(),
        timeout: Duration::from_secs(config.settings.connect_timeout.unwrap_or(30).max(1)),
    };
    let connection = client::RemoteConnection::open(config, Box::new(connector)).await?;
    Ok(Box::new(connection))
}
