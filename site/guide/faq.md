# Frequently asked questions

## Can I connect to MySQL 8 without TLS/SSL?

Yes. MySQL 8 accounts default to `caching_sha2_password`. A server-side cache hit uses fast authentication, while a cache miss (first login, after a restart, `FLUSH PRIVILEGES` or a password change) asks the client to send the password encrypted with the server's RSA public key. RustGrid does this automatically — it requests the public key and encrypts the password, the same exchange as `mysql --get-server-public-key` — so **Use TLS/SSL** can stay off ([issue #165](https://github.com/yisier/rustgrid/issues/165)).

- Version 0.1.32 and earlier lacked the RSA backend and failed with `RSA auth backend disabled ... or use TLS`; upgrade, or tick **Use TLS/SSL** as a workaround (the **Require** mode accepts MySQL 8's self-signed certificate).
- This is unrelated to the TLS page's **Cleartext password** switch, which only permits the `mysql_clear_password` plugin when the server explicitly asks for it (for example PAM or LDAP).
- Over a plaintext connection RSA keeps the password from passive sniffing but does not authenticate the server; turn on TLS/SSL where man-in-the-middle protection matters.
