//! Conservative, local SQL syntax diagnostics for the query editor.
//!
//! Diagnostics are advisory: this pass only parses statement families with broad sqlparser
//! coverage, and deliberately suppresses incomplete input at the document caret.

use std::{
    collections::HashSet,
    ops::{ControlFlow, Range},
};

use rustgrid_core::DriverDialect;
use sqlparser::{
    ast::{self, ObjectNamePart, TableFactor, VisitMut, VisitorMut},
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
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SqlDiagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
}

/// Analyze a snapshot without accessing a connection. Object warnings use only loaded catalog
/// snapshots and never trigger a database query.
pub(crate) fn diagnose(
    text: &str,
    dialect: DriverDialect,
    catalog: &CompletionCatalog,
    scope: &CompletionScope,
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
        let word = first_word(statement, mysql);
        let first = &statement[word.clone()];
        if !matches!(
            first.to_ascii_uppercase().as_str(),
            "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE"
        ) {
            let start = range.start + word.start;
            let end = range.start + word.end;
            // A word the caret still touches is being typed.
            if !(start..=end).contains(&caret)
                && let Some(message) = misplaced_first_word(first, &statement[word.end..], dialect)
            {
                diagnostics.push(SqlDiagnostic {
                    range: start..end,
                    severity: Severity::Error,
                    message,
                });
            }
            continue;
        }
        if dialect == DriverDialect::SqlServer && unmodeled_tsql(statement) {
            continue;
        }
        let parser_dialect = sql::sqlparser_dialect(dialect);
        match Parser::parse_sql(parser_dialect.as_ref(), statement) {
            Err(error) => {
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
            Ok(mut statements) => {
                let mut collector = RelationCollector::default();
                for parsed in &mut statements {
                    let _ = parsed.visit(&mut collector);
                }
                diagnostics.extend(unknown_object_warnings(
                    statement,
                    range.start,
                    &collector,
                    catalog,
                    scope,
                    dialect,
                ));
            }
        }
    }
    diagnostics
}

