//! Framing shared by the Unix server socket and the desktop SSH bridge.

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTOCOL_VERSION: u8 = 1;
pub const MAX_FRAME: usize = 1_048_576;
const HEADER_LEN: usize = 9;

/// What the bridge says on stderr when another application takes its socket over. Reconnecting then
/// would only take it back, and so on for ever.
pub const REPLACED: &str = "another RustGrid is now serving the agents on this host";

/// One MCP message belonging to one agent. Empty payloads are disconnect markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub client_id: u32,
    pub payload: Vec<u8>,
}

/// The next frame, or `None` at the end. Not cancel safe: it must not be a `select!` branch, or
/// a frame cut in two loses its first half.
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
    let client_id = u32::from_be_bytes(header[1..5].try_into().expect("fixed header"));
    let length = u32::from_be_bytes(header[5..9].try_into().expect("fixed header")) as usize;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn framing_handles_split_reads_and_caps_lengths() {
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let send = tokio::spawn(async move {
            for byte in [PROTOCOL_VERSION, 0, 0, 0, 7, 0, 0, 0, 2, b'o', b'k'] {
                writer.write_all(&[byte]).await.unwrap();
            }
        });
        assert_eq!(
            read_frame(&mut reader).await.unwrap(),
            Some(Frame {
                client_id: 7,
                payload: b"ok".to_vec()
            })
        );
        send.await.unwrap();

        let (mut writer, mut reader) = tokio::io::duplex(16);
        writer
            .write_all(&[PROTOCOL_VERSION, 0, 0, 0, 1, 0, 0x10, 0, 1])
            .await
            .unwrap();
        assert_eq!(
            read_frame(&mut reader).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
