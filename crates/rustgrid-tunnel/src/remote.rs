//! Start `rustgrid-server` on another machine through the system OpenSSH client and hand back its
//! stdin/stdout.
//!
//! The system client (rather than russh) is what makes `~/.ssh/config` aliases, the agent, jump
//! hosts and hardware keys work. Everything happens inside one `ssh` run, so the user
//! authenticates once: the remote script reports its platform, is told which program to start,
//! receives that program if it is not installed yet, and then replaces itself with it.

use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Error as IoError, ErrorKind, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustgrid_core::{Error, RemoteOptions, Result};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

/// The server's first line on stdout starts with this; the rest identifies its version.
pub const BANNER_PREFIX: &str = "RUSTGRID_RPC ";

const PROBE: &str = "RUSTGRID_PROBE ";
const UPLOAD: &str = "RUSTGRID_UPLOAD";
const MISSING: &str = "RUSTGRID_MISSING";
const SECRET_ENV: &str = "RUSTGRID_SSH_ASKPASS_SECRET";

/// Login scripts may print before the server speaks; more than this is not a login message.
const MAX_NOISE: usize = 256 * 1024;
const STDERR_TAIL: usize = 4096;
const UPLOAD_CHUNK: usize = 64 * 1024;
/// How long an upload or the starting server may go without making progress.
const STALL: Duration = Duration::from_secs(60);

/// Runs on the remote host as `sh -c '...'`. The user's login shell parses that line first and may
/// be bash, csh or fish, so the script must stay on one line and contain no single quote,
/// backslash or exclamation mark (a test checks this).
///
/// It reads three lines: a program, its size and the mode (`stdio` or `bridge`). Size `-` means the program is a path the user
/// chose; otherwise it is a file name under `~/.rustgrid_server`, installed from the next `size`
/// bytes when missing (size 0: there is nothing to install it from).
const SCRIPT: &str = concat!(
    r#"echo "RUSTGRID_PROBE $(uname -s) $(uname -m)"; "#,
    r#"IFS= read -r file; IFS= read -r size; IFS= read -r mode; case "$mode" in stdio|bridge) ;; *) exit 1;; esac; "#,
    r#"if [ "$size" = - ]; then "#,
    r#"case "$file" in "~/"*) file="$HOME/${file#??}";; /*) ;; *) file="$HOME/$file";; esac; "#,
    r#"if [ "$mode" = bridge ]; then dir="$HOME/.rustgrid_server"; mkdir -p "$dir" && chmod 700 "$dir" || exit 1; "#,
    r#"if [ -e "$dir/rustgrid-mcp" ] || [ -L "$dir/rustgrid-mcp" ]; then [ -L "$dir/rustgrid-mcp" ] || exit 1; fi; "#,
    r#"tmp_link="$dir/.rustgrid-mcp.$$"; ln -s "$file" "$tmp_link" && mv -fT "$tmp_link" "$dir/rustgrid-mcp" || exit 1; fi; exec "$file" "$mode"; fi; "#,
    r#"umask 077; dir="$HOME/.rustgrid_server"; "#,
    r#"mkdir -p "$dir" && chmod 700 "$dir" || exit 1; "#,
    r#"if [ -x "$dir/$file" ]; then target="$dir/$file"; "#,
    r#"else "#,
    r#"if [ "$size" = 0 ]; then echo RUSTGRID_MISSING; exit 1; fi; "#,
    r#"tmp=".upload.$$"; trap "rm -f $tmp" EXIT; trap "exit 1" HUP INT TERM; "#,
    r#"echo RUSTGRID_UPLOAD; head -c "$size" > "$tmp" || exit 1; "#,
    r#"[ "$(wc -c < "$tmp")" -eq "$size" ] || exit 1; "#,
    r#"chmod 700 "$tmp" && mv -f "$tmp" "$dir/$file" || exit 1; target="$dir/$file"; "#,
    r#"trap - EXIT HUP INT TERM; fi; "#,
    r#"if [ "$mode" = bridge ]; then if [ -e "$dir/rustgrid-mcp" ] || [ -L "$dir/rustgrid-mcp" ]; then [ -L "$dir/rustgrid-mcp" ] || exit 1; fi; "#,
    r#"tmp_link="$dir/.rustgrid-mcp.$$"; ln -s "$target" "$tmp_link" && mv -fT "$tmp_link" "$dir/rustgrid-mcp" || exit 1; fi; exec "$target" "$mode""#,
);