/// The first word of a statement, after any white space and comments; empty when it starts with
/// something else.
pub(super) fn first_word(statement: &str, mysql: bool) -> Range<usize> {
    let mut at = 0;
    loop {
        let rest = &statement[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        let comment = if trimmed.starts_with("--") || (mysql && trimmed.starts_with('#')) {
            trimmed.find('\n')
        } else if trimmed.starts_with("/*") {
            trimmed.find("*/").map(|end| end + 2)
        } else {
            let len = trimmed
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .unwrap_or(trimmed.len());
            return at..at + len;
        };
        match comment {
            Some(len) => at += len,
            None => return statement.len()..statement.len(),
        }
    }
}

/// Why no engine runs a statement that starts with `first`: a clause left without its statement
/// (`TOP 10 SELECT ...`), or a misspelt verb. Any other word may start a statement this parser does
/// not model, or name a T-SQL procedure, so it is left to the server.
fn misplaced_first_word(first: &str, rest: &str, dialect: DriverDialect) -> Option<String> {
    let word = first.to_ascii_uppercase();
    let clause = match word.as_str() {
        "TOP" | "WHERE" | "GROUP" | "ORDER" | "HAVING" | "JOIN" | "INNER" | "LEFT" | "RIGHT"
        | "CROSS" | "ON" | "AND" | "OR" | "LIMIT" | "OFFSET" | "UNION" | "INTO" | "DISTINCT" => {
            true
        }
        // ClickHouse, and some engines behind ODBC, accept `FROM t SELECT ...`.
        "FROM" => !matches!(dialect, DriverDialect::ClickHouse | DriverDialect::Generic),
        _ => false,
    };
    if clause {
        return Some(t!("query.diagnostic.statement_start", word = word).to_string());
    }
    let (verb, _) = [
        ("SELECT", "FROM"),
        ("INSERT", "INTO"),
        ("UPDATE", "SET"),
        ("DELETE", "FROM"),
    ]
    .into_iter()
    .find(|(verb, companion)| {
        one_slip_apart(&word, verb)
            && rest
                .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .any(|part| part.eq_ignore_ascii_case(companion))
    })?;
    Some(t!("query.diagnostic.did_you_mean", word = first, verb = verb).to_string())
}

/// Whether one missing, extra, wrong or swapped letter separates the two words.
fn one_slip_apart(typed: &str, verb: &str) -> bool {
    let typed: Vec<char> = typed.chars().collect();
    let verb: Vec<char> = verb.chars().collect();
    let same = typed.iter().zip(&verb).take_while(|(a, b)| a == b).count();
    let (a, b) = (&typed[same..], &verb[same..]);
    match (a, b) {
        ([], []) => false,
        ([x, y, a @ ..], [p, q, b @ ..]) if x == q && y == p && a == b => true,
        _ => {
            a.get(1..).is_some_and(|a| a == b)
                || b.get(1..).is_some_and(|b| a == b)
                || matches!((a, b), ([_, a @ ..], [_, b @ ..]) if a == b)
        }
    }
}

#[derive(Default)]
struct RelationCollector {
    ctes: HashSet<String>,
    aliases: HashSet<String>,
    relations: Vec<RelationReference>,
}

struct RelationReference {
    parts: Vec<String>,
    table_start: (u64, u64),
    table_end: (u64, u64),
}

impl VisitorMut for RelationCollector {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut ast::Query) -> ControlFlow<Self::Break> {
        if let Some(with) = &query.with {
            self.ctes.extend(
                with.cte_tables
                    .iter()
                    .map(|cte| cte.alias.name.value.to_ascii_lowercase()),
            );
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<Self::Break> {
        if let TableFactor::Table {
            name, alias, args, ..
        } = factor
        {
            if let Some(alias) = alias {
                self.aliases.insert(alias.name.value.to_ascii_lowercase());
            }
            if args.is_none() {
                let parts: Vec<_> = name
                    .0
                    .iter()
                    .filter_map(ObjectNamePart::as_ident)
                    .map(|identifier| identifier.value.clone())
                    .collect();
                if let Some(identifier) = name.0.last().and_then(ObjectNamePart::as_ident)
                    && !parts.is_empty()
                {
                    self.relations.push(RelationReference {
                        parts,
                        table_start: (identifier.span.start.line, identifier.span.start.column),
                        table_end: (identifier.span.end.line, identifier.span.end.column),
                    });
                }
            }
        }
        ControlFlow::Continue(())
    }
}

fn unknown_object_warnings(
    statement: &str,
    statement_start: usize,
    collector: &RelationCollector,
    catalog: &CompletionCatalog,
    scope: &CompletionScope,
    dialect: DriverDialect,
) -> Vec<SqlDiagnostic> {
    if !scope.supports_schemas {
        return Vec::new();
    }
    let (Some(connection), Some(database)) = (scope.connection_index, scope.database.as_deref())
    else {
        return Vec::new();
    };
    if !catalog
        .loaded_databases
        .iter()
        .any(|(loaded_connection, loaded_database)| {
            *loaded_connection == connection && loaded_database.eq_ignore_ascii_case(database)
        })
    {
        return Vec::new();
    }
    let Some(schemas) = catalog
        .schemas
        .iter()
        .find(|((loaded_connection, loaded_database), _)| {
            *loaded_connection == connection && loaded_database.eq_ignore_ascii_case(database)
        })
        .map(|(_, schemas)| schemas)
    else {
        return Vec::new();
    };
    let default_schema = match dialect {
        DriverDialect::SqlServer => Some("dbo"),
        DriverDialect::Postgres => Some("public"),
        DriverDialect::Oracle => Some("USER"),
        _ => None,
    };
    let mut diagnostics = Vec::new();
    for relation in &collector.relations {
        let (schema, table) = match relation.parts.as_slice() {
            [table] => {
                let table = table.as_str();
                if collector.ctes.contains(&table.to_ascii_lowercase())
                    || collector.aliases.contains(&table.to_ascii_lowercase())
                    || is_temp_or_variable(table)
                {
                    continue;
                }
                let selected = scope.schema.as_deref();
                if selected.is_some_and(|selected| {
                    schema_has_table(catalog, connection, database, selected, table)
                }) || default_schema.is_some_and(|default| {
                    schema_has_table(catalog, connection, database, default, table)
                }) {
                    continue;
                }
                let Some(suggestion) = catalog_table_in_other_schema(
                    catalog,
                    connection,
                    database,
                    table,
                    selected,
                    default_schema,
                ) else {
                    continue;
                };
                let range = relation_range(statement, statement_start, relation);
                diagnostics.push(SqlDiagnostic {
                    range,
                    severity: Severity::Warning,
                    message: format!("{}: {}", t!("query.diagnostic.table_in_schema"), suggestion),
                });
                continue;
            }
            [schema, table] => (schema.as_str(), table.as_str()),
            [object_database, schema, table] => {
                if !object_database.eq_ignore_ascii_case(database) {
                    continue;
                }
                (schema.as_str(), table.as_str())
            }
            _ => continue,
        };
        if is_system_schema(schema)
            || is_temp_or_variable(table)
            || collector.ctes.contains(&table.to_ascii_lowercase())
            || collector.aliases.contains(&table.to_ascii_lowercase())
        {
            continue;
        }
        if !schemas
            .iter()
            .any(|known| known.eq_ignore_ascii_case(schema))
        {
            continue;
        }
        if schema_has_table(catalog, connection, database, schema, table) {
            continue;
        }
        let range = relation_range(statement, statement_start, relation);
        diagnostics.push(SqlDiagnostic {
            range,
            severity: Severity::Warning,
            message: format!(
                "{}: {}.{}",
                t!("query.diagnostic.unknown_table"),
                schema,
                table
            ),
        });
    }
    diagnostics
}

fn schema_has_table(
    catalog: &CompletionCatalog,
    connection: usize,
    database: &str,
    schema: &str,
    table: &str,
) -> bool {
    catalog
        .tables
        .iter()
        .find(|((loaded_connection, loaded_database), _)| {
            *loaded_connection == connection && loaded_database.eq_ignore_ascii_case(database)
        })
        .is_some_and(|(_, tables)| {
            tables.iter().any(|name| {
                name.split_once('.')
                    .is_some_and(|(known_schema, known_table)| {
                        known_schema.eq_ignore_ascii_case(schema)
                            && known_table.eq_ignore_ascii_case(table)
                    })
            })
        })
}

fn catalog_table_in_other_schema(
    catalog: &CompletionCatalog,
    connection: usize,
    database: &str,
    table: &str,
    selected_schema: Option<&str>,
    default_schema: Option<&str>,
) -> Option<String> {
    let tables = catalog
        .tables
        .iter()
        .find(|((loaded_connection, loaded_database), _)| {
            *loaded_connection == connection && loaded_database.eq_ignore_ascii_case(database)
        })?
        .1;
    tables.iter().find_map(|name| {
        let (schema, object) = name.split_once('.')?;
        (object.eq_ignore_ascii_case(table)
            && !is_system_schema(schema)
            && !selected_schema.is_some_and(|selected| selected.eq_ignore_ascii_case(schema))
            && !default_schema.is_some_and(|default| default.eq_ignore_ascii_case(schema)))
        .then(|| name.clone())
    })
}

fn is_temp_or_variable(name: &str) -> bool {
    name.starts_with('#') || name.starts_with('@')
}

fn is_system_schema(schema: &str) -> bool {
    ["sys", "information_schema", "pg_catalog"]
        .iter()
        .any(|system| schema.eq_ignore_ascii_case(system))
}

fn relation_range(
    statement: &str,
    statement_start: usize,
    relation: &RelationReference,
) -> Range<usize> {
    statement_start
        + source_location_offset(statement, relation.table_start.0, relation.table_start.1)
        ..statement_start
            + source_location_offset(statement, relation.table_end.0, relation.table_end.1)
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

fn source_location_offset(source: &str, line: u64, column: u64) -> usize {
    let line_start = source
        .split_inclusive('\n')
        .take(line.saturating_sub(1) as usize)
        .map(str::len)
        .sum::<usize>();
    let line_text = source.get(line_start..).unwrap_or_default();
    line_start
        + line_text
            .chars()
            .take(column.saturating_sub(1) as usize)
            .map(char::len_utf8)
            .sum::<usize>()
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
    fn flags_statements_that_cannot_start_with_their_first_word() {
        for (sql, dialect, marked) in [
            (
                "TOP 10\nSELECT\n  *\nFROM\n  CyD.Cambios",
                DriverDialect::SqlServer,
                "TOP",
            ),
            (
                "SELECT 1;\n-- nota\nWHERE id = 1",
                DriverDialect::Postgres,
                "WHERE",
            ),
            ("FROM t SELECT 1", DriverDialect::Mysql, "FROM"),
            ("selct * from t", DriverDialect::SqlServer, "selct"),
            ("DELTE FROM t", DriverDialect::Oracle, "DELTE"),
            ("SELECTT 1 FROM t", DriverDialect::Sqlite, "SELECTT"),
        ] {
            let found = check(sql, dialect);
            assert_eq!(found.len(), 1, "{sql}");
            assert_eq!(&sql[found[0].range.clone()], marked);
        }
        for (sql, dialect) in [
            ("FROM t SELECT 1", DriverDialect::ClickHouse),
            ("sp_help 'dbo.t'", DriverDialect::SqlServer),
            ("Updates 1", DriverDialect::SqlServer),
            ("VALUES (1)", DriverDialect::Postgres),
            // Still being typed.
            ("FROM", DriverDialect::Mysql),
            ("-- solo un comentario", DriverDialect::Mysql),
        ] {
            assert!(check(sql, dialect).is_empty(), "{sql}");
        }
    }

    #[test]
    fn a_leading_comment_does_not_hide_an_error() {
        for sql in [
            "-- nota\nSELECT 1 FROM t TOP 10 x",
            "/* nota */ SELECT 1 FROM t TOP 10 x",
        ] {
            assert_eq!(check(sql, DriverDialect::SqlServer).len(), 1, "{sql}");
        }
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

    fn schema_catalog(loaded: bool) -> CompletionCatalog {
        let mut catalog = CompletionCatalog::default();
        catalog.schemas.insert(
            (0, "appdb".into()),
            vec!["dbo".into(), "CyD".into(), "sys".into(), "other".into()],
        );
        catalog.tables.insert(
            (0, "appdb".into()),
            vec![
                "dbo.Users".into(),
                "CyD.Matriz".into(),
                "other.Elsewhere".into(),
            ],
        );
        if loaded {
            catalog.loaded_databases.insert((0, "appdb".into()));
        }
        catalog
    }

    fn schema_scope(selected: Option<&str>) -> CompletionScope {
        CompletionScope {
            connection_index: Some(0),
            database: Some("appdb".into()),
            schema: selected.map(str::to_string),
            supports_schemas: true,
            dialect: DriverDialect::SqlServer,
            key_value: false,
        }
    }

    #[test]
    fn warns_for_an_unqualified_table_found_only_in_another_schema() {
        let sql = "SELECT * FROM Matriz";
        let diagnostics = diagnose(
            sql,
            DriverDialect::SqlServer,
            &schema_catalog(true),
            &schema_scope(Some("dbo")),
            sql.len(),
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].severity, Severity::Warning);
        assert_eq!(&sql[diagnostics[0].range.clone()], "Matriz");
        assert!(diagnostics[0].message.contains("CyD.Matriz"));
    }

    #[test]
    fn warns_for_a_missing_table_only_when_its_schema_is_loaded() {
        let sql = "SELECT * FROM CyD.Missing";
        let diagnostics = diagnose(
            sql,
            DriverDialect::SqlServer,
            &schema_catalog(true),
            &schema_scope(None),
            sql.len(),
        );
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(&sql[diagnostics[0].range.clone()], "Missing");
        assert!(diagnostics[0].message.contains("CyD.Missing"));
        assert!(
            diagnose(
                sql,
                DriverDialect::SqlServer,
                &schema_catalog(false),
                &schema_scope(None),
                sql.len()
            )
            .is_empty()
        );
    }

    #[test]
    fn known_default_and_selected_objects_are_quiet() {
        for sql in ["SELECT * FROM Users", "SELECT * FROM CyD.Matriz"] {
            assert!(
                diagnose(
                    sql,
                    DriverDialect::SqlServer,
                    &schema_catalog(true),
                    &schema_scope(Some("CyD")),
                    sql.len()
                )
                .is_empty(),
                "{sql}"
            );
        }
    }

    #[test]
    fn object_warnings_ignore_ctes_aliases_temps_system_schemas_functions_and_other_databases() {
        let catalog = schema_catalog(true);
        let scope = schema_scope(Some("dbo"));
        for sql in [
            "WITH Matriz AS (SELECT 1 AS Id) SELECT * FROM Matriz",
            "SELECT * FROM dbo.Users AS Matriz",
            "SELECT * FROM #Matriz",
            "SELECT * FROM @Matriz",
            "SELECT * FROM sys.Missing",
            "SELECT * FROM INFORMATION_SCHEMA.Missing",
            "SELECT * FROM pg_catalog.Missing",
            "SELECT * FROM dbo.fn(1)",
            "SELECT * FROM otherdb.CyD.Missing",
        ] {
            assert!(
                diagnose(sql, DriverDialect::SqlServer, &catalog, &scope, sql.len()).is_empty(),
                "{sql}"
            );
        }
    }

    #[test]
    fn unknown_table_ranges_use_ast_spans_after_multibyte_text() {
        let sql = "SELECT N'café 😀' AS note FROM CyD.Missing";
        let diagnostics = diagnose(
            sql,
            DriverDialect::SqlServer,
            &schema_catalog(true),
            &schema_scope(None),
            sql.len(),
        );
        let warning = diagnostics.first().expect("missing table warning");
        assert_eq!(&sql[warning.range.clone()], "Missing");
    }
}
