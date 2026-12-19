# oracledb 26.0.0-beta.4, patched for RustGrid

This is the published `oracledb` 26.0.0-beta.4 crate (crates.io checksum
`d729181747bd69ba53cde2956ea9ddc06cf09d0badaf4a9e89944b7c0b7b4397`), wired in through
`[patch.crates-io]` in the root `Cargo.toml`. Licence: see `LICENSE.txt` and `NOTICE.txt` alongside.

## Why

The crate depends on `rustls = "0.23.42"` with its default features, which enable the
`aws-lc-rs` crypto provider (and its `aws-lc-sys` C/assembly library, plus the post-quantum
preference). RustGrid's other drivers use `ring` through sqlx, so Cargo feature unification
linked both providers, adding several megabytes to the executable and slowing compression.

## Change

`Cargo.toml`: the `rustls` dependency now sets `default-features = false` and selects the same
`["std", "ring", "tls12"]` features as the workspace dependency. `src/transport.rs` calls
`ClientConfig::builder()`, which picks the single enabled provider (`ring`), so no source change
is needed.

## Removing it

Revert the dependency features and remove the `[patch.crates-io]` entry once the crate disables
`rustls` default features itself. Then remove `aws-lc-rs`/`aws-lc-sys` from `Cargo.lock` by
rebuilding.
