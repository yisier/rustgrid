//! Resolution of TNS aliases from `tnsnames.ora`.
//!
//! `oracledb` 26.0.0-beta.4 reads `tnsnames.ora` itself and rejects two shapes that Oracle
//! accepts:
//!
//! * a comment line immediately before an alias drops the alias's first character (fixed upstream
//!   in 26.0.0-beta.6), and
//! * an entry at the end of a file that is not followed by a newline loses its last line, which
//!   surfaces as `parse error at position 6 in text     )` for an otherwise valid descriptor
//!   (issue #65).
//!
//! When `oracledb`'s reader fails, the driver resolves the alias here: read the same `tnsnames.ora`
//! Oracle reads, tolerate those shapes, and hand the entry's descriptor to
//! `PoolConfig::set_connect_string`. The fallback to the alias itself keeps Easy Connect strings
//! and files this reader cannot parse working exactly as before.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A descriptor resolved from a `tnsnames.ora` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TnsEntry {
    /// The connect descriptor the alias names.
    pub(crate) descriptor: String,
    /// The file the alias was found in, for error messages.
    pub(crate) file: PathBuf,
}

/// The configuration directory `tnsnames.ora` is read from.
///
/// An explicit directory wins; otherwise `TNS_ADMIN` is used, then
/// `ORACLE_HOME/network/admin`, matching Oracle Net and `oracledb`'s defaults.
pub(crate) fn config_dir(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = explicit.map(str::trim).filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::var("TNS_ADMIN")
        .ok()
        .map(|dir| dir.trim().to_string())
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    if let Some(home) = std::env::var("ORACLE_HOME")
        .ok()
        .map(|home| home.trim().to_string())
        && !home.is_empty()
    {
        return Some(PathBuf::from(home).join("network").join("admin"));
    }
    None
}

/// Resolve `alias` to its descriptor from the `tnsnames.ora` in `directory`.
///
/// `None` covers every reason the alias cannot be resolved here (no configuration directory, no
/// file, no such alias, an unreadable/unbalanced entry); the caller then falls back to passing the
/// alias to `oracledb` as before.
pub(crate) fn resolve(alias: &str, directory: Option<&str>) -> Option<TnsEntry> {
    let directory = config_dir(directory)?;
    let mut files = HashSet::new();
    let mut entries = HashMap::new();
    read_file(
        &directory.join("tnsnames.ora"),
        &directory,
        0,
        &mut files,
        &mut entries,
    )?;
    entries.get(&alias.trim().to_ascii_lowercase()).cloned()
}

/// Reads and parses one file, following `IFILE` inclusions.
///
/// Includes are resolved against `root` (the directory holding the top-level `tnsnames.ora`), as
/// Oracle Net does. A file is only parsed once, which also breaks `IFILE` cycles.
fn read_file(
    path: &Path,
    root: &Path,
    depth: usize,
    files: &mut HashSet<PathBuf>,
    entries: &mut HashMap<String, TnsEntry>,
) -> Option<()> {
    const MAX_DEPTH: usize = 16;
    if depth > MAX_DEPTH || !files.insert(path.to_path_buf()) {
        return Some(());
    }
    let text = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&text);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = without_comments(text);

    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        skip_whitespace(&chars, &mut index);
        if index >= chars.len() {
            break;
        }
        let Some(aliases) = parse_alias(&chars, &mut index) else {
            skip_to_end_of_line(&chars, &mut index);
            continue;
        };
        skip_whitespace(&chars, &mut index);
        if index >= chars.len() {
            break;
        }
        let value = if chars[index] == '(' {
            let start = index;
            let Some(end) = matching_paren(&chars, index) else {
                // An unbalanced descriptor is not resolvable here; do not let it consume the
                // remainder of the file.
                break;
            };
            index = end;
            chars[start..end].iter().collect::<String>()
        } else {
            let start = index;
            while index < chars.len() && chars[index] != '\n' && chars[index] != '\r' {
                index += 1;
            }
            chars[start..index]
                .iter()
                .collect::<String>()
                .trim()
                .to_string()
        };
        if value.is_empty() {
            continue;
        }
        for alias in aliases {
            let key = alias.to_ascii_lowercase();
            if key == "ifile" {
                let include = value.trim().trim_matches(['"', '\'']);
                if !include.is_empty() {
                    let include_path = if Path::new(include).is_absolute() {
                        PathBuf::from(include)
                    } else {
                        root.join(include)
                    };
                    let _ = read_file(&include_path, root, depth + 1, files, entries);
                }
            } else {
                entries.insert(
                    key,
                    TnsEntry {
                        descriptor: value.clone(),
                        file: path.to_path_buf(),
                    },
                );
            }
        }
    }
    Some(())
}

