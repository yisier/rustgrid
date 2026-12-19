# image 0.25.10, patched for RustGrid

This is the published `image` 0.25.10 crate (crates.io checksum
`85ab80394333c02fe689eaf900ab500fbd0c2213da414687ebf995a65d5a6104`), wired in through
`[patch.crates-io]` in the root `Cargo.toml`. Licence: see the crate's own `LICENSE-*` /
`README.md` alongside.

## Why

`gpui-fast` depends on `image` with every default codec enabled (`dds`, `exr`, `ff`, `hdr`, `pnm`,
`qoi`, `tga`, ...), while RustGrid's 图像预览 only recognises PNG, JPEG, GIF, BMP, WebP, TIFF, ICO
and SVG (`app/grid_value.rs::image_format`) — the other exporters are unreachable. `image` also
unconditionally depends on `moxcms` + `pxfm` for its CICP colour-space conversion API, which the
application never calls. Together that added several megabytes to the executable (and therefore to
the UPX-packed download and its cold-start unpack time).

## Changes

1. **Disabled unused codecs** (`Cargo.toml`, `src/**`). The public feature names (`dds`, `exr`,
   `ff`, `hdr`, `pnm`, `qoi`, `tga`) stay declared but empty, so `gpui-fast` still resolves them;
   their implementation switches renamed to `*-codec` features that are never enabled. The source
   `#[cfg(feature = "...")]` checks were renamed to match, leaving only BMP, GIF, ICO, JPEG, PNG,
   TIFF and WebP compiled.
2. **Replaced `moxcms`** (`Cargo.toml`). `[dependencies.moxcms]` points at the local
   `vendor/moxcms` stub, which keeps the type surface used by `metadata/cicp.rs` but returns
   unsupported from colour-transform creation. `pxfm` is not linked. Ordinary decoding does not
   touch CICP transforms; only the unused `apply_color_space` / `copy_from_color_space` APIs are
   affected (they now report the conversion as unsupported).

## Verified against

`cargo check --manifest-path vendor/image/Cargo.toml --no-default-features --features
"bmp,gif,ico,jpeg,png,tiff,webp,dds,exr,ff,hdr,pnm,qoi,rayon,tga"` and the workspace build/tests.

## Removing it

Upstream `gpui-fast`/`image` would need a way to opt out of unused codecs and make `moxcms`
optional; then remove the `[patch.crates-io] image` entry and delete `vendor/image`/`vendor/moxcms`.
