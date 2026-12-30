#!/usr/bin/env node
// Write a version into the workspace `Cargo.toml`, which is what the app and the server report:
//
//   node tools/release/set-version.mjs 0.1.33-fork.7
//
// The release workflow runs it on its own checkout; the result is never committed.

import { readFileSync, writeFileSync } from "node:fs";

const version = process.argv[2] ?? "";
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Not a version: ${version}`);
  process.exit(1);
}
const manifest = readFileSync("Cargo.toml", "utf8");
const field = /(\[workspace\.package\]\r?\nversion = ")[^"]+"/;
if (!field.test(manifest)) {
  console.error("Cargo.toml has no [workspace.package] version");
  process.exit(1);
}
writeFileSync("Cargo.toml", manifest.replace(field, (_, start) => `${start}${version}"`));
console.log(`Version ${version}`);