/// Reads an alias list and the `=` that follows it, leaving the index just past the `=`.
///
/// A line that is not an alias assignment (leftover junk after a value, a stray word) returns
/// `None`, so the caller can skip it and keep reading later entries.
fn parse_alias(chars: &[char], index: &mut usize) -> Option<Vec<String>> {
    let mut aliases = Vec::new();
    loop {
        skip_whitespace(chars, index);
        match chars.get(*index) {
            Some('=') => {
                *index += 1;
                if aliases.is_empty() {
                    return None;
                }
                return Some(aliases);
            }
            Some(',') => {
                *index += 1;
            }
            Some(ch) if !ch.is_whitespace() => {
                let start = *index;
                while *index < chars.len()
                    && !chars[*index].is_whitespace()
                    && chars[*index] != '='
                    && chars[*index] != ','
                {
                    *index += 1;
                }
                let alias: String = chars[start..*index].iter().collect();
                if alias.is_empty() {
                    return None;
                }
                aliases.push(alias);
                // The alias must be followed by `=` or another alias in the list. Anything else
                // (a stray word, a semicolon after a value) is junk: skip its line.
                let after_alias = *index;
                skip_whitespace(chars, index);
                match chars.get(*index) {
                    Some('=') => {
                        *index += 1;
                        return Some(aliases);
                    }
                    Some(',') => {
                        *index += 1;
                    }
                    _ => {
                        *index = after_alias;
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
}

/// Removes `#` comments that are not inside a quoted value.
fn without_comments(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut quote = None;
    let mut escaped = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(open) = quote {
            result.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == open {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                result.push(ch);
            }
            '#' => {
                while let Some(&next) = chars.peek() {
                    if next == '\n' {
                        break;
                    }
                    chars.next();
                }
            }
            '\n' => result.push('\n'),
            _ => result.push(ch),
        }
    }
    result
}

/// The index just past the `)` that closes the `(` at `start`, honouring quoted values.
fn matching_paren(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (offset, &ch) in chars.iter().enumerate().skip(start) {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == open {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn skip_whitespace(chars: &[char], index: &mut usize) {
    while *index < chars.len() && chars[*index].is_whitespace() {
        *index += 1;
    }
}

fn skip_to_end_of_line(chars: &[char], index: &mut usize) {
    while *index < chars.len() && chars[*index] != '\n' {
        *index += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn scratch_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-tns-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn resolve_in(dir: &Path, alias: &str) -> Option<TnsEntry> {
        resolve(alias, Some(dir.to_str().unwrap()))
    }

    /// The exact shape from issue #65: a valid file whose last entry is not followed by a newline.
    #[test]
    fn resolves_the_last_entry_without_a_trailing_newline() {
        let dir = scratch_dir("no-final-newline");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "ORCLPDB1=\n  (DESCRIPTION =\n    (ADDRESS = (PROTOCOL = TCPS)(HOST = 0.0.0.0)(PORT = 1532))\n    (CONNECT_DATA =\n      (SERVER = DEDICATED)\n      (SERVICE_NAME = ORCLPDB1)\n    )\n  )\nORCLCDB=\n  (DESCRIPTION =\n    (ADDRESS = (PROTOCOL = TCPS)(HOST = 0.0.0.0)(PORT = 1532))\n    (CONNECT_DATA =\n      (SERVER = DEDICATED)\n      (SERVICE_NAME = ORCLCDB)\n    )\n  )",
        )
        .unwrap();
        let entry = resolve_in(&dir, "ORCLCDB").expect("the last alias resolves");
        assert!(
            entry.descriptor.contains("(SERVICE_NAME = ORCLCDB)"),
            "{}",
            entry.descriptor
        );
        assert!(
            entry.descriptor.trim_end().ends_with(')'),
            "{}",
            entry.descriptor
        );
        assert!(resolve_in(&dir, "ORCLPDB1").is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    /// A comment immediately before an alias must not eat its first character (upstream issue #83).
    #[test]
    fn resolves_an_alias_on_the_line_after_a_comment() {
        let dir = scratch_dir("comment");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "# primary aliases\nMAIN, MAIN_ALIAS = db.example.com:1521/FREEPDB1\n",
        )
        .unwrap();
        assert!(resolve_in(&dir, "MAIN").is_some());
        assert!(resolve_in(&dir, "main_alias").is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    /// Comments inside the descriptor and after a value are ignored, as Oracle Net does.
    #[test]
    fn ignores_comments_inside_the_descriptor() {
        let dir = scratch_dir("inner-comments");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "ORCL = (DESCRIPTION =\n  # address\n  (ADDRESS = (PROTOCOL = TCP)(HOST = localhost)(PORT = 1521)) # listener\n  (CONNECT_DATA =\n    # service\n    (SERVICE_NAME = orcl)\n  )\n)\n",
        )
        .unwrap();
        let entry = resolve_in(&dir, "orcl").expect("alias resolves");
        assert!(!entry.descriptor.contains('#'), "{}", entry.descriptor);
        assert!(entry.descriptor.contains("(HOST = localhost)"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A comma-separated alias list, `IFILE` and case-insensitive lookup all work like Oracle Net.
    #[test]
    fn follows_ifile_and_comma_separated_aliases() {
        let dir = scratch_dir("ifile");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "MAIN, MAIN_ALIAS = host_3400:1522/service_name_3400\nIFILE = child.ora\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("child.ora"),
            "CHILD = (DESCRIPTION=(ADDRESS=(PROTOCOL=tcp)(HOST=child_host)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=child_service)))\n",
        )
        .unwrap();
        assert!(resolve_in(&dir, "Main").is_some());
        assert!(resolve_in(&dir, "MAIN_ALIAS").is_some());
        let child = resolve_in(&dir, "child").expect("included alias resolves");
        assert!(child.descriptor.contains("child_service"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// A `#` inside a quoted value is data, not the start of a comment.
    #[test]
    fn keeps_a_hash_inside_a_quoted_value() {
        let dir = scratch_dir("quoted-hash");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "ORCL = (DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=localhost)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=\"orcl#pdb\")))\n",
        )
        .unwrap();
        let entry = resolve_in(&dir, "orcl").expect("alias resolves");
        assert!(
            entry.descriptor.contains(r#""orcl#pdb""#),
            "{}",
            entry.descriptor
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_alias_returns_none() {
        let dir = scratch_dir("missing");
        std::fs::write(
            dir.join("tnsnames.ora"),
            "ORCL = (DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=localhost)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=orcl)))\n",
        )
        .unwrap();
        assert!(resolve_in(&dir, "missing").is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    /// A relative `IFILE` is resolved against the directory holding the top-level file, and a
    /// cycle between two includes terminates.
    #[test]
    fn breaks_ifile_cycles() {
        let dir = scratch_dir("ifile-cycle");
        std::fs::write(dir.join("tnsnames.ora"), "IFILE = child.ora\n").unwrap();
        std::fs::write(dir.join("child.ora"), "IFILE = tnsnames.ora\n").unwrap();
        assert!(resolve_in(&dir, "main").is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}
