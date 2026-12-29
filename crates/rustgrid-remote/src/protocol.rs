//! Frames and encodings shared by the client proxy and the server loop.
//!
//! A frame is `u32 LE length | u64 LE id | u8 kind | payload`, the length covering everything after
//! itself. Payloads are MessagePack with named fields. Both ends are always the same version (the
//! banner is compared before the first frame), so there is no field-level negotiation.
//!
//! The id of a request names everything it creates: a script session or watch opened by request 7
//! is addressed as 7 afterwards, and cancelling 7 releases it.

use std::collections::BTreeMap;
use std::io;

use rustgrid_core::{ConnectionConfig, ConnectionOptions, DriverId, Error};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};

pub(crate) const MAX_FRAME: usize = 512 * 1024 * 1024;
const HEADER: usize = 9;

/// Batches a server may send ahead of the client's acknowledgements.
pub(crate) const STREAM_WINDOW: usize = 4;

/// Client: open the connection (`WireConfig`). Answered with the connection's `DriverId`.
pub(crate) const OPEN: u8 = 1;
/// Client: call a method (`u8 name length | name | arguments`).
pub(crate) const CALL: u8 = 2;
/// Client: abort the request with this id and release what it created.
pub(crate) const CANCEL: u8 = 3;
/// Client: one `ROWS` batch of this stream was consumed.
pub(crate) const ACK: u8 = 4;
/// Server: the request's result.
pub(crate) const OK: u8 = 16;
/// Server: the request failed (`WireError`).
pub(crate) const FAILED: u8 = 17;
/// Server: a batch of a row stream (`Vec<String>`); `OK`/`FAILED` ends the stream.
pub(crate) const ROWS: u8 = 18;

pub(crate) struct Frame {
    pub id: u64,
    pub kind: u8,
    pub payload: Vec<u8>,
}

/// Build one encoded frame. Oversized payloads are refused here, on the sending side, so the peer
/// never sees a truncated length.
pub(crate) fn frame(id: u64, kind: u8, payload: &[u8]) -> Result<Vec<u8>, Error> {
    let length = HEADER + payload.len();
    if length > MAX_FRAME {
        return Err(Error::Connection(format!(
            "remote message of {} bytes exceeds the {MAX_FRAME} byte limit",
            payload.len()
        )));
    }
    let mut bytes = Vec::with_capacity(4 + length);
    bytes.extend_from_slice(&(length as u32).to_le_bytes());
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes.push(kind);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Read one frame, or `None` at a clean end of stream.
pub(crate) async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Frame>> {
    let mut length = [0; 4];
    if reader.read(&mut length[..1]).await? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut length[1..]).await?;
    let length = u32::from_le_bytes(length) as usize;
    if !(HEADER..=MAX_FRAME).contains(&length) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid remote message length {length}"),
        ));
    }
    let id = reader.read_u64_le().await?;
    let kind = reader.read_u8().await?;
    // Grow with the data instead of trusting the length with one huge allocation.
    let expected = length - HEADER;
    let mut payload = Vec::with_capacity(expected.min(1024 * 1024));
    (&mut *reader)
        .take(expected as u64)
        .read_to_end(&mut payload)
        .await?;
    if payload.len() != expected {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Frame { id, kind, payload }))
}

pub(crate) fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
    rmp_serde::to_vec_named(value).map_err(Error::other)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    rmp_serde::from_slice(bytes).map_err(Error::other)
}

pub(crate) fn encode_call<T: Serialize + ?Sized>(method: &str, args: &T) -> Result<Vec<u8>, Error> {
    let args = encode(args)?;
    let mut payload = Vec::with_capacity(1 + method.len() + args.len());
    payload.push(u8::try_from(method.len()).map_err(Error::other)?);
    payload.extend_from_slice(method.as_bytes());
    payload.extend_from_slice(&args);
    Ok(payload)
}

/// Split a `CALL` payload into its method name and encoded arguments.
pub(crate) fn split_call(payload: &[u8]) -> Option<(&str, &[u8])> {
    let (length, rest) = payload.split_first()?;
    let (method, args) = rest.split_at_checked(usize::from(*length))?;
    Some((std::str::from_utf8(method).ok()?, args))
}

