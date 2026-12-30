//! Versioned framing and Unix socket transport for the application MCP bridge.
use std::{
    io,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::PathBuf,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot},
};

pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_FRAME: usize = 1_048_576;
const HEADER_LEN: usize = 9;

/// How many messages may wait for an agent that is not reading before it is disconnected.
const CLIENT_QUEUE: usize = 64;

/// One MCP message of one agent. An empty payload means that agent is gone (from the bridge) or
/// must be disconnected (from the application).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub client_id: u32,
    pub payload: Vec<u8>,
}

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Frame>> {
    let mut header = [0; HEADER_LEN];
    match reader.read_exact(&mut header[..1]).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    reader.read_exact(&mut header[1..]).await?;
    if header[0] != PROTOCOL_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported RustGrid MCP bridge protocol version",
        ));
    }
    let client_id = u32::from_be_bytes(header[1..5].try_into().unwrap());
    let length = u32::from_be_bytes(header[5..9].try_into().unwrap()) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "RustGrid MCP bridge frame exceeds 1 MiB",
        ));
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).await?;
    Ok(Some(Frame { client_id, payload }))
}

pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &Frame) -> io::Result<()> {
    if frame.payload.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "RustGrid MCP bridge frame exceeds 1 MiB",
        ));
    }
    writer.write_all(&[PROTOCOL_VERSION]).await?;
    writer.write_all(&frame.client_id.to_be_bytes()).await?;
    writer
        .write_all(&(frame.payload.len() as u32).to_be_bytes())
        .await?;
    writer.write_all(&frame.payload).await?;
    writer.flush().await
}

pub fn socket_path() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    Ok(PathBuf::from(home).join(".rustgrid_server/rustgrid-mcp.sock"))
}

fn prepare_socket_path(path: &std::path::Path) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket has no parent"))?;
    match std::fs::symlink_metadata(dir) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::create_dir(dir)?,
        Err(error) => return Err(error),
    }
    let metadata = std::fs::symlink_metadata(dir)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::getuid() }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "RustGrid MCP socket directory is unsafe",
        ));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink()
                || !meta.file_type().is_socket()
                || meta.uid() != unsafe { libc::getuid() }
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "RustGrid MCP socket path is not an owned socket",
                ));
            }
            match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "a RustGrid MCP bridge is already running",
                    ));
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    std::fs::remove_file(path)?
                }
                Err(error) => return Err(error),
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(())
}

pub async fn bridge(path: PathBuf) -> io::Result<()> {
    prepare_socket_path(&path)?;
    // The socket is private from the moment it exists, not only once its mode is changed.
    let umask = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(umask) };
    let listener = listener?;
    let (out_tx, mut out_rx) = mpsc::channel::<Frame>(64);
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(frame) = out_rx.recv().await {
            write_frame(&mut stdout, &frame).await?;
        }
        Ok::<_, io::Error>(())
    });
    let (input_tx, mut input_rx) = mpsc::channel::<Frame>(64);
    let input = tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        while let Some(frame) = read_frame(&mut stdin).await? {
            input_tx
                .send(frame)
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "bridge closed"))?;
        }
        Ok::<_, io::Error>(())
    });
    let mut clients = std::collections::HashMap::<u32, Client>::new();
    let mut tasks = tokio::task::JoinSet::new();
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut next_id = 1u32;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let id = next_id;
                next_id = next_id.wrapping_add(1).max(1);
                let (tx, rx) = mpsc::channel(CLIENT_QUEUE);
                let (open, closed) = oneshot::channel();
                clients.insert(id, Client { queue: tx, _open: open });
                let out = out_tx.clone();
                tasks.spawn(async move {
                    // Whatever ended the agent, the application has to hear of it: it drops the
                    // agent's results and rejects what was waiting for approval.
                    let _ = serve_client(id, stream, rx, closed, &out).await;
                    let _ = out.send(Frame { client_id: id, payload: Vec::new() }).await;
                    id
                });
            }
            Some(ended) = tasks.join_next(), if !tasks.is_empty() => {
                if let Ok(id) = ended {
                    clients.remove(&id);
                }
            }
            frame = input_rx.recv() => {
                let Some(frame) = frame else { break };
                // Never wait for one agent here: the others share this loop. An agent that stopped
                // reading, or that the application closed, loses its queue and with it its socket.
                let closed = frame.payload.is_empty()
                    || clients
                        .get(&frame.client_id)
                        .is_some_and(|client| client.queue.try_send(frame.payload).is_err());
                if closed {
                    clients.remove(&frame.client_id);
                }
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = terminate.recv() => break,
        }
    }
    tasks.abort_all();
    drop(out_tx);
    input.abort();
    let _ = writer.await;
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// A connected agent. Dropping it closes the agent's socket, even in the middle of a write to an
/// agent that does not read.
struct Client {
    queue: mpsc::Sender<Vec<u8>>,
    _open: oneshot::Sender<()>,
}

