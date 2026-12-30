//! A small bb8 connection pool over tiberius. `tiberius::Client` is `Send` but not `Sync`
//! and drives one request at a time, so every operation checks out a pooled client.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bb8::ManageConnection;
use std::time::Duration;

use tiberius::{Client, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

/// A tiberius client over a tokio TCP stream adapted to `futures::io`.
pub(crate) type SqlClient = Client<Compat<TcpStream>>;

/// Creates and validates SQL Server connections sharing one [`Config`].
#[derive(Clone, Debug)]
pub(crate) struct ConnectionManager {
    config: Config,
    /// SQL run on every new pooled connection (session initialization).
    init_sql: String,
    connect_timeout: Option<Duration>,
    /// Config that advertises `ENCRYPT_NOT_SUP` when `config` asks for the login-only TLS
    /// handshake. Set only while TLS/SSL is off: servers whose TLS is older than 1.2 (SQL Server
    /// 2008 R2 / 2012 without TLS 1.2 updates) cannot negotiate the login handshake with rustls
    /// and close the connection instead; retrying with this config sends the login in clear text
    /// like the explicit 高级 → 加密 → 不加密 option.
    plaintext_login: Option<Config>,
    /// Set once the plaintext retry succeeded, so later pooled connections skip the handshake the
    /// server already failed to negotiate.
    use_plaintext_login: Arc<AtomicBool>,
}

impl ConnectionManager {
    pub(crate) fn new(
        config: Config,
        init_sql: String,
        connect_timeout: Option<Duration>,
        plaintext_login: Option<Config>,
    ) -> Self {
        Self {
            config,
            init_sql,
            connect_timeout,
            plaintext_login,
            use_plaintext_login: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn connect_timeout(&self) -> Option<Duration> {
        self.connect_timeout
    }

    /// Open one connection with `config` and run the session initialization SQL.
    async fn open(&self, config: &Config) -> Result<SqlClient, tiberius::error::Error> {
        let tcp = TcpStream::connect(config.get_addr()).await?;
        tcp.set_nodelay(true)?;
        let mut client = Client::connect(config.clone(), tcp.compat_write()).await?;
        if !self.init_sql.trim().is_empty() {
            // Drain every result set so the connection is clean before it is pooled.
            client
                .simple_query(self.init_sql.clone())
                .await?
                .into_results()
                .await?;
        }
        Ok(client)
    }
}

impl ManageConnection for ConnectionManager {
    type Connection = SqlClient;
    type Error = tiberius::error::Error;

    async fn connect(&self) -> Result<Self::Connection, Self::Error> {
        let use_plaintext = self.use_plaintext_login.load(Ordering::Relaxed);
        let config = if use_plaintext {
            self.plaintext_login.as_ref().unwrap_or(&self.config)
        } else {
            &self.config
        };
        match self.open(config).await {
            Ok(client) => Ok(client),
            Err(error) => {
                let Some(plaintext_login) = self.plaintext_login.as_ref() else {
                    return Err(error);
                };
                if use_plaintext || !is_tls_handshake_error(&error) {
                    return Err(error);
                }
                // The login-only handshake failed: retry once without TLS in the login packet and
                // remember the result for the rest of this pool's connections.
                match self.open(plaintext_login).await {
                    Ok(client) => {
                        self.use_plaintext_login.store(true, Ordering::Relaxed);
                        Ok(client)
                    }
                    Err(retry_error) => Err(choose_retry_error(error, retry_error)),
                }
            }
        }
    }

    async fn is_valid(&self, conn: &mut Self::Connection) -> Result<(), Self::Error> {
        conn.simple_query("SELECT 1").await?.into_results().await?;
        Ok(())
    }

    fn has_broken(&self, _conn: &mut Self::Connection) -> bool {
        false
    }
}

/// Map the shared TLS options onto tiberius's encryption level.
///
/// SQL Server TLS-handshakes the login packet even with TLS "off" unless the client advertises
/// `ENCRYPT_NOT_SUP`. `skip_login_encryption` (the `sqlserver.encryption = none` option) asks for
/// exactly that, so a server whose TLS stack is too old for the bundled client — or a network path
/// that cuts the handshake — can still be reached. It only applies while TLS/SSL is off, and sends
/// the login in clear text.
pub(crate) fn encryption_level(
    mode: rustgrid_core::TlsMode,
    skip_login_encryption: bool,
) -> EncryptionLevel {
    use rustgrid_core::TlsMode;
    match mode {
        // No login handshake at all: the login (password included) is sent in clear text.
        TlsMode::Disabled if skip_login_encryption => EncryptionLevel::NotSupported,
        // Encrypt the login only (then continue in the clear), which is what ADO.NET's
        // `Encrypt=false` does and works against default installs.
        TlsMode::Disabled => EncryptionLevel::Off,
        // Encrypt the whole session when the server supports it (it must, or the login fails).
        TlsMode::Preferred => EncryptionLevel::On,
        // Full encryption. Certificate trust is configured on the `Config`.
        TlsMode::Required | TlsMode::VerifyCa | TlsMode::VerifyIdentity => {
            EncryptionLevel::Required
        }
    }
}

/// Whether `error` is the TLS handshake wrapping the login packet failing (as opposed to a plain
/// TCP error, an authentication failure or a server-side error). rustls reports a server that
/// closes the handshake because it only offers a TLS version older than 1.2 as an unexpected EOF
/// ("tls handshake eof") or a fatal alert ("received fatal alert: ...").
pub(crate) fn is_tls_handshake_error(error: &tiberius::error::Error) -> bool {
    match error {
        tiberius::error::Error::Io { message, .. } => {
            message.contains("tls handshake")
                || message.contains("received fatal alert")
                || message.contains("peer doesn't support any cipher suites")
        }
        _ => false,
    }
}

/// Pick the error to report when the plaintext-login retry also failed.
///
/// A server with Force Encryption turned on refuses `ENCRYPT_NOT_SUP` with a protocol error; the
/// original handshake failure is the actionable one there (the server requires encryption, but
/// its TLS is too old). Every other retry failure — a wrong password, a missing database, a lost
/// connection — is the real outcome of the login attempt and is returned as-is.
fn choose_retry_error(
    original: tiberius::error::Error,
    retry: tiberius::error::Error,
) -> tiberius::error::Error {
    match &retry {
        tiberius::error::Error::Protocol(message)
            if message.contains("does not allow the requested encryption level") =>
        {
            original
        }
        _ => retry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::TlsMode;

    #[test]
    fn tls_handshake_errors_are_recognized() {
        for message in [
            "tls handshake eof",
            "received fatal alert: ProtocolVersion",
            "peer doesn't support any cipher suites",
        ] {
            let error = tiberius::error::Error::Io {
                kind: std::io::ErrorKind::UnexpectedEof,
                message: message.to_string(),
            };
            assert!(is_tls_handshake_error(&error), "{message}");
        }
        // TCP / protocol / server errors must not trigger the plaintext retry.
        let refused = tiberius::error::Error::Io {
            kind: std::io::ErrorKind::ConnectionRefused,
            message: "connection refused".to_string(),
        };
        assert!(!is_tls_handshake_error(&refused));
        let protocol = tiberius::error::Error::Protocol("bad packet".into());
        assert!(!is_tls_handshake_error(&protocol));
    }

    #[test]
    fn refused_plaintext_retry_keeps_the_tls_handshake_error() {
        let original = tiberius::error::Error::Io {
            kind: std::io::ErrorKind::UnexpectedEof,
            message: "tls handshake eof".to_string(),
        };
        let refused = tiberius::error::Error::Protocol(
            "Server does not allow the requested encryption level.".into(),
        );
        let chosen = choose_retry_error(original, refused);
        assert!(is_tls_handshake_error(&chosen), "got {chosen:?}");

        let tls = tiberius::error::Error::Io {
            kind: std::io::ErrorKind::UnexpectedEof,
            message: "tls handshake eof".to_string(),
        };
        let bad_password = tiberius::error::Error::Protocol("login failed".into());
        let chosen = choose_retry_error(tls, bad_password);
        assert!(matches!(chosen, tiberius::error::Error::Protocol(_)));
    }

    fn prelogin_response(encryption: u8) -> Vec<u8> {
        // VERSION (offset 11, length 6), ENCRYPTION (offset 17, length 1), terminator.
        let payload = [
            0x00, 0x00, 0x0B, 0x00, 0x06, 0x01, 0x00, 0x11, 0x00, 0x01, 0xFF, 0, 0, 0, 0, 0, 0,
            encryption,
        ];
        let len = (8 + payload.len()) as u16;
        let mut packet = vec![0x04, 0x01];
        packet.extend_from_slice(&len.to_be_bytes());
        packet.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]);
        packet.extend_from_slice(&payload);
        packet
    }

    async fn read_tds_packet(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
        use tokio::io::AsyncReadExt;
        let mut header = [0u8; 8];
        stream.read_exact(&mut header).await.expect("packet header");
        let len = u16::from_be_bytes([header[2], header[3]]) as usize;
        let mut payload = vec![0u8; len - 8];
        stream
            .read_exact(&mut payload)
            .await
            .expect("packet payload");
        payload
    }

    fn prelogin_encryption(payload: &[u8]) -> u8 {
        let mut pos = 0;
        loop {
            let token = payload[pos];
            assert_ne!(token, 0xFF, "prelogin had no encryption option");
            let offset = u16::from_be_bytes([payload[pos + 1], payload[pos + 2]]) as usize;
            let length = u16::from_be_bytes([payload[pos + 3], payload[pos + 4]]) as usize;
            if token == 0x01 {
                assert_eq!(length, 1);
                return payload[offset];
            }
            pos += 5;
        }
    }

    #[tokio::test]
    async fn falls_back_to_plaintext_login_after_a_legacy_tls_handshake_failure() {
        use std::time::Duration;
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake SQL Server");
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            // First attempt: advertise login-only TLS, read the ClientHello and close the socket
            // — what a server whose TLS is older than 1.2 does to rustls.
            let (mut first, _) = listener.accept().await.unwrap();
            let prelogin = read_tds_packet(&mut first).await;
            assert_eq!(prelogin_encryption(&prelogin), EncryptionLevel::Off as u8);
            first
                .write_all(&prelogin_response(EncryptionLevel::Off as u8))
                .await
                .unwrap();
            let _ = read_tds_packet(&mut first).await;
            drop(first);

            // Second attempt: must advertise ENCRYPT_NOT_SUP; drop before answering the login.
            let (mut second, _) = listener.accept().await.unwrap();
            let prelogin = read_tds_packet(&mut second).await;
            let seen = prelogin_encryption(&prelogin);
            second
                .write_all(&prelogin_response(EncryptionLevel::NotSupported as u8))
                .await
                .unwrap();
            let _ = seen_tx.send(seen);
            tokio::time::sleep(Duration::from_millis(50)).await;
        });

        let mut config = Config::new();
        config.host("127.0.0.1");
        config.port(port);
        config.authentication(tiberius::AuthMethod::sql_server("sa", "secret"));
        config.encryption(EncryptionLevel::Off);
        config.trust_cert();
        config.handshake_timeout(Some(Duration::from_secs(5)));
        let mut plaintext = config.clone();
        plaintext.encryption(EncryptionLevel::NotSupported);
        let manager = ConnectionManager::new(config, String::new(), None, Some(plaintext));

        let error = tokio::time::timeout(Duration::from_secs(5), manager.connect())
            .await
            .expect("connect timed out")
            .expect_err("the fake server never completes login");
        assert!(
            !is_tls_handshake_error(&error),
            "the retry's error must surface, got {error:?}"
        );
        let seen = tokio::time::timeout(Duration::from_secs(5), seen_rx)
            .await
            .expect("server finished")
            .expect("encryption option observed");
        assert_eq!(seen, EncryptionLevel::NotSupported as u8);
        server.await.unwrap();
    }

    #[test]
    fn encryption_level_follows_the_tls_mode() {
        assert_eq!(
            encryption_level(TlsMode::Disabled, false),
            EncryptionLevel::Off
        );
        assert_eq!(
            encryption_level(TlsMode::Preferred, false),
            EncryptionLevel::On
        );
        for mode in [
            TlsMode::Required,
            TlsMode::VerifyCa,
            TlsMode::VerifyIdentity,
        ] {
            assert_eq!(encryption_level(mode, false), EncryptionLevel::Required);
        }
    }

    #[test]
    fn plaintext_login_only_applies_with_tls_off() {
        // The SQL Server escape hatch skips the login handshake entirely.
        assert_eq!(
            encryption_level(TlsMode::Disabled, true),
            EncryptionLevel::NotSupported
        );
        // With TLS/SSL on the option is ignored: the connection stays encrypted.
        for mode in [
            TlsMode::Preferred,
            TlsMode::Required,
            TlsMode::VerifyCa,
            TlsMode::VerifyIdentity,
        ] {
            assert_eq!(encryption_level(mode, true), encryption_level(mode, false));
        }
    }
}

#[cfg(test)]
mod connection_manager_tests {
    use super::*;

    #[test]
    fn stores_the_profile_connect_timeout_for_direct_sessions() {
        let timeout = Duration::from_secs(7);
        let manager = ConnectionManager::new(Config::new(), String::new(), Some(timeout), None);
        assert_eq!(manager.connect_timeout(), Some(timeout));
    }
}
