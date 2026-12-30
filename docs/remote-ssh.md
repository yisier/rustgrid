# Remote server over SSH

## What it does

A connection can run its database driver on a Linux host instead of on your computer. RustGrid
starts a small headless program, `rustgrid-server`, on that host through the system `ssh` client
and talks to it over the SSH session. The database address, SQLite file path and certificate paths
resolve on the remote host.

This differs from the existing SSH tunnel. A tunnel only forwards a TCP port: the driver still runs
locally and the database connection still originates from your computer. With a remote server, the
driver runs on the host, so it reaches databases that only that host can see.

## Requirements

- Local: an OpenSSH client (`ssh` on the PATH).
- Remote: Linux x86_64 or aarch64 with `sh`. No root access, no internet access and no open ports
  other than SSH are needed.

## Set up a connection

1. Open the connection form and turn on **Run on a remote server (SSH)** on the first page.
2. Enter the database settings as usual, as seen from the remote host.
3. Open the **Remote Server** tab that appeared and enter the SSH host, user and authentication
   details.
4. Connect. On first use the program is copied to the remote host (see below).

## Share one server between connections

A workspace can hold the SSH settings, so its connections do not repeat them:

1. Open **Manage workspaces**, edit the workspace and turn on **SSH server for this workspace**.
2. In a connection of that workspace, turn on **Run on a remote server (SSH)** and choose
   **From workspace …** in the **Remote Server** tab. A connection can always keep its own settings.

A change in the workspace applies to those connections the next time they connect. If the workspace's
SSH settings are turned off, they fail to connect instead of running on your computer. Deleting the
workspace copies its SSH settings into them.

## Authentication

RustGrid uses the same `ssh` client and configuration as your terminal:

- **SSH config alias**: a `Host` entry in `~/.ssh/config` supplies host, user, port and key.
- **SSH agent**: keys loaded in `ssh-agent` are used without a prompt.
- **Key file**: pass the private key path. Use a key with a passphrase if possible.
- **Password or key passphrase**: typed in the connection form. With *Remember password* on it is kept in
  RustGrid's encrypted secret store, never in the connection profile, and it is never sent to the
  remote program. The password of a workspace is always kept there.

The first connection to an unknown host records its key in `known_hosts`, unless your SSH
configuration is stricter. A host whose key changed is refused.

## Where the program lives

The program is placed at `~/.rustgrid_server` on the remote host, with mode `0700`. Only your user
can read or run it. Delete the file to remove it; RustGrid copies it again on the next connection.

## Red Hat and hardened hosts

Some Red Hat systems mount the home directory `noexec`, or run fapolicyd, which blocks execution
of unapproved binaries. In either case the program cannot start from `~/.rustgrid_server`.

- Ask an administrator to install the binary in a permitted location, for example
  `/usr/local/bin/rustgrid-server`.
- Enter that path in the **server program path** field of the connection.

## Build the server binary

The server is built as a static musl binary, so it runs on any Linux distribution:

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl -p rustgrid-server
cp target/x86_64-unknown-linux-musl/release/rustgrid-server rustgrid-server-linux-x86_64
```

On Debian or Ubuntu the musl C toolchain is provided by the `musl-tools` package. For aarch64, use
the `aarch64-unknown-linux-musl` target and rename the file `rustgrid-server-linux-aarch64`.

Place the renamed file next to the RustGrid executable, or in the `servers` folder of the
configuration directory. The release archives and the standalone release assets already include
both architectures.

## Limits

- ODBC engines (DB2, Dameng and others) are not in the portable build, because the static binary
  cannot load the ODBC manager.
- Exports, imports and backups read and write files on the local machine, not on the remote host.
- If the SSH link drops, running queries fail with a connection error. They are not retried. The
  next action opens a new link and re-opens the connection.
- The program and RustGrid must be the same version. The in-app updater also replaces the
  `rustgrid-server-linux-*` files that sit next to RustGrid; copies elsewhere, such as in the
  `servers` folder or installed by hand on the host, must be replaced by hand.
- The session does not survive a drop. Transactions open at the time of the drop are not resumed.
