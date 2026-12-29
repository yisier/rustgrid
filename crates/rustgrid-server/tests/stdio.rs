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
