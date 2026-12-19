# tiberius 0.13.0, patched for RustGrid

This is the published `tiberius` 0.13.0 crate (crates.io checksum
`e07324791de2bdaed058af4aa433a0b5ec5c0beac407a9797419c19805df2415`), wired in through
`[patch.crates-io]` in the root `Cargo.toml`. Licence: see `LICENSE-APACHE.txt` and
`LICENSE-MIT.txt` alongside.

## Why

The crate's `rustls` feature enables its optional `tokio-rustls` dependency with default features,
which in turn enables `rustls`' `aws-lc-rs` provider, and `rustls_tls_stream.rs` explicitly falls
back to `rustls::crypto::aws_lc_rs`. RustGrid's other drivers use `ring`, so Cargo feature
unification linked both providers, adding several megabytes to the executable and slowing
compression.

## Changes

1. `Cargo.toml`: `[dependencies.tokio-rustls]` sets `default-features = false` and features
   `["ring", "tls12"]`. Because sqlx/redis/mongodb also use `tokio-rustls`, this keeps the whole
   workspace on the single `ring` provider.
2. `src/client/tls_stream/rustls_tls_stream.rs`: the default-provider fallback now uses
   `rustls::crypto::ring::default_provider()` instead of `aws_lc_rs` (and its unit tests and log
   text were updated to match). A process-installed `CryptoProvider` is still honoured first.

## Removing it

Revert the dependency features and the provider fallback, then remove the `[patch.crates-io]`
entry once upstream allows selecting the provider without default features.