/// A running remote server.
pub struct RemoteStream {
    /// Positioned right after the banner line.
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The banner line without [`BANNER_PREFIX`].
    pub banner: String,
    pub guard: RemoteGuard,
}

/// Owns the `ssh` process; dropping it ends the process and, with it, the remote server.
pub struct RemoteGuard {
    _child: Child,
    stderr: Arc<Mutex<Vec<u8>>>,
}

impl RemoteGuard {
    /// The end of what `ssh` and the remote program wrote to stderr.
    pub fn last_error(&self) -> Option<String> {
        let bytes = self.stderr.lock().unwrap_or_else(PoisonError::into_inner);
        let text = String::from_utf8_lossy(&bytes).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

/// Start the server on the host in `options`, installing the matching
/// `rustgrid-server-linux-<arch>` from `binary_dirs` when the host does not have it yet.
pub async fn open(
    options: &RemoteOptions,
    binary_dirs: &[PathBuf],
    version: &str,
    connect_timeout: Duration,
) -> Result<RemoteStream> {
    open_with_mode(
        "ssh".into(),
        options,
        binary_dirs,
        version,
        connect_timeout,
        "stdio",
    )
    .await
}

#[cfg(test)]
async fn open_with(
    program: OsString,
    options: &RemoteOptions,
    binary_dirs: &[PathBuf],
    version: &str,
    connect_timeout: Duration,
) -> Result<RemoteStream> {
    open_with_mode(
        program,
        options,
        binary_dirs,
        version,
        connect_timeout,
        "stdio",
    )
    .await
}

pub async fn open_bridge(
    options: &RemoteOptions,
    binary_dirs: &[PathBuf],
    version: &str,
    connect_timeout: Duration,
) -> Result<RemoteStream> {
    open_with_mode(
        "ssh".into(),
        options,
        binary_dirs,
        version,
        connect_timeout,
        "bridge",
    )
    .await
}

async fn open_with_mode(
    program: OsString,
    options: &RemoteOptions,
    binary_dirs: &[PathBuf],
    version: &str,
    connect_timeout: Duration,
    mode: &str,
) -> Result<RemoteStream> {
    // These may come from an imported file, and `ssh` would read a leading dash as an option.
    if options.host.is_empty() || !is_plain(&options.host) || !is_plain(&options.username) {
        return Err(Error::Connection("invalid SSH host or username".into()));
    }
    if options.server_path.chars().any(char::is_control) {
        return Err(Error::Connection("invalid server program path".into()));
    }

    let mut child = ssh(&program, options, connect_timeout)
        .await?
        .spawn()
        .map_err(|error| Error::Connection(format!("could not start ssh: {error}")))?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(Error::Connection("could not open the ssh pipes".into()));
    };
    let guard = RemoteGuard {
        _child: child,
        stderr: Arc::default(),
    };
    tokio::spawn(keep_tail(stderr, guard.stderr.clone()));

    let mut start = Startup {
        reader: BufReader::new(stdout),
        writer: stdin,
        noise: 0,
    };
    match start
        .run(options, binary_dirs, version, connect_timeout, mode)
        .await
    {
        Ok(banner) => Ok(RemoteStream {
            reader: Box::new(start.reader),
            writer: Box::new(start.writer),
            banner,
            guard,
        }),
        Err(Failure::Missing { os, arch }) => Err(Error::RemoteServerMissing { os, arch }),
        Err(Failure::Io(error)) => {
            // The explanation travels on another pipe than the end of file that got us here.
            tokio::time::sleep(Duration::from_millis(100)).await;
            Err(Error::Connection(
                guard.last_error().unwrap_or_else(|| error.to_string()),
            ))
        }
    }
}

fn is_plain(value: &str) -> bool {
    !value.starts_with('-') && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn command(program: &OsString) -> Command {
    let mut command = Command::new(program);
    command
        .env_remove(SECRET_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // CREATE_NO_WINDOW: no console flashes up behind the app.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
}

/// The options that select the target, shared by the real run and the configuration query.
fn target(options: &RemoteOptions) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if let Some(port) = options.port {
        args.extend(["-p".into(), port.to_string().into()]);
    }
    if !options.username.is_empty() {
        args.extend(["-l".into(), options.username.as_str().into()]);
    }
    if !options.key_path.is_empty() {
        args.extend(["-i".into(), options.key_path.as_str().into()]);
        args.push("-oIdentitiesOnly=yes".into());
    }
    args
}

/// The command that runs [`SCRIPT`] on the host. For options given twice `ssh` keeps the first, and
/// command-line options win over the user's configuration.
async fn ssh(
    program: &OsString,
    options: &RemoteOptions,
    connect_timeout: Duration,
) -> Result<Command> {
    let target = target(options);
    let mut command = command(program);
    command.args(&target).args([
        "-T",
        "-C",
        "-oRemoteCommand=none",
        "-oClearAllForwardings=yes",
        "-oServerAliveInterval=15",
        "-oServerAliveCountMax=3",
        // Keeps legal banners out of stderr, which is reported as the reason of a failure.
        "-oLogLevel=ERROR",
    ]);
    command.arg(format!(
        "-oConnectTimeout={}",
        connect_timeout.as_secs().max(1)
    ));
    if asks_about_new_hosts(program, &target, &options.host).await {
        // Nobody can answer the question here. A changed key is still refused.
        command.arg("-oStrictHostKeyChecking=accept-new");
    }
    if options.secret.is_empty() {
        command.arg("-oBatchMode=yes");
    } else {
        // `ssh` runs this very program to ask for the password; see `run_askpass`.
        command
            .args(["-oBatchMode=no", "-oNumberOfPasswordPrompts=1"])
            .env(
                "SSH_ASKPASS",
                std::env::current_exe().map_err(Error::other)?,
            )
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(SECRET_ENV, &options.secret);
        if std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", ":0");
        }
    }
    command
        .arg("--")
        .arg(&options.host)
        .arg(format!("sh -c '{SCRIPT}'"))
        .stdin(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// Whether the user's configuration leaves unknown host keys to an interactive question. Stricter
/// settings must not be overridden.
async fn asks_about_new_hosts(program: &OsString, target: &[OsString], host: &str) -> bool {
    let mut query = command(program);
    query.args(target).args(["-G", "--", host]);
    let Ok(Ok(output)) = timeout(Duration::from_secs(10), query.output()).await else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        line.trim()
            .eq_ignore_ascii_case("stricthostkeychecking ask")
    })
}

async fn keep_tail(mut stderr: ChildStderr, tail: Arc<Mutex<Vec<u8>>>) {
    let mut buffer = [0; 1024];
    while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend_from_slice(&buffer[..read]);
        let excess = tail.len().saturating_sub(STDERR_TAIL);
        tail.drain(..excess);
    }
}

