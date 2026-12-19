# moxcms 0.8 stub for RustGrid

RustGrid does not ship the real `moxcms` crate. `vendor/image` (patched `image` 0.25.10) points
its `moxcms` dependency here so `image`'s `metadata/cicp.rs` compiles without pulling the real
colour-management implementation and its `pxfm` math dependency into the executable.

The stub keeps the public names and method signatures `image` references, returns `Err(())` from
`ColorProfile::create_transform_*` (so `CicpTransform::new` reports unsupported) and supplies the
standard Rec. 709 luminance row for `derived_luminance`. RustGrid's image preview never requests a
CICP colour-space conversion, so decoding/viewing PNG, JPEG, GIF, BMP, WebP, TIFF, ICO and SVG is
unchanged.

Delete this directory and restore `vendor/image`'s `moxcms` dependency once the real crate is
needed or `image` makes colour management optional.
