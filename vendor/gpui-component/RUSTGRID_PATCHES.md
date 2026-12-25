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
   - Completion rows render a kind icon (`CompletionItemKind`: field/keyword/table/view/function/alias),
     the highlighted label, and a compact `11px` muted detail in a 24px row. The detail takes the
     remaining space and ellipsizes first; the field name only ellipsizes when it alone does not
     fit.
   - A per-row hover tooltip appears when the label or detail is actually ellipsized at the current
     popup width: it shows the full field name on its own line when the label was ellipsized, and
     the full comment carried in `documentation` when the detail was ellipsized (RustGrid keeps the
     full comment in the detail so widening the popup reveals more of it before width-based
     ellipsis kicks in). The side documentation panel is removed. It uses a managed tooltip
     (rendered by the root's tooltip overlay at a higher popup priority) instead of GPUI's native
     `.tooltip`, which paints in the main window underneath the completion menu's beyond-window
     popup surface and would never be visible over it.
   - Like DBX's completion list, the popup is content-fitted (`max-content`) between a 280px
     minimum and `max_width` (760px in RustGrid) / the viewport less 24px, measuring the shaped
     widths of every current row (label + detail + icon/gaps, with a text-width cache and a small
     slack so rows never ellipsize at their natural width). The popup uses the theme font family
     explicitly so the measured and rendered widths match even if an ancestor sets a panel font.
   - A thin right-edge handle (`Role::Splitter`) drags the popup width; the chosen width is kept
     app-wide for the session, and double-clicking the handle restores the content-fitted width.

2. `src/input/popovers/caret_anchored.rs`:
   - Clamps the popup horizontally into the visible room like CodeMirror's tooltip placement, so a
     wide content-fitted completion popup slides left instead of being clipped at the right edge.

## Removing it

Revert to the crates.io `gpui-component` 0.13.0 dependency and move the row layout/icon/tooltip
support upstream.
