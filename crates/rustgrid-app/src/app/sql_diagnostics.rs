//! Conservative, local SQL syntax diagnostics for the query editor.
//!
//! Diagnostics are advisory: this pass only parses statement families with broad sqlparser
//! coverage, and deliberately suppresses incomplete input at the document caret.

use std::ops::Range;

use rustgrid_core::DriverDialect;
use sqlparser::parser::Parser;

use crate::{
    app::sql_completion::{CompletionCatalog, CompletionScope},
    sql,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Severity {
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SqlDiagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
}

/// Analyze a snapshot without accessing a connection. Catalog warnings are intentionally omitted
/// unless a complete loaded snapshot is available; parsing remains useful while catalogs load.
pub(crate) fn diagnose(
    text: &str,
    dialect: DriverDialect,
    _catalog: &CompletionCatalog,
    _scope: &CompletionScope,
) -> Vec<SqlDiagnostic> {
    const MAX_SCRIPT_BYTES: usize = 128 * 1024;
    if text.len() > MAX_SCRIPT_BYTES {
        return Vec::new();
    }
    let mut diagnostics = Vec::new();
    let mysql = dialect == DriverDialect::Mysql;
    for range in sql::run_statement_ranges(text, mysql, dialect) {
        let statement = &text[range.clone()];
        let Some(first) = statement
            .trim_start()
            .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .next()
        else {
            continue;
        };
        if !matches!(
            first.to_ascii_uppercase().as_str(),
            "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE"
        ) {
            continue;
        }
        if dialect == DriverDialect::SqlServer && unmodeled_tsql(statement) {
            continue;
        }
        let parser_dialect = sql::sqlparser_dialect(dialect);
        if let Err(error) = Parser::parse_sql(parser_dialect.as_ref(), statement) {
            let message = error.to_string();
            if is_incomplete_at_caret(
                &message,
                statement,
                range.end == text.trim_end_matches(char::is_whitespace).len(),
            ) {
                continue;
            }
            if unsupported_engine_construct(&message) {
                continue;
            }
            let local = parser_error_offset(statement, &message)
                .unwrap_or_else(|| statement.len().saturating_sub(1));
            let start = range.start + local.min(statement.len());
            let end = next_char_end(text, start).min(range.end);
            diagnostics.push(SqlDiagnostic {
                range: start..end.max(start),
                severity: Severity::Error,
                message,
            });
        }
    }
    diagnostics
}

fn is_incomplete_at_caret(message: &str, statement: &str, at_end: bool) -> bool {
    at_end
        && (message.to_ascii_lowercase().contains("end of input")
            || message.to_ascii_lowercase().contains("unexpected eof")
            || message.to_ascii_lowercase().contains("eof")
            || message.to_ascii_lowercase().contains("expected")
                && statement.trim_end().ends_with(['=', ',', '.']))
}

fn unsupported_engine_construct(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "option",
        "apply",
        "pivot",
        "for json",
        "for xml",
        "table hint",
        "unsupported",
    ]
    .iter()
    .any(|piece| lower.contains(piece))
}

fn unmodeled_tsql(statement: &str) -> bool {
    let upper = statement.to_ascii_uppercase();
    [
        "CROSS APPLY",
        "OUTER APPLY",
        "FOR JSON",
        "FOR XML",
        "PIVOT",
        "OPTION (",
        "WITH (NOLOCK)",
    ]
    .iter()
    .any(|piece| upper.contains(piece))
        || statement.contains('@')
        || statement.contains('#')
}

/// sqlparser includes `Line: n, Column: n` in parser errors. Convert its one-based character
/// position to a byte offset, so multibyte text before the error does not shift the squiggle.
fn parser_error_offset(statement: &str, message: &str) -> Option<usize> {
    let tail = message.rsplit("Line: ").next()?;
    let (line, column) = tail.split_once(", Column: ")?;
    let line: usize = line.trim().parse().ok()?;
    let column: usize = column
        .trim()
        .trim_end_matches(|ch: char| !ch.is_ascii_digit())
        .parse()
        .ok()?;
    let line_start = statement
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum::<usize>();
    let line_text = statement.get(line_start..)?;
    Some(
        line_start
            + line_text
                .chars()
                .take(column.saturating_sub(1))
                .map(char::len_utf8)
                .sum::<usize>(),
    )
}

fn next_char_end(text: &str, offset: usize) -> usize {
    text.get(offset..)
        .and_then(|tail| tail.chars().next())
        .map_or(offset, |ch| offset + ch.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &str, dialect: DriverDialect) -> Vec<SqlDiagnostic> {
        diagnose(
            text,
            dialect,
            &CompletionCatalog::default(),
            &CompletionScope::default(),
        )
    }

    #[test]
    fn flags_sql_server_trailing_top_as_parser_error() {
        let diagnostics = check(
            "SELECT * FROM Digital.Categorias\nTOP 10",
            DriverDialect::SqlServer,
        );
        assert!(!diagnostics.is_empty());
    }

    #[test]
    fn incomplete_final_statement_is_quiet() {
        assert!(check("SELECT * FROM", DriverDialect::Postgres).is_empty());
    }

    #[test]
    fn unsupported_statement_families_are_quiet() {
        for text in [
            "DECLARE @x int",
            "EXEC dbo.proc",
            "MERGE dbo.t USING dbo.s ON 1=1 WHEN MATCHED THEN UPDATE SET x=1",
        ] {
            assert!(check(text, DriverDialect::SqlServer).is_empty(), "{text}");
        }
    }
}