enum Failure {
    Missing { os: String, arch: String },
    Io(IoError),
}

impl From<IoError> for Failure {
    fn from(error: IoError) -> Self {
        Self::Io(error)
    }
}

/// The dialogue with [`SCRIPT`].
struct Startup {
    reader: BufReader<ChildStdout>,
    writer: ChildStdin,
    noise: usize,
}

impl Startup {
    async fn run(
        &mut self,
        options: &RemoteOptions,
        binary_dirs: &[PathBuf],
        version: &str,
        connect_timeout: Duration,
        mode: &str,
    ) -> std::result::Result<String, Failure> {
        let platform = self.expect(&[PROBE], connect_timeout).await?;
        let mut platform = platform[PROBE.len()..].split_whitespace();
        let os = platform.next().unwrap_or_default().to_owned();
        let arch = platform.next().unwrap_or_default().to_owned();

        if !options.server_path.is_empty() {
            self.send(format!("{}\n-\n{mode}\n", options.server_path).as_bytes())
                .await?;
            return self.banner().await;
        }

        let binary = local_binary(&os, &arch, binary_dirs).await?;
        let file = match &binary {
            Some(bytes) => {
                // Names the build, so a rebuilt server of the same version is installed again.
                let mut hash = DefaultHasher::new();
                bytes.hash(&mut hash);
                format!("rustgrid-server-{version}-{:016x}", hash.finish())
            }
            None => format!("rustgrid-server-{version}"),
        };
        let bytes = binary.unwrap_or_default();
        self.send(format!("{file}\n{}\n{mode}\n", bytes.len()).as_bytes())
            .await?;
        let answer = self
            .expect(&[BANNER_PREFIX, UPLOAD, MISSING], STALL)
            .await?;
        if let Some(banner) = answer.strip_prefix(BANNER_PREFIX) {
            return Ok(banner.to_owned());
        }
        if answer.starts_with(MISSING) {
            return Err(Failure::Missing { os, arch });
        }
        for chunk in bytes.chunks(UPLOAD_CHUNK) {
            self.send(chunk).await?;
        }
        self.banner().await
    }

