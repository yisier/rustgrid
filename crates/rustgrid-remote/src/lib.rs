//! Runs a database connection on another machine: the wire protocol, the client-side
//! [`rustgrid_core::Connection`] proxy, and the server loop behind `rustgrid-server`.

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

pub use rustgrid_tunnel::remote::run_askpass;
pub use server::serve;

/// Bumped when the frame format changes. Model changes are covered by the version in the banner.
pub const PROTOCOL_VERSION: u32 = 1;

static BINARY_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// What a server announces after the banner prefix; client and server must agree exactly.
pub fn banner() -> String {
    format!("{PROTOCOL_VERSION} {}", env!("CARGO_PKG_VERSION"))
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
    let connector = link::SshConnector {
        options: options.clone(),
        binary_dirs: BINARY_DIRS.get().cloned().unwrap_or_default(),
        timeout: Duration::from_secs(config.settings.connect_timeout.unwrap_or(30).max(1)),
    };
    let connection = client::RemoteConnection::open(config, Box::new(connector)).await?;
    Ok(Box::new(connection))
}
