# gpui-base 0.13.0, patched for RustGrid

This is the published `gpui-base` 0.13.0 crate, wired in through `[patch.crates-io]` in the
root `Cargo.toml`. Licence: see `LICENSE-APACHE` alongside.

## Why

Issue #152: in the SQL editor (and every other gpui input), double-clicking Chinese text
selected only a single character instead of the whole phrase. `src/text_boundary.rs` lists
word scripts one by one and deliberately leaves CJK ideographs out of `is_word_character`, so
each ideograph is its own `CharacterKind::Other` run and `word_range_at` returns one character.
Since Chinese/Japanese/Korean text has no spaces between words, editors select the contiguous
run of CJK characters instead.

## Changes

1. `src/text_boundary.rs`:
   - `is_word_character` now also calls `is_cjk_word_character`, which accepts letters
     (and kana/bopomofo combining marks) from the Han ideograph blocks (basic, extensions
     A–H, compatibility), Hiragana/Katakana (incl. halfwidth and phonetic extensions),
     Hangul (jamo, compatibility jamo, syllables) and Bopomofo. Full-width punctuation such as
     `，` and `。` is not alphanumeric and still ends a word; adjacent ASCII identifiers join
     the same run, as in VS Code.
   - Adds unit cases for Chinese, Japanese, Korean and mixed text.

2. `src/text_selection.rs`:
   - Adds an end-to-end `carets_for_multi_click` test asserting a double-click inside
     `SELECT '用户登录失败' FROM t` selects `用户登录失败`.

## Removing it

Revert to the crates.io `gpui-base` 0.13.0 dependency and move the CJK boundary handling
upstream. Re-check whether `is_word_character` still excludes CJK ideographs before dropping
this patch.
