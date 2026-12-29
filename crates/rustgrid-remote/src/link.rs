//! How the client reaches a server process.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use rustgrid_core::{RemoteOptions, Result};
use tokio::io::{AsyncRead, AsyncWrite};

pub(crate) struct Transport {
    /// Positioned right after the banner line.
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    pub banner: String,
    /// What the process last reported on stderr. Owns the process: dropping it ends the process.
    pub last_error: Box<dyn Fn() -> Option<String> + Send>,
}

#[async_trait]
pub(crate) trait Connector: Send + Sync {
    async fn open(&self) -> Result<Transport>;
}

pub(crate) struct SshConnector {
    pub options: RemoteOptions,
    pub binary_dirs: Vec<PathBuf>,
    pub timeout: Duration,
}

#[async_trait]
impl Connector for SshConnector {
    async fn open(&self) -> Result<Transport> {
        let stream = rustgrid_tunnel::remote::open(
            &self.options,
            &self.binary_dirs,
            env!("CARGO_PKG_VERSION"),
            self.timeout,
        )
        .await?;
        let guard = stream.guard;
        Ok(Transport {
            reader: stream.reader,
            writer: stream.writer,
            banner: stream.banner,
            last_error: Box::new(move || guard.last_error()),
        })
    }
}
