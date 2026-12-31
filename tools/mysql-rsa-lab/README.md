# MySQL 8 caching_sha2_password without TLS lab

A real MySQL 8.4 lab for the non-TLS `caching_sha2_password` login path (issue #165). It runs
two servers so both protocol paths are covered:

| Service | Port | What it exercises |
|---|---|---|
| `mysql8-caching` | 13309 | greeting and account both `caching_sha2_password`: direct RSA full authentication |
| `mysql8-switch` | 13310 | greeting `mysql_native_password`, account `caching_sha2_password`: `AuthSwitchRequest` followed by RSA full authentication |

`mysql8-switch` starts MySQL with `--authentication_policy=*:mysql_native_password` and
`--mysql-native-password=ON`, so the greeting names `mysql_native_password` while the
`rsa_user` account created by `init.sql` uses `caching_sha2_password`. That is the path where
the auth-switch nonce bug showed up. `init.sql` also runs `FLUSH PRIVILEGES`, so both servers
start with an empty fast-auth cache and the first login takes full authentication.

## Start

From WSL (Docker daemon already running), from the repository root:

```sh
cd tools/mysql-rsa-lab
docker compose up -d --wait
docker compose ps
```

The lab uses `mysql:8.4`; replace the image tag with `mysql:8.0` in `docker-compose.yml` if you
want to check that version too.

## Run the live test against both servers

From Windows PowerShell (with the MinGW vars from `AGENTS.md`) or WSL:

```powershell
$env:RUSTGRID_MYSQL_PASSWORD = "rootpass"
$env:RUSTGRID_MYSQL_PORT = "13309"  # then "13310"
cargo test -p rustgrid-mysql --test live_mysql `
  live_caching_sha2_password_full_auth_without_tls -- --ignored --nocapture
```

```sh
# WSL
RUSTGRID_MYSQL_PORT=13309 RUSTGRID_MYSQL_PASSWORD=rootpass \
  cargo test -p rustgrid-mysql --test live_mysql \
  live_caching_sha2_password_full_auth_without_tls -- --ignored --nocapture

RUSTGRID_MYSQL_PORT=13310 RUSTGRID_MYSQL_PASSWORD=rootpass \
  cargo test -p rustgrid-mysql --test live_mysql \
  live_caching_sha2_password_full_auth_without_tls -- --ignored --nocapture
```

The test connects as `root`, creates a fresh `caching_sha2_password` account, runs
`FLUSH PRIVILEGES` to clear the server's fast-auth cache, then reconnects as that account with
`TlsMode::Disabled`, forcing the RSA public-key exchange.

The protocol-level fixture test does not need Docker:

```sh
cargo test -p rustgrid-mysql --test mysql_compatibility \
  caching_sha2_full_auth_after_auth_switch_uses_switch_nonce -- --nocapture
```

## Manual UI verification in RustGrid

Start `cargo run -p rustgrid-app`, create a MySQL connection and leave **Use TLS/SSL** off:

- `127.0.0.1:13309`, user `rsa_user`, password `Rsa!Passw0rd` — direct `caching_sha2_password`
  RSA full authentication.
- `127.0.0.1:13310`, user `rsa_user`, password `Rsa!Passw0rd` — greeting says
  `mysql_native_password`, account is `caching_sha2_password`, so the server sends
  `AuthSwitchRequest` first.

If you log in successfully once, the server caches the password and later logins take the
fast-auth path. To force full authentication again run:

```sh
docker exec rg-mysql-rsa-caching mysql -uroot -prootpass -e "FLUSH PRIVILEGES;"
docker exec rg-mysql-rsa-switch  mysql -uroot -prootpass -e "FLUSH PRIVILEGES;"
```

## Verify the greeting plugin

```sh
python3 greeting_plugin.py
# port 13309: server 8.4.13, greeting plugin caching_sha2_password
# port 13310: server 8.4.13, greeting plugin mysql_native_password
```

```sh
docker exec rg-mysql-rsa-switch mysql -uroot -prootpass -N -e \
  "SELECT @@authentication_policy; SELECT user, host, plugin FROM mysql.user WHERE user='rsa_user';"
```

## Stop / reset

```sh
docker compose down
# remove containers and the ephemeral data so init.sql runs again next start
docker compose down -v
```
