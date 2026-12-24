# gpui-component 0.13.0, patched for RustGrid

This is the published `gpui-component` 0.13.0 crate, wired in through `[patch.crates-io]` in the
root `Cargo.toml`. Licence: see `LICENSE-APACHE` alongside.

## Why

RustGrid's SQL completion shows a field's `[type] table  #comment` detail and distinguishes
completion kinds with icons. The upstream completion popover rendered only a plain label and an
unstyled detail, sized the whole list from the single item with the largest UTF-8 byte length
(which clips longer rows when comments mix CJK and ASCII), and showed `documentation` in a side
panel instead of per-row hover help.

## Changes

1. `src/input/popovers/completion_menu.rs`:
   - Completion rows render a kind icon (`CompletionItemKind`: field/keyword/table/function/alias),
     the highlighted label, and a compact `11px` muted detail in a 24px row.
   - A per-row hover tooltip shows the item's `documentation` when present (RustGrid puts the full
     untruncated comment there when a long comment was truncated); the side documentation panel is
     removed. It uses a managed tooltip (rendered by the root's tooltip overlay at a higher popup
     priority) instead of GPUI's native `.tooltip`, which paints in the main window underneath the
     completion menu's beyond-window popup surface and would never be visible over it.
   - The popup width is fitted to its current rows from the shaped widths of their label and
     detail text (capped by `max_width` and the available room), instead of every list expanding to
     the maximum width. Narrower manual widths ellipsize the label and detail.
   - A thin right-edge handle (`Role::Splitter`) drags the popup width; the chosen width is kept
     app-wide for the session, and double-clicking the handle restores the content-fitted width.

## Removing it

Revert to the crates.io `gpui-component` 0.13.0 dependency and move the row layout/icon/tooltip
support upstream.