    async fn banner(&mut self) -> std::result::Result<String, Failure> {
        let line = self.expect(&[BANNER_PREFIX], STALL).await?;
        Ok(line[BANNER_PREFIX.len()..].to_owned())
    }

    async fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        timeout(STALL, async {
            self.writer.write_all(bytes).await?;
            self.writer.flush().await
        })
        .await?
    }

    /// The next line that starts with one of `prefixes`, skipping what login scripts print.
    async fn expect(&mut self, prefixes: &[&str], limit: Duration) -> std::io::Result<String> {
        timeout(limit, async {
            loop {
                let mut line = Vec::new();
                let left = (MAX_NOISE - self.noise) as u64;
                self.noise += (&mut self.reader)
                    .take(left)
                    .read_until(b'\n', &mut line)
                    .await?;
                if self.noise >= MAX_NOISE {
                    return Err(IoError::new(
                        ErrorKind::InvalidData,
                        "the host prints too much before the server starts",
                    ));
                }
                if line.is_empty() {
                    return Err(IoError::new(
                        ErrorKind::UnexpectedEof,
                        "ssh ended before the server started",
                    ));
                }
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end();
                if prefixes.iter().any(|prefix| line.starts_with(prefix)) {
                    return Ok(line.to_owned());
                }
            }
        })
        .await?
    }
}

/// The server program this installation carries for a platform.
async fn local_binary(os: &str, arch: &str, dirs: &[PathBuf]) -> std::io::Result<Option<Vec<u8>>> {
    let arch = match arch {
        "x86_64" | "amd64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => return Ok(None),
    };
    if os != "Linux" {
        return Ok(None);
    }
    let name = format!("rustgrid-server-linux-{arch}");
    let Some(path) = dirs.iter().map(|dir| dir.join(&name)).find(|p| p.is_file()) else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || std::fs::read(path))
        .await?
        .map(Some)
}

/// `ssh` asks for passwords by running the program in `SSH_ASKPASS`, which [`open`] sets to this
/// executable. Returns whether this process is such a helper; it has then answered and must exit.
///
/// The secret travels only through the environment of that `ssh` process, never on a command line.
pub fn run_askpass() -> bool {
    let Some(secret) = std::env::var_os(SECRET_ENV) else {
        return false;
    };
    let prompt = std::env::args_os().nth(1).unwrap_or_default();
    if !is_secret_prompt(&prompt.to_string_lossy()) {
        std::process::exit(1);
    }
    let _ = writeln!(std::io::stdout(), "{}", secret.to_string_lossy());
    true
}

