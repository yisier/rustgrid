# mongodb 3.10.2, patched for RustGrid

This is the published `mongodb` 3.10.2 crate (crates.io checksum
`526a3c2997c705268a415b470c16f97566dbe50ddf7e3bbe546d2f6f6b3782fc`), wired in through
`[patch.crates-io]` in the root `Cargo.toml`. Licence: Apache-2.0 (the `README.md` and
`Cargo.toml.orig` alongside are the crate's own).

## Why

The official driver kept MongoDB 3.6 as its floor in 3.0.0 (wire version 6), raised it to 4.2 in
3.4.1 (wire 8), and dropped 4.2 in 3.9.0 (`RUST-2411`). 3.10 is the latest line with security
fixes, so pinning an older release (3.8.2 for 4.2, 3.3 for 3.6) would give up those fixes.
MongoDB 3.6, 4.0 and 4.2 are EOL but still common in existing deployments, and Navicat / DBX
connect to them. 3.6 is the natural floor: it is the first release with `OP_MSG` and sessions,
which the 3.x driver uses, and it already has JSON-schema collection validation. RustGrid uses no
4.0/4.2-only commands, so support is restored with two small changes. 3.10.2 is used (rather than
the previously pinned 3.10.0) because it carries the 3.10.1/3.10.2 security patches.

## Changes

1. **Accept wire version 6 / MongoDB 3.6** (`src/sdam/description/server.rs`).
   `DRIVER_MIN_WIRE_VERSION` is 6 and `DRIVER_MIN_DB_VERSION` is `"3.6"`, so a 3.6 or newer
   server handshakes and a genuinely older one still fails with the driver's clear
   "requires at least 6 (MongoDB 3.6)" message.
2. **Finish SCRAM on servers before 4.4** (`src/client/auth/scram.rs`). MongoDB before 4.4
   ignores `skipEmptyExchange` in `saslStart` and answers the client-final message with
   `done: false`, expecting a third, empty `saslContinue`. The driver now sends that no-op round
   and requires the server's final `done: true` (the code this was adapted from is in 3.8.2).
   MongoDB 4.4+ never reaches this branch, so the round trip is not added there.

## Verified against

The ignored live suite in `crates/rustgrid-mongodb/tests/live_mongodb.rs` was run against
MongoDB 3.6, 4.0, 4.2.8, 4.2.24 and 8.0 (SCRAM and no authentication where the server supports
it), including CRUD, paging, filters, BSON type round-trips, collection validators/rename and raw
JSON commands. 3.6-4.2.8 do not advertise `helloOk`, so the driver monitors them with legacy
`isMaster`; 4.2.24 and 8.0 use `hello`.

## Removing it

Once upstream restores support for these servers (or RustGrid drops them), delete this directory,
the `[patch.crates-io]` entry and the `exclude` line in the root `Cargo.toml`, and run
`cargo update -p mongodb`.
