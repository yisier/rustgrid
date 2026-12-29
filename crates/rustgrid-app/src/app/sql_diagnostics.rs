//! Conservative, local SQL syntax diagnostics for the query editor.
//!
//! Diagnostics are advisory: this pass only parses statement families with broad sqlparser
//! coverage, and deliberately suppresses incomplete input at the document caret.

use std::ops::Range;

use rustgrid_core::DriverDialect;
use sqlparser::{
    dialect::MsSqlDialect,
    parser::Parser,
    tokenizer::{Token, Tokenizer},
};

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
    caret: usize,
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
            let local = parser_error_offset(statement, &message)
                .unwrap_or_else(|| statement.len().saturating_sub(1));
            if is_incomplete_at_caret(&message, statement, range.start, local, caret) {
                continue;
            }
            let local_range = error_token_range(statement, local);
            let start = range.start + local_range.start;
            let end = range.start + local_range.end;
            diagnostics.push(SqlDiagnostic {
                range: start..end,
                severity: Severity::Error,
                message: clean_parser_message(&message),
            });
        }
    }
    diagnostics
}

fn is_incomplete_at_caret(
    message: &str,
    statement: &str,
    statement_start: usize,
    error_offset: usize,
    caret: usize,
) -> bool {
    let lower = message.to_ascii_lowercase();
    let eof_error = lower.contains("end of input")
        || lower.contains("unexpected eof")
        || lower.contains("eof")
        || lower.contains("expected");
    eof_error
        && caret >= statement_start + statement.trim_end().len()
        && error_offset >= statement.trim_end().len().saturating_sub(1)
}

fn clean_parser_message(message: &str) -> String {
    let message = message
        .trim()
        .strip_prefix("sql parser error:")
        .or_else(|| message.trim().strip_prefix("SQL parser error:"))
        .unwrap_or(message.trim())
        .trim();
    message
        .split(" at Line: ")
        .next()
        .unwrap_or(message)
        .trim()
        .to_string()
}