/// Carry one agent's messages both ways until either side ends.
async fn serve_client(
    id: u32,
    mut stream: UnixStream,
    mut from_app: mpsc::Receiver<Vec<u8>>,
    closed: oneshot::Receiver<()>,
    to_app: &mpsc::Sender<Frame>,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.split();
    let send = async {
        while let Some(payload) = from_app.recv().await {
            let frame = Frame {
                client_id: id,
                payload,
            };
            write_frame(&mut writer, &frame).await?;
        }
        Ok(())
    };
    let receive = async {
        while let Some(frame) = read_frame(&mut reader).await? {
            if frame.payload.is_empty() {
                continue;
            }
            let frame = Frame {
                client_id: id,
                payload: frame.payload,
            };
            to_app
                .send(frame)
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "bridge closed"))?;
        }
        Ok(())
    };
    tokio::select! {
        result = send => result,
        result = receive => result,
        _ = closed => Ok(()),
    }
}

pub async fn mcp_proxy(path: PathBuf) -> io::Result<()> {
    let mut socket = match UnixStream::connect(&path).await {
        Ok(socket) => socket,
        Err(_) => return unavailable_mcp().await,
    };
    let (mut reader, mut writer) = socket.split();
    let stdin_to_socket = async {
        let mut stdin = BufReader::new(tokio::io::stdin());
        let mut line = String::new();
        loop {
            line.clear();
            if stdin.read_line(&mut line).await? == 0 {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            write_frame(
                &mut writer,
                &Frame {
                    client_id: 1,
                    payload: line.trim_end().as_bytes().to_vec(),
                },
            )
            .await?;
        }
        Ok::<_, io::Error>(())
    };
    let socket_to_stdout = async {
        let mut stdout = tokio::io::stdout();
        while let Some(frame) = read_frame(&mut reader).await? {
            stdout.write_all(&frame.payload).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
        Ok::<_, io::Error>(())
    };
    tokio::select! { result = stdin_to_socket => result, result = socket_to_stdout => result }
}

async fn unavailable_mcp() -> io::Result<()> {
    let mut input = BufReader::new(tokio::io::stdin());
    let mut output = tokio::io::stdout();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).await? == 0 {
            break;
        }
        let request: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
        // A notification has no id and is never answered.
        if request.get("id").is_none() {
            continue;
        }
        let response = serde_json::json!({"jsonrpc":"2.0", "id":request.get("id").cloned().unwrap_or(serde_json::Value::Null), "error":{"code":-32000,"message":"RustGrid desktop application is not connected to its MCP bridge. Open RustGrid and enable AI agents for a remote connection."}});
        output.write_all(&serde_json::to_vec(&response)?).await?;
        output.write_all(b"\n").await?;
        output.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!(
            "rustgrid-mcp-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[tokio::test]
    async fn framing_handles_split_reads_and_multiple_frames() {
        let (mut writer, mut reader) = tokio::io::duplex(128);
        let send = tokio::spawn(async move {
            let first = Frame {
                client_id: 9,
                payload: b"first".to_vec(),
            };
            let second = Frame {
                client_id: 3,
                payload: b"second".to_vec(),
            };
            let mut bytes = Vec::new();
            bytes.push(PROTOCOL_VERSION);
            bytes.extend_from_slice(&first.client_id.to_be_bytes());
            bytes.extend_from_slice(&(first.payload.len() as u32).to_be_bytes());
            bytes.extend_from_slice(&first.payload);
            for chunk in bytes.chunks(2) {
                writer.write_all(chunk).await.unwrap();
            }
            write_frame(&mut writer, &second).await.unwrap();
        });
        assert_eq!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame {
                client_id: 9,
                payload: b"first".to_vec()
            })
        );
        assert_eq!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame {
                client_id: 3,
                payload: b"second".to_vec()
            })
        );
        send.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_oversize_and_unknown_version() {
        let (mut writer, mut reader) = tokio::io::duplex(32);
        writer
            .write_all(&[PROTOCOL_VERSION, 0, 0, 0, 1, 0, 0x10, 0, 1])
            .await
            .unwrap();
        assert_eq!(
            read_frame(&mut reader).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let (mut writer, mut reader) = tokio::io::duplex(32);
        writer
            .write_all(&[99, 0, 0, 0, 1, 0, 0, 0, 0])
            .await
            .unwrap();
        assert_eq!(
            read_frame(&mut reader).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn socket_path_is_private_and_live_socket_is_not_stolen() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bridge.sock");
        let listener = UnixListener::bind(&path).unwrap();
        assert_eq!(
            prepare_socket_path(&path).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        drop(listener);
        std::fs::remove_file(&path).unwrap();
        drop(UnixListener::bind(&path).unwrap());
        prepare_socket_path(&path).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn refuses_symlink_socket() {
        let dir = scratch();
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target");
        std::fs::write(&target, b"safe").unwrap();
        let path = dir.join("socket");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert_eq!(
            prepare_socket_path(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(std::fs::read(target).unwrap(), b"safe");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
