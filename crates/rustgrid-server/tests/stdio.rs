//! The built binary's process contract. The protocol itself is covered in `rustgrid-remote`.

use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rustgrid-server"))
}

#[test]
fn announces_itself_and_exits_when_stdin_closes() {
    let mut child = server()
        .arg("stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(
        line,
        format!("RUSTGRID_RPC {}\n", rustgrid_remote::banner())
    );
    drop(child.stdin.take());
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    assert!(child.wait().unwrap().success());
}

#[test]
fn reports_its_version_and_rejects_unknown_modes() {
    let version = server().arg("--version").output().unwrap();
    let text = String::from_utf8(version.stdout).unwrap();
    assert_eq!(
        text.trim(),
        format!("rustgrid-server {}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(server().output().unwrap().status.code(), Some(2));
}

#[cfg(unix)]
#[test]
fn mcp_reports_disconnected_application_without_waiting() {
    let home = std::env::temp_dir().join(format!("rustgrid-mcp-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let mut child = server()
        .arg("mcp")
        .env("HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    writeln!(
        child.stdin.as_mut().unwrap(),
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize"}}"#
    )
    .unwrap();
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["id"], 1);
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("desktop application is not connected")
    );
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn bridge_uses_private_socket_and_cleans_it_on_stdin_eof() {
    use std::{os::unix::fs::PermissionsExt, thread, time::Duration};
    let home = std::env::temp_dir().join(format!("rustgrid-mcp-bridge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let dir = home.join(".rustgrid_server");
    let socket = dir.join("rustgrid-mcp.sock");
    let mut child = server()
        .arg("bridge")
        .env("HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(socket.exists());
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert!(!socket.exists());
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn bridge_routes_two_agent_clients_by_id() {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        thread,
        time::Duration,
    };
    let home = std::env::temp_dir().join(format!("rustgrid-mcp-mux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let socket_path = home.join(".rustgrid_server/rustgrid-mcp.sock");
    let mut child = server()
        .arg("bridge")
        .env("HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if socket_path.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let mut client_a = loop {
        match UnixStream::connect(&socket_path) {
            Ok(stream) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("could not connect to bridge socket: {error}"),
        }
    };
    let mut client_b = UnixStream::connect(&socket_path).unwrap();
    client_a
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client_b
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    fn send(client: &mut UnixStream, payload: &[u8]) {
        client.write_all(&[1, 0, 0, 0, 0]).unwrap();
        client
            .write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        client.write_all(payload).unwrap();
    }
    fn receive(reader: &mut impl Read) -> (u32, Vec<u8>) {
        let mut header = [0; 9];
        reader.read_exact(&mut header).unwrap();
        let len = u32::from_be_bytes(header[5..9].try_into().unwrap()) as usize;
        let mut payload = vec![0; len];
        reader.read_exact(&mut payload).unwrap();
        (
            u32::from_be_bytes(header[1..5].try_into().unwrap()),
            payload,
        )
    }
    send(&mut client_a, b"agent-a");
    send(&mut client_b, b"agent-b");
    let stdout = child.stdout.as_mut().unwrap();
    let first = receive(stdout);
    let second = receive(stdout);
    let (id_a, id_b) = if first.1 == b"agent-a" {
        assert_eq!(second.1, b"agent-b");
        (first.0, second.0)
    } else {
        assert_eq!(first.1, b"agent-b");
        assert_eq!(second.1, b"agent-a");
        (second.0, first.0)
    };
    let stdin = child.stdin.as_mut().unwrap();
    for (id, payload) in [(id_b, b"reply-b".as_slice()), (id_a, b"reply-a".as_slice())] {
        stdin.write_all(&[1]).unwrap();
        stdin.write_all(&id.to_be_bytes()).unwrap();
        stdin
            .write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        stdin.write_all(payload).unwrap();
        stdin.flush().unwrap();
    }
    assert_eq!(receive(&mut client_a).1, b"reply-a");
    assert_eq!(receive(&mut client_b).1, b"reply-b");
    drop(client_a);
    drop(client_b);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(home).unwrap();
}