fn error_token_range(statement: &str, offset: usize) -> Range<usize> {
    let offset = offset.min(statement.len());
    let mut start = offset;
    while start < statement.len()
        && statement[start..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
    {
        start += statement[start..].chars().next().unwrap().len_utf8();
    }
    if start == statement.len() {
        start = statement[..offset]
            .char_indices()
            .next_back()
            .map_or(offset, |(i, _)| i);
    }
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$' || ch == '#';
    let mut token_start = start;
    while token_start > 0 {
        let (i, ch) = statement[..token_start].char_indices().next_back().unwrap();
        if !is_word(ch) {
            break;
        }
        token_start = i;
    }
    let mut token_end = start;
    while token_end < statement.len() {
        let ch = statement[token_end..].chars().next().unwrap();
        if !is_word(ch) {
            break;
        }
        token_end += ch.len_utf8();
    }
    if token_start == token_end {
        token_end = next_char_end(statement, token_start);
    }
    token_start..token_end
}

fn unmodeled_tsql(statement: &str) -> bool {
    let dialect = MsSqlDialect {};
    let Ok(tokens) = Tokenizer::new(&dialect, statement).tokenize() else {
        return true;
    };
    let words: Vec<String> = tokens
        .iter()
        .filter_map(|token| match token {
            Token::Word(word) => Some(word.value.to_ascii_uppercase()),
            _ => None,
        })
        .collect();
    let contains_pair = |first: &str, second: &str| {
        words
            .windows(2)
            .any(|pair| pair[0] == first && pair[1] == second)
    };
    words
        .iter()
        .any(|word| word.starts_with('@') || word.starts_with('#'))
        || ["DECLARE", "EXEC", "EXECUTE", "MERGE"]
            .iter()
            .any(|word| words.first().is_some_and(|first| first == word))
        || contains_pair("CROSS", "APPLY")
        || contains_pair("OUTER", "APPLY")
        || contains_pair("FOR", "JSON")
        || contains_pair("FOR", "XML")
        || words.iter().any(|word| word == "PIVOT")
        || words
            .windows(2)
            .any(|pair| pair[0] == "OPTION" && pair[1] == "(")
        || words
            .windows(2)
            .any(|pair| pair[0] == "WITH" && pair[1] == "(")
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
            text.len(),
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

    #[test]
    fn errors_mark_the_offending_token_and_clean_parser_location_text() {
        let sql = "SELECT N'café 😀' FROM dbo.T TOP 10";
        let diagnostics = check(sql, DriverDialect::SqlServer);
        let diagnostic = diagnostics
            .first()
            .expect("invalid TOP placement should be marked");
        assert_eq!(&sql[diagnostic.range.clone()], "TOP");
        assert!(
            !diagnostic
                .message
                .to_ascii_lowercase()
                .contains("sql parser error:")
        );
        assert!(!diagnostic.message.contains("at Line:"));
    }

    #[test]
    fn unsupported_tsql_detection_ignores_strings_and_comments() {
        let valid = [
            "SELECT 'CROSS APPLY OPTION (', 1",
            "SELECT 1 -- FOR JSON
",
            "SELECT 1 /* PIVOT / WITH (NOLOCK) */",
        ];
        for statement in valid {
            assert!(
                check(statement, DriverDialect::SqlServer).is_empty(),
                "{statement}"
            );
        }
        assert!(
            check(
                "SELECT * FROM t OPTION (RECOMPILE)",
                DriverDialect::SqlServer
            )
            .is_empty()
        );
        assert!(
            check(
                "SELECT * FROM t CROSS APPLY dbo.f(t.id)",
                DriverDialect::SqlServer
            )
            .is_empty()
        );
    }

    #[test]
    fn incomplete_input_is_suppressed_only_when_the_caret_is_at_its_end() {
        let sql = "SELECT * FROM";
        let diagnostics = diagnose(
            sql,
            DriverDialect::Postgres,
            &CompletionCatalog::default(),
            &CompletionScope::default(),
            4,
        );
        assert!(!diagnostics.is_empty());
    }

    #[test]
    fn supported_statement_corpus_has_no_false_positive_diagnostics() {
        let corpus = [
            (
                DriverDialect::SqlServer,
                "SELECT TOP 5 Id FROM dbo.Users ORDER BY Id",
            ),
            (
                DriverDialect::SqlServer,
                "WITH c AS (SELECT Id FROM dbo.Users) SELECT Id FROM c",
            ),
            (
                DriverDialect::SqlServer,
                "INSERT INTO dbo.Users (Id) VALUES (1)",
            ),
            (
                DriverDialect::SqlServer,
                "UPDATE dbo.Users SET Name = 'x' WHERE Id = 1",
            ),
            (
                DriverDialect::SqlServer,
                "DELETE FROM dbo.Users WHERE Id = 1",
            ),
            (
                DriverDialect::SqlServer,
                "SELECT CASE WHEN Id > 0 THEN 1 ELSE 0 END FROM dbo.Users",
            ),
            (
                DriverDialect::SqlServer,
                "SELECT u.Id FROM dbo.Users AS u WHERE u.Id IN (1, 2)",
            ),
            (
                DriverDialect::Postgres,
                "SELECT id, name FROM public.users WHERE id = $1",
            ),
            (
                DriverDialect::Postgres,
                "WITH c AS (SELECT id FROM users) SELECT id FROM c",
            ),
            (
                DriverDialect::Postgres,
                "INSERT INTO users (id) VALUES (1) RETURNING id",
            ),
            (
                DriverDialect::Postgres,
                "UPDATE users SET name = 'x' WHERE id = 1",
            ),
            (DriverDialect::Postgres, "DELETE FROM users WHERE id = 1"),
            (
                DriverDialect::Postgres,
                "SELECT id::text FROM users ORDER BY id LIMIT 10",
            ),
            (
                DriverDialect::Postgres,
                "SELECT COALESCE(name, 'none') FROM users",
            ),
            (
                DriverDialect::Mysql,
                "SELECT id, IFNULL(name, '') FROM users WHERE id = ?",
            ),
            (
                DriverDialect::Mysql,
                "WITH c AS (SELECT id FROM users) SELECT id FROM c",
            ),
            (DriverDialect::Mysql, "INSERT INTO users (id) VALUES (1)"),
            (
                DriverDialect::Mysql,
                "UPDATE users SET name = 'x' WHERE id = 1",
            ),
            (DriverDialect::Mysql, "DELETE FROM users WHERE id = 1"),
            (
                DriverDialect::Mysql,
                "SELECT id FROM users ORDER BY id LIMIT 10",
            ),
            (
                DriverDialect::Mysql,
                "SELECT CASE WHEN id > 0 THEN 1 ELSE 0 END FROM users",
            ),
            (
                DriverDialect::Oracle,
                "SELECT id, NVL(name, 'none') FROM users WHERE id = :id",
            ),
            (
                DriverDialect::Oracle,
                "WITH c AS (SELECT id FROM users) SELECT id FROM c",
            ),
            (DriverDialect::Oracle, "INSERT INTO users (id) VALUES (1)"),
            (
                DriverDialect::Oracle,
                "UPDATE users SET name = 'x' WHERE id = 1",
            ),
            (DriverDialect::Oracle, "DELETE FROM users WHERE id = 1"),
            (
                DriverDialect::Oracle,
                "SELECT TO_DATE('2024-01-01', 'YYYY-MM-DD') FROM dual",
            ),
            (
                DriverDialect::Oracle,
                "SELECT id FROM users ORDER BY id FETCH FIRST 10 ROWS ONLY",
            ),
        ];
        for (dialect, statement) in corpus {
            assert!(
                check(statement, dialect).is_empty(),
                "{dialect:?}: {statement}"
            );
        }
    }
}
