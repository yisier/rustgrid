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
    // The notification must not be answered: the output below is a single response.
    let requests = [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
    ];
    writeln!(child.stdin.as_mut().unwrap(), "{}", requests.join("\n")).unwrap();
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
        io::{BufRead, BufReader, Read, Write},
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
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut banner = String::new();
    stdout.read_line(&mut banner).unwrap();
    assert_eq!(
        banner,
        format!(
            "{}{}\n",
            rustgrid_remote::BANNER_PREFIX,
            rustgrid_remote::banner()
        )
    );
    let first = receive(&mut stdout);
    let second = receive(&mut stdout);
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

    // An agent that leaves is reported with an empty message, and the application can close one.
    drop(client_a);
    assert_eq!(receive(&mut stdout), (id_a, Vec::new()));
    let mut close = vec![1];
    close.extend_from_slice(&id_b.to_be_bytes());
    close.extend_from_slice(&0u32.to_be_bytes());
    stdin.write_all(&close).unwrap();
    stdin.flush().unwrap();
    assert_eq!(client_b.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(receive(&mut stdout), (id_b, Vec::new()));

    // An agent that never reads is disconnected and does not hold up the others.
    let stuck = UnixStream::connect(&socket_path).unwrap();
    let mut other = UnixStream::connect(&socket_path).unwrap();
    other
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    send(&mut stuck.try_clone().unwrap(), b"stuck");
    let (stuck_id, _) = receive(&mut stdout);
    send(&mut other, b"other");
    let (other_id, _) = receive(&mut stdout);
    let mut frame = |id: u32, payload: &[u8]| {
        let mut bytes = vec![1];
        bytes.extend_from_slice(&id.to_be_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(payload);
        stdin.write_all(&bytes).unwrap();
        stdin.flush().unwrap();
    };
    let large = vec![b'x'; 512 * 1024];
    for _ in 0..80 {
        frame(stuck_id, &large);
    }
    frame(other_id, b"still here");
    assert_eq!(receive(&mut other).1, b"still here");
    assert_eq!(receive(&mut stdout), (stuck_id, Vec::new()));
    drop(other);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(home).unwrap();
}

/// After a network cut the old bridge may outlive its application, so a new one takes over.
#[cfg(unix)]
#[test]
fn a_new_bridge_replaces_one_that_still_runs() {
    use std::{
        io::{BufRead, BufReader, Read},
        os::unix::net::UnixStream,
    };
    let home = std::env::temp_dir().join(format!("rustgrid-mcp-replace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let start = || {
        let mut child = server()
            .arg("bridge")
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdout.read_line(&mut line).unwrap();
        assert!(line.starts_with(rustgrid_remote::BANNER_PREFIX), "{line}");
        (child, stdout)
    };
    let (mut old, _old_stdout) = start();
    let (mut new, _new_stdout) = start();
    // `wait` would close the input, which ends a bridge normally.
    let _input = old.stdin.take();
    assert!(!old.wait().unwrap().success());
    let mut error = String::new();
    old.stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(error.contains(rustgrid_remote::bridge::REPLACED), "{error}");
    let socket = home.join(".rustgrid_server/rustgrid-mcp.sock");
    UnixStream::connect(&socket).expect("the old bridge must leave the new socket alone");
    drop(new.stdin.take());
    assert!(new.wait().unwrap().success());
    assert!(!socket.exists());
    std::fs::remove_dir_all(home).unwrap();
}

#[cfg(unix)]
#[test]
fn an_agent_process_ends_with_the_application() {
    use std::{io::Write, thread, time::Duration};
    let home = std::env::temp_dir().join(format!("rustgrid-mcp-end-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let start = |mode: &str| {
        server()
            .arg(mode)
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut bridge = start("bridge");
    let mut stdout = BufReader::new(bridge.stdout.take().unwrap());
    stdout.read_line(&mut String::new()).unwrap();
    let mut agent = start("mcp");
    // The agent keeps its input open, as one waiting for an answer does.
    let mut input = agent.stdin.take().unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":1,"method":"ping"}}"#).unwrap();
    // A frame reaching the bridge proves the agent is connected.
    stdout.read_exact(&mut [0u8; 1]).unwrap();
    drop(bridge.stdin.take());
    assert!(bridge.wait().unwrap().success());
    let ended = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        agent.try_wait().unwrap().is_some()
    });
    if !ended {
        agent.kill().unwrap();
    }
    assert!(ended, "the agent process outlived the application");
    std::fs::remove_dir_all(home).unwrap();
}