/// Host key questions and one-time codes come the same way and must not get the password.
fn is_secret_prompt(prompt: &str) -> bool {
    let prompt = prompt.to_lowercase();
    prompt.contains("password") || prompt.contains("passphrase")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_survives_every_login_shell() {
        assert!(!SCRIPT.contains(['\'', '\\', '!', '\n']));
        for word in [PROBE, UPLOAD, MISSING] {
            assert!(SCRIPT.contains(word));
        }
    }

    #[test]
    fn askpass_only_answers_password_prompts() {
        assert!(is_secret_prompt("user@host's password: "));
        assert!(is_secret_prompt("Enter passphrase for key '/k': "));
        assert!(!is_secret_prompt(
            "Are you sure you want to continue connecting (yes/no)?"
        ));
        assert!(!is_secret_prompt("Verification code: "));
    }

    #[tokio::test]
    async fn hosts_that_look_like_options_are_refused() {
        for (host, username) in [
            ("", ""),
            ("-oProxyCommand=touch /tmp/x", ""),
            ("a b", ""),
            ("a\nb", ""),
            ("host", "-lroot"),
        ] {
            let options = RemoteOptions {
                host: host.into(),
                username: username.into(),
                ..Default::default()
            };
            // The program does not exist, so any other error would mean the check was passed.
            let result = open_with("/nonexistent".into(), &options, &[], "1", STALL).await;
            let error = result.err().unwrap().to_string();
            assert_eq!(error, "invalid SSH host or username");
        }
    }

    #[tokio::test]
    async fn later_options_do_not_defeat_password_login() {
        let mut options = RemoteOptions {
            host: "host".into(),
            ..Default::default()
        };
        let batch_modes = async |options: &RemoteOptions| -> Vec<String> {
            let command = ssh(&"/nonexistent".into(), options, STALL).await.unwrap();
            let args = command.as_std().get_args();
            args.map(|arg| arg.to_string_lossy().into_owned())
                .filter(|arg| arg.contains("BatchMode") || arg.contains("s3cret"))
                .collect()
        };
        assert_eq!(batch_modes(&options).await, ["-oBatchMode=yes"]);
        options.secret = "s3cret".into();
        assert_eq!(batch_modes(&options).await, ["-oBatchMode=no"]);
    }

    /// The real script, run by a stand-in for `ssh` that executes the remote command locally.
    #[cfg(unix)]
    mod local_host {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::sync::atomic::{AtomicU32, Ordering};

        use super::*;

        /// Repeats its input, so the stream can be tested behind the banner.
        const SERVER: &str = "#!/bin/sh\necho \"RUSTGRID_RPC 1 test $1\"\nexec cat\n";

        struct Host(PathBuf);

        impl Host {
            fn new(login_script: &str) -> Self {
                static NEXT: AtomicU32 = AtomicU32::new(0);
                let root = std::env::temp_dir().join(format!(
                    "rustgrid-ssh-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                fs::create_dir_all(root.join("home")).unwrap();
                fs::create_dir_all(root.join("local")).unwrap();
                let ssh = format!(
                    "#!/bin/sh\nfor a; do [ \"$a\" = -G ] && exit 0; done\n\
                     while [ \"$1\" != -- ]; do shift; done\nshift 2\n\
                     export HOME='{}'\n{login_script}\nexec sh -c \"$1\"\n",
                    root.join("home").display()
                );
                write_program(&root.join("ssh"), ssh.as_bytes());
                Self(root)
            }

            fn carry(&self, binary: &[u8]) {
                for arch in ["x86_64", "aarch64"] {
                    let name = format!("rustgrid-server-linux-{arch}");
                    fs::write(self.0.join("local").join(name), binary).unwrap();
                }
            }

            async fn open(&self, server_path: &str) -> Result<RemoteStream> {
                self.open_mode(server_path, "stdio").await
            }

            async fn open_mode(&self, server_path: &str, mode: &str) -> Result<RemoteStream> {
                let options = RemoteOptions {
                    host: "host".into(),
                    server_path: server_path.into(),
                    ..Default::default()
                };
                let dirs = [self.0.join("local")];
                open_with_mode(self.0.join("ssh").into(), &options, &dirs, "9", STALL, mode).await
            }

            fn installed(&self) -> Vec<PathBuf> {
                fs::read_dir(self.0.join("home/.rustgrid_server"))
                    .map(|dir| dir.map(|entry| entry.unwrap().path()).collect())
                    .unwrap_or_default()
            }
        }

        impl Drop for Host {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        fn write_program(path: &Path, content: &[u8]) {
            fs::write(path, content).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }

        async fn echoes(stream: &mut RemoteStream) {
            stream.writer.write_all(b"\0ping\n").await.unwrap();
            stream.writer.flush().await.unwrap();
            let mut answer = [0; 6];
            stream.reader.read_exact(&mut answer).await.unwrap();
            assert_eq!(&answer, b"\0ping\n");
        }

        #[tokio::test]
        async fn installs_once_and_reuses_the_program() {
            let host = Host::new("echo Welcome; echo; echo RUSTGRID is not a prefix");
            // Several megabytes, so the upload does not fit the pipes.
            let mut binary = SERVER.as_bytes().to_vec();
            binary.resize(5_000_000, b'\n');
            host.carry(&binary);
            let mut stream = host.open("").await.unwrap();
            assert_eq!(stream.banner, "1 test stdio");
            echoes(&mut stream).await;

            let installed = host.installed();
            assert_eq!(installed.len(), 1, "{installed:?}");
            assert_eq!(fs::read(&installed[0]).unwrap(), binary);
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&installed[0]), 0o700);
            assert_eq!(mode(installed[0].parent().unwrap()), 0o700);

            let before = fs::metadata(&installed[0]).unwrap().modified().unwrap();
            echoes(&mut host.open("").await.unwrap()).await;
            assert_eq!(host.installed(), installed);
            let after = fs::metadata(&installed[0]).unwrap().modified().unwrap();
            assert_eq!(before, after, "the second start must not upload again");
        }

        #[tokio::test]
        async fn reports_a_platform_without_a_program() {
            let host = Host::new("");
            let error = host.open("").await.err().unwrap();
            assert!(matches!(error, Error::RemoteServerMissing { os, arch }
                if os == "Linux" && !arch.is_empty() || os == "Darwin"));
        }

        #[tokio::test]
        async fn starts_a_program_the_user_chose() {
            let host = Host::new("");
            let program = host.0.join("home/my 'own' $server");
            write_program(&program, SERVER.as_bytes());
            for path in ["~/my 'own' $server", program.to_str().unwrap()] {
                echoes(&mut host.open(path).await.unwrap()).await;
            }
            assert!(host.installed().is_empty());
            let error = host.open("/no/such/server").await.err().unwrap();
            assert!(error.to_string().contains("/no/such/server"), "{error}");
        }

        #[tokio::test]
        async fn bridge_installs_and_refreshes_the_stable_link_while_stdio_stays_unchanged() {
            let host = Host::new("");
            host.carry(SERVER.as_bytes());
            let home = host.0.join("home");
            let stdio = host.open("").await.unwrap();
            assert_eq!(stdio.banner, "1 test stdio");
            assert!(!home.join(".rustgrid_server/rustgrid-mcp").exists());
            drop(stdio);

            let first = host.open_mode("", "bridge").await.unwrap();
            assert_eq!(first.banner, "1 test bridge");
            let link = home.join(".rustgrid_server/rustgrid-mcp");
            let original = fs::read_link(&link).unwrap();
            assert!(original.is_absolute());
            std::os::unix::fs::symlink("/stale/server", &link).unwrap_err();
            drop(first);
            fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink("/stale/server", &link).unwrap();
            let refreshed = host.open_mode("", "bridge").await.unwrap();
            assert_eq!(refreshed.banner, "1 test bridge");
            assert_eq!(fs::read_link(&link).unwrap(), original);
            drop(refreshed);
        }

        #[tokio::test]
        async fn bridge_refuses_a_non_symlink_stable_link_and_uses_absolute_chosen_path() {
            let host = Host::new("");
            let dir = host.0.join("home/.rustgrid_server");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("rustgrid-mcp"), b"user data").unwrap();
            let error = host.open_mode("", "bridge").await.err().unwrap();
            assert!(!error.to_string().is_empty());
            assert_eq!(fs::read(dir.join("rustgrid-mcp")).unwrap(), b"user data");

            fs::remove_file(dir.join("rustgrid-mcp")).unwrap();
            let chosen = host.0.join("home/chosen server");
            write_program(&chosen, SERVER.as_bytes());
            let stream = host
                .open_mode(chosen.to_str().unwrap(), "bridge")
                .await
                .unwrap();
            assert_eq!(stream.banner, "1 test bridge");
            assert_eq!(fs::read_link(dir.join("rustgrid-mcp")).unwrap(), chosen);
        }

        #[tokio::test]
        async fn a_truncated_upload_is_not_installed() {
            let host = Host::new("");
            let mut child = std::process::Command::new("sh")
                .args(["-c", SCRIPT])
                .env("HOME", host.0.join("home"))
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(b"program\n1000\nshort").unwrap();
            drop(stdin);
            assert!(!child.wait().unwrap().success());
            assert!(host.installed().is_empty(), "{:?}", host.installed());
        }

        #[tokio::test]
        async fn failures_carry_what_ssh_said() {
            let host = Host::new("echo Permission denied >&2; exit 255");
            let error = host.open("").await.err().unwrap();
            assert!(matches!(error, Error::Connection(text) if text == "Permission denied"));
        }
    }
}