/// [`Error`] on the wire. The variants matter: the app prompts for a password on
/// `Authentication`, for example.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum WireError {
    DriverNotFound(String),
    Connection(String),
    Authentication(String),
    AuthenticationRequired,
    RemoteServerMissing { os: String, arch: String },
    Query(String),
    Config(String),
    Other(String),
}

impl From<Error> for WireError {
    fn from(error: Error) -> Self {
        match error {
            Error::DriverNotFound(text) => Self::DriverNotFound(text),
            Error::Connection(text) => Self::Connection(text),
            Error::Authentication(text) => Self::Authentication(text),
            Error::AuthenticationRequired => Self::AuthenticationRequired,
            Error::RemoteServerMissing { os, arch } => Self::RemoteServerMissing { os, arch },
            Error::Query(text) => Self::Query(text),
            Error::Config(text) => Self::Config(text),
            Error::Other(error) => Self::Other(error.to_string()),
        }
    }
}

impl From<WireError> for Error {
    fn from(error: WireError) -> Self {
        match error {
            WireError::DriverNotFound(text) => Self::DriverNotFound(text),
            WireError::Connection(text) => Self::Connection(text),
            WireError::Authentication(text) => Self::Authentication(text),
            WireError::AuthenticationRequired => Self::AuthenticationRequired,
            WireError::RemoteServerMissing { os, arch } => Self::RemoteServerMissing { os, arch },
            WireError::Query(text) => Self::Query(text),
            WireError::Config(text) => Self::Config(text),
            WireError::Other(text) => Self::Other(text.into()),
        }
    }
}

/// [`ConnectionConfig`] on the wire, without the remote settings: the server connects directly and
/// has no business knowing how it was reached.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WireConfig {
    driver: DriverId,
    host: String,
    port: u16,
    username: String,
    password: Option<String>,
    database: Option<String>,
    options: BTreeMap<String, String>,
    settings: ConnectionOptions,
}

impl From<&ConnectionConfig> for WireConfig {
    fn from(config: &ConnectionConfig) -> Self {
        let mut settings = config.settings.clone();
        settings.remote = Default::default();
        Self {
            driver: config.driver.clone(),
            host: config.host.clone(),
            port: config.port,
            username: config.username.clone(),
            password: config.password.clone(),
            database: config.database.clone(),
            options: config.options.clone(),
            settings,
        }
    }
}

impl From<WireConfig> for ConnectionConfig {
    fn from(config: WireConfig) -> Self {
        Self {
            driver: config.driver,
            host: config.host,
            port: config.port,
            username: config.username,
            password: config.password,
            database: config.database,
            options: config.options,
            settings: config.settings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::RemoteOptions;

    #[tokio::test]
    async fn frames_round_trip_and_reject_bad_lengths() {
        let bytes = frame(7, CALL, b"payload").unwrap();
        let read = read_frame(&mut bytes.as_slice()).await.unwrap().unwrap();
        assert_eq!(
            (read.id, read.kind, read.payload.as_slice()),
            (7, CALL, &b"payload"[..])
        );
        assert!(read_frame(&mut &b""[..]).await.unwrap().is_none());
        assert!(read_frame(&mut &bytes[..bytes.len() - 1]).await.is_err());
        let huge = (MAX_FRAME as u32 + 1).to_le_bytes();
        assert!(read_frame(&mut huge.as_slice()).await.is_err());
        assert!(
            read_frame(&mut 3u32.to_le_bytes().as_slice())
                .await
                .is_err()
        );
    }

    #[test]
    fn ssh_settings_never_reach_the_wire() {
        let config = ConnectionConfig {
            driver: "sqlite".into(),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: Some("db".into()),
            database: None,
            options: BTreeMap::new(),
            settings: ConnectionOptions {
                remote: RemoteOptions {
                    enabled: true,
                    host: "jump-host".into(),
                    secret: "ssh-secret".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        let bytes = encode(&WireConfig::from(&config)).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("ssh-secret") && !text.contains("jump-host"));
        let back = ConnectionConfig::from(decode::<WireConfig>(&bytes).unwrap());
        assert_eq!(back.password.as_deref(), Some("db"));
        assert!(!back.settings.remote.enabled);
    }
}
