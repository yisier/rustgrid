//! SQL language helpers built on mature third-party crates: `sqlparser` for tokenizing /
//! keyword metadata and `sqlformat` for beautifying, so the app does not hand-roll a SQL lexer.

use sqlparser::ast::{SetExpr, Statement};
use sqlparser::dialect::{
    Dialect, GenericDialect, MsSqlDialect, MySqlDialect, OracleDialect, PostgreSqlDialect,
};
use sqlparser::keywords::Keyword;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Location, Token, TokenWithSpan, Tokenizer, Whitespace};

use rustgrid_core::{DriverDialect, RoutineKind};

/// The `sqlparser` dialect family for an engine. Engines without a dedicated mapping fall back to
/// the permissive generic dialect (which at least understands `"`-quoted identifiers).
pub fn sqlparser_dialect(dialect: DriverDialect) -> Box<dyn Dialect> {
    match dialect {
        DriverDialect::Mysql => Box::new(MySqlDialect {}),
        DriverDialect::Postgres => Box::new(PostgreSqlDialect {}),
        DriverDialect::Oracle => Box::new(OracleDialect {}),
        DriverDialect::SqlServer
        | DriverDialect::Sqlite
        | DriverDialect::ClickHouse
        | DriverDialect::Db2
        | DriverDialect::Generic => Box::new(GenericDialect {}),
    }
}

/// Whether the engine qualifies object names with a schema (`schema.name`) rather than a database.
/// SQL Server, PostgreSQL and Oracle all nest the tree as database → schema → objects, and their
/// `CREATE ... VIEW`/routine names parse as schema-qualified.
pub fn is_schema_qualified(dialect: DriverDialect) -> bool {
    matches!(dialect, DriverDialect::Postgres | DriverDialect::Oracle)
}

/// A coarse token category used only for syntax coloring.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SqlToken {
    Keyword,
    Identifier,
    String,
    Number,
    Comment,
}

/// A byte range of `sql` together with the category used to color it.
#[derive(Clone, Copy, Debug)]
pub struct SqlSpan {
    pub start: usize,
    pub end: usize,
    pub token: SqlToken,
}

/// Tokenize `sql` with the MySQL dialect and return the colorable spans.
pub fn highlight(sql: &str) -> Vec<SqlSpan> {
    highlight_for(sql, &MySqlDialect {})
}

/// Tokenize `sql` with `dialect` and return the colorable spans.
pub fn highlight_for(sql: &str, dialect: &dyn Dialect) -> Vec<SqlSpan> {
    if sql.is_empty() {
        return Vec::new();
    }

    let mut tokenizer = Tokenizer::new(dialect, sql);
    let Ok(tokens) = tokenizer.tokenize_with_location() else {
        return Vec::new();
    };

    let starts = line_starts(sql);
    let mut spans = Vec::new();
    for TokenWithSpan { token, span } in tokens {
        let Some(kind) = classify(&token) else {
            continue;
        };
        let start = location_to_offset(sql, &starts, span.start);
        let end = location_to_offset(sql, &starts, span.end);
        if start < end && end <= sql.len() {
            spans.push(SqlSpan {
                start,
                end,
                token: kind,
            });
        }
    }
    spans
}

/// Beautify `sql` using `sqlformat` (uppercasing keywords). `[bracketed identifiers]` are
/// treated as quoted names on every connection, not only SQL Server ones: users paste SQL Server
/// scripts into MySQL/PostgreSQL tabs (Navicat formats them the same way), and the generic
/// tokenizer would turn `[dbo]` into `[ dbo ]`, changing the object name.
pub fn format(sql: &str) -> String {
    sqlformat::format(
        sql,
        &sqlformat::QueryParams::None,
        &sqlformat::FormatOptions {
            uppercase: Some(true),
            dialect: sqlformat::Dialect::SQLServer,
            ..Default::default()
        },
    )
}

/// Every keyword understood by `sqlparser`, used as completion candidates.
pub fn keywords() -> &'static [&'static str] {
    sqlparser::keywords::ALL_KEYWORDS
}

/// The keywords and multi-word clauses SQL is actually written with, **in the order completion
/// offers them**: the list is the priority, most-typed first, so `se` leads with `SELECT` (not
/// `SET`) and `fr` with `FROM` (not `FRAME_ROW`/`FREE`/`FREEZE`). Multi-word entries are offered
/// as one completion (`ORDER BY`, `LEFT OUTER JOIN`, ...). Modelled on DBX's
/// `COMMON_SQL_KEYWORDS` and `JOIN_MODIFIER_KEYWORD_PHRASES` (functions and data types stay in
/// their own completion groups). Keywords outside this list follow, closest match first.
pub const COMMON_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "LEFT",
    "LEFT JOIN",
    "LEFT OUTER JOIN",
    "RIGHT",
    "RIGHT JOIN",
    "RIGHT OUTER JOIN",
    "INNER",
    "INNER JOIN",
    "OUTER",
    "FULL",
    "FULL JOIN",
    "FULL OUTER JOIN",
    "CROSS",
    "CROSS JOIN",
    "NATURAL",
    "NATURAL JOIN",
    "ON",
    "USING",
    "AS",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "GROUP",
    "GROUP BY",
    "ORDER",
    "ORDER BY",
    "PARTITION",
    "PARTITION BY",
    "BY",
    "ASC",
    "DESC",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "DISTINCT",
    "UNION",
    "UNION ALL",
    "ALL",
    "INSERT",
    "INSERT INTO",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "VIEW",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "ALTER",
    "DROP",
    "ADD",
    "COLUMN",
    "INDEX",
    "PRIMARY",
    "PRIMARY KEY",
    "KEY",
    "FOREIGN",
    "FOREIGN KEY",
    "REFERENCES",
    "CONSTRAINT",
    "DEFAULT",
    "CHECK",
    "UNIQUE",
    "COLLATE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRANSACTION",
    "START",
    "TEMPORARY",
    "SCHEMA",
    "DATABASE",
    "USE",
    "RENAME",
    "CASCADE",
    "RESTRICT",
    "RETURNS",
    "LANGUAGE",
    "GRANT",
    "REVOKE",
    "ROLE",
    "FIRST",
    "LAST",
    "ROWS",
    "LEVEL",
    "DO",
    "VARYING",
    "NULLS",
    "FETCH",
    "ONLY",
    "ROLLUP",
    "CUBE",
    "UNBOUNDED",
    "PRECEDING",
    "FOLLOWING",
    "SAVEPOINT",
    "RELEASE",
    "PREPARE",
    "EXECUTE",
    "DEALLOCATE",
    "ISOLATION",
    "SERIALIZABLE",
    "REPEATABLE",
    "READ",
    "COMMITTED",
    "UNCOMMITTED",
    "CALL",
    "PROCEDURE",
    "FUNCTION",
    "TRIGGER",
    "TYPE",
    "ENUM",
    "ALWAYS",
    "PARTIAL",
    "MAXVALUE",
    "GROUPING",
    "TRUNCATE",
    "EXPLAIN",
    "ANALYZE",
    "WITH",
    "RECURSIVE",
    "OVER",
    "CAST",
];

/// Whether `keyword` is one of [`COMMON_KEYWORDS`]. The comparison ignores case: `sqlparser`'s
/// list is upper-case while dialects differ in how they spell the same word.
pub fn is_common_keyword(keyword: &str) -> bool {
    COMMON_KEYWORDS
        .iter()
        .any(|common| common.eq_ignore_ascii_case(keyword))
}

/// Dialect-specific keywords and multi-word clauses beyond [`COMMON_KEYWORDS`], adapted from
/// DBX's `DATABASE_SQL_KEYWORDS`. Entries already offered as a keyword or built-in function are
/// skipped by the completion provider.
pub fn dialect_keywords(dialect: DriverDialect) -> &'static [&'static str] {
    match dialect {
        DriverDialect::Mysql => MYSQL_KEYWORDS,
        DriverDialect::Postgres => POSTGRES_KEYWORDS,
        DriverDialect::Sqlite => SQLITE_KEYWORDS,
        DriverDialect::SqlServer => SQLSERVER_KEYWORDS,
        DriverDialect::Oracle => ORACLE_KEYWORDS,
        DriverDialect::ClickHouse => CLICKHOUSE_KEYWORDS,
        DriverDialect::Db2 => DB2_KEYWORDS,
        DriverDialect::Generic => &[],
    }
}

const MYSQL_KEYWORDS: &[&str] = &[
    "AUTO_INCREMENT",
    "COMMENT",
    "UNSIGNED",
    "ZEROFILL",
    "ENGINE",
    "CHARSET",
    "COLLATE",
    "ENUM",
    "JSON",
    "BOOL",
    "BOOLEAN",
    "MEDIUMINT",
    "TINYTEXT",
    "MEDIUMTEXT",
    "LONGTEXT",
    "TINYBLOB",
    "MEDIUMBLOB",
    "LONGBLOB",
    "SHOW",
    "DESCRIBE",
    "REPLACE",
    "REPEAT",
    "DATABASE",
    "SCHEMA",
    "USER",
    "CURRENT_USER",
    "DUPLICATE KEY",
    "ON DUPLICATE KEY UPDATE",
    "FORCE INDEX",
    "IGNORE INDEX",
    "USE INDEX",
    "BINARY LOGS",
    "BINLOG EVENTS",
    "PROCESSLIST",
    "REGEXP",
    "RLIKE",
    "WINDOW",
    "FOR UPDATE",
];

const POSTGRES_KEYWORDS: &[&str] = &[
    "SHOW",
    "TEMP",
    "SEQUENCE",
    "INCREMENT",
    "MINVALUE",
    "CYCLE",
    "OVERLAPS",
    "INCLUDE",
    "PUBLIC",
    "WITHIN",
    "WITHIN GROUP",
    "COMMENT",
    "BIGSERIAL",
    "JSON",
    "JSONB",
    "SMALLSERIAL",
    "SERIAL",
    "UUID",
    "INET",
    "CIDR",
    "MACADDR",
    "MACADDR8",
    "TSVECTOR",
    "TSQUERY",
    "BYTEA",
    "BOOLEAN",
    "TIMESTAMPTZ",
    "TIMETZ",
    "INTERVAL",
    "INT2",
    "INT4",
    "INT8",
    "FLOAT4",
    "FLOAT8",
    "MONEY",
    "VARBIT",
    "DOUBLE PRECISION",
    "RETURNING",
    "ILIKE",
    "SIMILAR TO",
    "ON CONFLICT",
    "DO NOTHING",
    "DO UPDATE",
    "GENERATED",
    "IDENTITY",
    "MATERIALIZED",
    "MATERIALIZED VIEW",
    "VACUUM",
    "FOR UPDATE",
];

const SQLITE_KEYWORDS: &[&str] = &[
    "AUTOINCREMENT",
    "INTEGER",
    "BLOB",
    "BOOLEAN",
    "WITHOUT ROWID",
    "VACUUM",
    "PRAGMA",
    "JSON_EXTRACT",
    "JSON_SET",
    "STRFTIME",
];

const SQLSERVER_KEYWORDS: &[&str] = &[
    "TOP",
    "IDENTITY",
    "IDENTITY_INSERT",
    "UNIQUEIDENTIFIER",
    "INTEGER",
    "ROWVERSION",
    "HIERARCHYID",
    "SQL_VARIANT",
    "GEOMETRY",
    "GEOGRAPHY",
    "NVARCHAR",
    "DATETIME2",
    "DATETIMEOFFSET",
    "BIT",
    "GO",
    "MERGE",
    "OUTPUT",
    "TRY_CAST",
    "TRY_CONVERT",
    "OPENJSON",
    "JSON_VALUE",
    "JSON_QUERY",
    "NOCOUNT",
    "XACT_ABORT",
    "ANSI_NULLS",
    "ANSI_PADDING",
    "ANSI_WARNINGS",
    "ANSI_DEFAULTS",
    "ARITHABORT",
    "ARITHIGNORE",
    "QUOTED_IDENTIFIER",
    "IMPLICIT_TRANSACTIONS",
    "TRANSACTION ISOLATION LEVEL",
    "DATEFIRST",
    "DATEFORMAT",
    "DEADLOCK_PRIORITY",
    "LOCK_TIMEOUT",
    "ROWCOUNT",
    "TEXTSIZE",
    "STATISTICS IO",
    "STATISTICS TIME",
    "STATISTICS XML",
    "SHOWPLAN_ALL",
    "SHOWPLAN_TEXT",
    "SHOWPLAN_XML",
    "DECLARE",
    "EXEC",
    "EXECUTE",
    "PRINT",
    "RETURN",
    "IF",
    "WHILE",
    "BREAK",
    "CONTINUE",
    "GOTO",
    "WAITFOR",
    "RAISERROR",
    "THROW",
    "TRY",
    "CATCH",
    "BEGIN TRY",
    "BEGIN CATCH",
    "BEGIN TRANSACTION",
    "COMMIT TRANSACTION",
    "ROLLBACK TRANSACTION",
    "SAVE TRANSACTION",
    "TRIGGER",
    "PROCEDURE",
    "FUNCTION",
    "RETURNS",
    "PIVOT",
    "UNPIVOT",
    "CROSS APPLY",
    "OUTER APPLY",
    "OPTION",
    "RECOMPILE",
    "MAXRECURSION",
    "IIF",
    "CHOOSE",
    "STRING_AGG",
    "OBJECT_ID",
    "SCOPE_IDENTITY",
    "IDENT_CURRENT",
    "SP_EXECUTESQL",
    "SYSTEM_USER",
    "SESSION_USER",
    "CURRENT_USER",
    "USER_NAME",
    "SCHEMA_NAME",
    "DATABASEPROPERTYEX",
    "XACT_STATE",
    "ERROR_MESSAGE",
    "ERROR_NUMBER",
    "ERROR_SEVERITY",
    "ERROR_STATE",
    "ERROR_LINE",
    "ERROR_PROCEDURE",
];

const ORACLE_KEYWORDS: &[&str] = &[
    "BULK COLLECT",
    "CONNECT BY",
    "DATABASE LINK",
    "EXECUTE IMMEDIATE",
    "FLASHBACK",
    "FOR UPDATE",
    "MATERIALIZED VIEW",
    "MERGE",
    "MINUS",
    "ORDER SIBLINGS BY",
    "OR REPLACE",
    "PACKAGE BODY",
    "PURGE",
    "RETURNING INTO",
    "SEQUENCE",
    "START WITH",
    "TYPE BODY",
    "BFILE",
    "BINARY_DOUBLE",
    "BINARY_FLOAT",
    "BLOB",
    "CLOB",
    "DOUBLE PRECISION",
    "INTERVAL DAY TO SECOND",
    "INTERVAL YEAR TO MONTH",
    "LONG",
    "LONG RAW",
    "NCLOB",
    "NUMBER",
    "NVARCHAR2",
    "RAW",
    "ROWID",
    "TIMESTAMP WITH LOCAL TIME ZONE",
    "TIMESTAMP WITH TIME ZONE",
    "UROWID",
    "VARCHAR2",
    "XMLTYPE",
];

const CLICKHOUSE_KEYWORDS: &[&str] = &[
    "COMMENT",
    "FINAL",
    "PREWHERE",
    "SAMPLE",
    "TOTALS",
    "ROLLUP",
    "CUBE",
    "GLOBAL",
    "ARRAY",
    "ENGINE",
    "PARTITION",
    "TTL",
    "CODEC",
    "SETTINGS",
    "FORMAT",
    "OUTFILE",
    "ATTACH",
    "DETACH",
    "OPTIMIZE",
    "SYSTEM",
    "KILL",
    "MATERIALIZED",
    "PROJECTION",
    "GRANULARITY",
];

const DB2_KEYWORDS: &[&str] = &["FETCH FIRST", "OPTIMIZE FOR", "WITH UR"];

/// Keywords that end a `SELECT`'s table list.
const FROM_CLAUSE_END: &[&str] = &[
    "WHERE",
    "GROUP",
    "HAVING",
    "WINDOW",
    "QUALIFY",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "FOR",
    "UNION",
    "EXCEPT",
    "INTERSECT",
    "MINUS",
    "RETURNING",
];

/// If `sql` is a simple `SELECT ... FROM <one table>` with no joins, return the table's
/// optional schema and name. Used to decide whether a query result can be edited in place.
pub fn infer_single_table_for(
    sql: &str,
    dialect: DriverDialect,
) -> Option<(Option<String>, String)> {
    let boxed = sqlparser_dialect(dialect);
    let mut tokenizer = Tokenizer::new(boxed.as_ref(), sql);
    let tokens = tokenizer.tokenize().ok()?;
    let meaningful: Vec<&Token> = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)) && !matches!(token, Token::EOF))
        .collect();

    if meaningful
        .iter()
        .filter(|token| is_keyword(token, "FROM"))
        .count()
        != 1
    {
        return None;
    }
    if meaningful.iter().any(|token| is_keyword(token, "UNION")) {
        return None;
    }

    let from = meaningful
        .iter()
        .position(|token| is_keyword(token, "FROM"))?;

    // The table list runs from `FROM` to the next clause keyword. A comma there separates a
    // second table (`FROM t1, t2`); commas after that clause belong to the rest of the statement
    // (`LIMIT 0,1000`, `IN (1,2)`, `ORDER BY a, b`) and must not make the query read-only.
    let from_end = meaningful[from + 1..]
        .iter()
        .position(|token| {
            FROM_CLAUSE_END
                .iter()
                .any(|keyword| is_keyword(token, keyword))
        })
        .map(|offset| from + 1 + offset)
        .unwrap_or(meaningful.len());
    if meaningful[from..from_end]
        .iter()
        .any(|token| is_keyword(token, "JOIN") || matches!(token, Token::Comma))
    {
        return None;
    }

    let first = match meaningful.get(from + 1)? {
        Token::Word(word) => word,
        _ => return None,
    };
    if matches!(meaningful.get(from + 2), Some(Token::LParen)) {
        return None;
    }

    if matches!(meaningful.get(from + 2), Some(Token::Period)) {
        let second = match meaningful.get(from + 3)? {
            Token::Word(word) => word,
            _ => return None,
        };
        Some((Some(first.value.clone()), second.value.clone()))
    } else {
        Some((None, first.value.clone()))
    }
}

fn is_keyword(token: &Token, keyword: &str) -> bool {
    matches!(token, Token::Word(word) if word.keyword != Keyword::NoKeyword && word.value.eq_ignore_ascii_case(keyword))
}

/// The significant tokens of `sql`, tokenized with `dialect`.
fn meaningful_tokens_for(sql: &str, dialect: &dyn Dialect) -> Vec<Token> {
    let mut tokenizer = Tokenizer::new(dialect, sql);
    match tokenizer.tokenize() {
        Ok(tokens) => tokens
            .into_iter()
            .filter(|token| !matches!(token, Token::Whitespace(_) | Token::EOF))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The routine kind of a `Word` token, when it is the `FUNCTION`/`PROCEDURE` keyword.
fn routine_kind_of(word: &sqlparser::tokenizer::Word) -> Option<RoutineKind> {
    match word.keyword {
        Keyword::PROCEDURE => Some(RoutineKind::Procedure),
        Keyword::FUNCTION => Some(RoutineKind::Function),
        _ => None,
    }
}

/// Parse a routine's kind and name from its `CREATE ... FUNCTION|PROCEDURE name(...)` statement.
/// On schema engines (PostgreSQL) the name is returned schema-qualified (`public.get_user`), after
/// skipping the qualifier.
pub fn routine_identity_for(sql: &str, dialect: DriverDialect) -> Option<(RoutineKind, String)> {
    let tokens = meaningful_tokens_for(sql, sqlparser_dialect(dialect).as_ref());
    let position = tokens
        .iter()
        .position(|token| matches!(token, Token::Word(word) if routine_kind_of(word).is_some()))?;
    let kind = match &tokens[position] {
        Token::Word(word) => routine_kind_of(word)?,
        _ => return None,
    };
    let mut parts: Vec<String> = Vec::new();
    let mut index = position + 1;
    while let Some(Token::Word(word)) = tokens.get(index) {
        parts.push(word.value.clone());
        if matches!(tokens.get(index + 1), Some(Token::Period)) {
            index += 2;
        } else {
            break;
        }
    }
    let name = parts.pop()?;
    if is_schema_qualified(dialect)
        && let Some(schema) = parts.pop()
    {
        return Some((kind, format!("{schema}.{name}")));
    }
    Some((kind, name))
}

/// Parse a routine's parameter names from its `CREATE ... name(...)` statement, in order. The
/// parameter list is the first parenthesized group after the routine name; a leading mode keyword
/// (`IN`/`OUT`/`INOUT`) is skipped, so `IN a int` and `a int` both yield `a`.
pub fn routine_parameters_for(sql: &str, dialect: DriverDialect) -> Vec<String> {
    let tokens = meaningful_tokens_for(sql, sqlparser_dialect(dialect).as_ref());
    let Some(position) = tokens
        .iter()
        .position(|token| matches!(token, Token::Word(word) if routine_kind_of(word).is_some()))
    else {
        return Vec::new();
    };
    let Some(open) = tokens[position..]
        .iter()
        .position(|token| matches!(token, Token::LParen))
        .map(|offset| position + offset)
    else {
        return Vec::new();
    };

    let mut parameters = Vec::new();
    let mut current: Vec<&Token> = Vec::new();
    let mut depth = 0usize;
    for token in &tokens[open + 1..] {
        match token {
            Token::LParen => {
                depth += 1;
                current.push(token);
            }
            Token::RParen => {
                if depth == 0 {
                    parameters.extend(parameter_name(&current));
                    break;
                }
                depth -= 1;
                current.push(token);
            }
            Token::Comma if depth == 0 => {
                parameters.extend(parameter_name(&current));
                current.clear();
            }
            _ => current.push(token),
        }
    }
    parameters
}

/// The name of one parameter group: the first word, skipping a leading `IN`/`OUT`/`INOUT`.
fn parameter_name(tokens: &[&Token]) -> Option<String> {
    let mut words = tokens.iter().filter_map(|token| match token {
        Token::Word(word) => Some(word.value.clone()),
        _ => None,
    });
    let first = words.next()?;
    if ["IN", "OUT", "INOUT"]
        .iter()
        .any(|mode| first.eq_ignore_ascii_case(mode))
    {
        words.next()
    } else {
        Some(first)
    }
}

/// The view name of a `CREATE ... VIEW name AS ...` statement. On schema engines (PostgreSQL) the
/// name is returned schema-qualified (`public.v`).
pub fn view_identity_for(sql: &str, dialect: DriverDialect) -> Option<String> {
    let tokens = meaningful_tokens_for(sql, sqlparser_dialect(dialect).as_ref());
    let position = tokens
        .iter()
        .position(|token| matches!(token, Token::Word(word) if word.keyword == Keyword::VIEW))?;
    let mut parts: Vec<String> = Vec::new();
    let mut index = position + 1;
    while let Some(Token::Word(word)) = tokens.get(index) {
        parts.push(word.value.clone());
        if is_schema_qualified(dialect) && matches!(tokens.get(index + 1), Some(Token::Period)) {
            index += 2;
        } else {
            break;
        }
    }
    let name = parts.pop()?;
    if is_schema_qualified(dialect)
        && let Some(schema) = parts.pop()
    {
        return Some(format!("{schema}.{name}"));
    }
    Some(name)
}

/// The `SELECT` of a `CREATE ... VIEW name AS <select>` statement, tokenized with `dialect`.
pub fn view_select_for(sql: &str, dialect: DriverDialect) -> Option<String> {
    let boxed = sqlparser_dialect(dialect);
    let mut tokenizer = Tokenizer::new(boxed.as_ref(), sql);
    let tokens = tokenizer.tokenize_with_location().ok()?;
    let starts = line_starts(sql);
    let mut seen_view = false;
    for TokenWithSpan { token, span } in &tokens {
        match token {
            Token::Word(word) if !seen_view && word.keyword == Keyword::VIEW => seen_view = true,
            Token::Word(word) if seen_view && word.keyword == Keyword::AS => {
                let offset = location_to_offset(sql, &starts, span.end);
                let select = sql[offset..].trim().trim_end_matches(';').trim();
                return (!select.is_empty()).then(|| select.to_string());
            }
            _ => {}
        }
    }
    None
}

/// One table referenced by a statement (its `FROM`/`JOIN`/`INTO`/`UPDATE` target), with the
/// database qualifier and alias the user wrote. Used to offer a referenced table's columns and to
/// resolve `alias.` completion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlTableRef {
    /// The database/schema qualifier written before the table, if any.
    pub database: Option<String>,
    pub name: String,
    pub alias: Option<String>,
}

/// Whether the caret is where a table name is expected (after `FROM`/`JOIN`/`INTO`/`UPDATE`) or
/// where a column/expression is expected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SqlCompletionKind {
    Table,
    Column,
}

/// What the query editor should offer at the caret: the identifier fragment completion replaces,
/// the dotted qualifier before it, whether a table name is expected, and the statement's
/// referenced tables.
#[derive(Clone, Debug)]
pub struct SqlCompletionContext {
    /// The lowercased fragment from the identifier start to the caret.
    pub prefix: String,
    /// The byte offset where `prefix` begins (the identifier start). Completion must replace
    /// `prefix_start..caret`, so the editor's completion accept range is anchored here.
    pub prefix_start: usize,
    /// The dotted qualifier parts before the fragment (`["db", "table"]`, `["alias"]`, ...).
    pub qualifier: Vec<String>,
    pub kind: SqlCompletionKind,
    pub tables: Vec<SqlTableRef>,
    /// Whether the caret is inside a string literal or comment, where completion is suppressed.
    pub suppress: bool,
    /// Whether the caret sits in a clause slot right after a completed table reference
    /// (`FROM t |`, `JOIN t alias |`, `UPDATE t |`), where a clause keyword such as `WHERE` or
    /// `JOIN` is what fits next rather than the table's columns.
    pub clause_position: bool,
    /// The first SQL word after the caret in the current statement, when only whitespace or
    /// comments separate them. Completion uses it so a multi-word command does not duplicate a
    /// word already present after the caret (`ORD| BY id` suggests `ORDER`, not `ORDER BY`).
    pub following_word: Option<String>,
}

/// Analyze `sql` at `caret` (a byte offset) for context-aware completion. The whole statement
/// containing the caret is scanned for table references (so a `SELECT |FROM t` already offers
/// `t`'s columns), while the fragment and qualifier come from the text just before the caret.
pub fn completion_context(sql: &str, caret: usize, dialect: DriverDialect) -> SqlCompletionContext {
    let end = caret.min(sql.len());
    let mut start = end;
    while start > 0 {
        let previous = previous_boundary(sql, start);
        if is_identifier_char(sql[previous..start].chars().next().unwrap_or(' ')) {
            start = previous;
        } else {
            break;
        }
    }
    let prefix = sql[start..end].to_lowercase();
    let qualifier = qualifier_parts(sql, start);
    let statement_range = statement_containing(sql, end, dialect);
    let statement = statement_range
        .as_ref()
        .map(|range| sql[range.clone()].to_string())
        .unwrap_or_default();
    let tables = referenced_tables(&statement, dialect);
    let kind = if qualifier.is_empty() && expects_table_name(sql, start, dialect) {
        SqlCompletionKind::Table
    } else {
        SqlCompletionKind::Column
    };
    let suppress = in_string_or_comment(sql, end);
    let clause_position = !suppress
        && qualifier.is_empty()
        && kind == SqlCompletionKind::Column
        && statement_range.as_ref().is_some_and(|range| {
            let before_end = start.clamp(range.start, range.end);
            ends_with_table_reference(&sql[range.start..before_end], dialect)
        });
    SqlCompletionContext {
        prefix,
        prefix_start: start,
        qualifier,
        kind,
        tables,
        suppress,
        clause_position,
        following_word: following_word_after(sql, end, dialect),
    }
}

/// The first unquoted word after `caret`, when only whitespace and comments separate them from
/// the caret: returns `None` at punctuation (including `;`) or the end of input.
fn following_word_after(sql: &str, caret: usize, dialect: DriverDialect) -> Option<String> {
    let mut rest = sql.get(caret..)?;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, next)| next);
            continue;
        }
        if dialect == DriverDialect::Mysql
            && let Some(after) = rest.strip_prefix('#').or_else(|| rest.strip_prefix("//"))
        {
            rest = after.split_once('\n').map_or("", |(_, next)| next);
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, next)| next);
            continue;
        }
        break;
    }
    let mut characters = rest.chars();
    let first = characters.next()?;
    if !first.is_ascii_alphabetic() && first != '_' {
        return None;
    }
    let mut word = String::new();
    word.push(first);
    for character in characters {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '$') {
            word.push(character);
        } else {
            break;
        }
    }
    Some(word.to_ascii_uppercase())
}

/// Clause keywords after whose following whitespace completion should open.
const WHITESPACE_CLAUSE_BOUNDARIES: &[&str] = &[
    "FROM",
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "JOIN",
    "ON",
    "SET",
    "VALUES",
    "RETURNING",
    "INTO",
    "WINDOW",
];

/// Continuation keywords that begin a column expression after a space (DBX's
/// `isColumnCompletionExpressionStart` list, plus `HAVING` for `GROUP BY ... HAVING `).
const WHITESPACE_EXPRESSION_KEYWORDS: &[&str] = &[
    "HAVING",
    "AND",
    "OR",
    "NOT",
    "IS",
    "LIKE",
    "IN",
    "BETWEEN",
    "BY",
    "RETURNING",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum WhitespaceScopeKind {
    Root,
    Paren,
    Case,
}

#[derive(Clone, PartialEq, Eq)]
enum WhitespaceLast {
    Word(String),
    Comma,
    Other,
}

struct WhitespaceScope {
    kind: WhitespaceScopeKind,
    update: bool,
    select: bool,
    delete: bool,
    insert: bool,
    from: bool,
    set: bool,
    boundary: bool,
    join: bool,
    join_allows_on: bool,
    modifier_rejects_on: bool,
    /// The last token opens a table-name slot (`FROM`, `JOIN`, `INTO`, `UPDATE`, `TABLE`), so a
    /// following whitespace offers the database's tables and views.
    table_position: bool,
    /// Inside a `FROM a, b` table list, where a comma starts another table reference.
    from_list: bool,
    last: Option<WhitespaceLast>,
}

impl WhitespaceScope {
    fn new(kind: WhitespaceScopeKind) -> Self {
        Self {
            kind,
            update: false,
            select: false,
            delete: false,
            insert: false,
            from: false,
            set: false,
            boundary: false,
            join: false,
            join_allows_on: true,
            modifier_rejects_on: false,
            table_position: false,
            from_list: false,
            last: None,
        }
    }

    fn has_query_context(&self) -> bool {
        self.kind != WhitespaceScopeKind::Case
            && (self.select || self.update || self.delete || self.insert || self.from)
    }
}

/// Whether whitespace typed at `caret` should open the completion popup.
///
/// Mirrors DBX's token-based whitespace completion context: the caret must follow a space or
/// tab, not sit inside a string literal or comment, and not be a layout gap in front of an
/// existing identifier or quoted name. The tokens before it must put the caret in a field
/// position (a `SELECT` list, `WHERE`/`HAVING`/`GROUP BY`/`ORDER BY`, a `JOIN`'s `ON`, an
/// `UPDATE`'s `SET`, or a continuation keyword such as `AND`) or a table-name position (`FROM`,
/// `JOIN`, `INTO`, `UPDATE`, `TABLE`), where completion offers the database's tables and views.
/// Explicit completion (`Ctrl+Space`) does not go through this gate.
pub fn whitespace_completion_allowed(sql: &str, caret: usize, dialect: DriverDialect) -> bool {
    let caret = caret.min(sql.len());
    if !sql.is_char_boundary(caret) {
        return false;
    }
    if !matches!(sql[..caret].chars().next_back(), Some(' ' | '\t')) {
        return false;
    }
    if in_string_or_comment(sql, caret) {
        return false;
    }
    // Spaces typed directly in front of an existing token are layout/re-indentation, not a
    // request for a new column: accepting a suggestion there would insert it in front of that
    // token (DBX #14144).
    let mut rest = sql[caret..].chars();
    let next = loop {
        match rest.next() {
            Some(' ' | '\t') => continue,
            other => break other,
        }
    };
    if next.is_some_and(|character| {
        is_identifier_char(character) || matches!(character, '"' | '`' | '[')
    }) {
        return false;
    }

    let boxed = sqlparser_dialect(dialect);
    let Ok(tokens) = Tokenizer::new(boxed.as_ref(), &sql[..caret]).tokenize() else {
        return false;
    };
    let mut scopes = vec![WhitespaceScope::new(WhitespaceScopeKind::Root)];
    for token in tokens {
        match token {
            Token::Whitespace(_) | Token::EOF => continue,
            Token::LParen => {
                scopes.push(WhitespaceScope::new(WhitespaceScopeKind::Paren));
                continue;
            }
            Token::RParen => {
                if scopes.len() > 1 {
                    scopes.pop();
                }
                if let Some(active) = scopes.last_mut() {
                    active.last = Some(WhitespaceLast::Other);
                    active.modifier_rejects_on = false;
                    active.table_position = false;
                }
                continue;
            }
            Token::SemiColon => {
                scopes.clear();
                let mut root = WhitespaceScope::new(WhitespaceScopeKind::Root);
                root.last = Some(WhitespaceLast::Other);
                scopes.push(root);
                continue;
            }
            Token::Comma => {
                if let Some(active) = scopes.last_mut() {
                    active.last = Some(WhitespaceLast::Comma);
                    active.modifier_rejects_on = false;
                    // A comma in the FROM table list (`FROM a, `) starts another table name;
                    // anywhere else it returns to the ordinary expression position.
                    active.table_position = active.from_list;
                }
                continue;
            }
            Token::Word(word) if word.quote_style.is_none() => {
                let normalized = word.value.to_ascii_uppercase();
                if normalized == "CASE" {
                    let mut case_scope = WhitespaceScope::new(WhitespaceScopeKind::Case);
                    case_scope.last = Some(WhitespaceLast::Word(normalized));
                    scopes.push(case_scope);
                    continue;
                }
                if normalized == "END"
                    && scopes
                        .last()
                        .is_some_and(|scope| scope.kind == WhitespaceScopeKind::Case)
                {
                    scopes.pop();
                    if let Some(parent) = scopes.last_mut() {
                        parent.last = Some(WhitespaceLast::Other);
                        parent.modifier_rejects_on = false;
                        parent.table_position = false;
                    }
                    continue;
                }
                let Some(active) = scopes.last_mut() else {
                    return false;
                };
                if active.kind == WhitespaceScopeKind::Case {
                    active.last = Some(WhitespaceLast::Word(normalized));
                    continue;
                }
                let previously_rejecting = active.modifier_rejects_on;
                match normalized.as_str() {
                    "SELECT" => {
                        active.select = true;
                        active.boundary = false;
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                        active.from_list = false;
                    }
                    "DELETE" => {
                        active.delete = true;
                        active.boundary = false;
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                        active.from_list = false;
                    }
                    "UPDATE" => {
                        let statement_update = !active.select && !active.delete && !active.insert;
                        active.update = true;
                        active.boundary = false;
                        active.modifier_rejects_on = false;
                        active.table_position = statement_update;
                        active.from_list = false;
                    }
                    "INSERT" => {
                        active.insert = true;
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                        active.from_list = false;
                    }
                    "SET" => {
                        active.set = true;
                        active.boundary = false;
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                        active.from_list = false;
                    }
                    "FROM" => {
                        let from_clause = !matches!(
                            active.last,
                            Some(WhitespaceLast::Word(ref previous)) if previous == "DISTINCT"
                        );
                        if from_clause {
                            active.from = true;
                        }
                        active.boundary = true;
                        active.modifier_rejects_on = false;
                        // `EXTRACT(YEAR FROM ` / `SUBSTRING(x FROM ` live in a function-call
                        // parenthesis scope with no query verb, unlike a subquery's `SELECT ... FROM`.
                        active.table_position =
                            from_clause && (active.select || active.delete || active.update);
                        active.from_list = active.table_position;
                    }
                    "INTO" => {
                        active.boundary = true;
                        active.modifier_rejects_on = false;
                        active.table_position = active.insert || (active.select && !active.from);
                        active.from_list = false;
                    }
                    "TABLE" => {
                        active.boundary = true;
                        active.modifier_rejects_on = false;
                        active.table_position =
                            !active.select && !active.delete && !active.update && !active.insert;
                        active.from_list = false;
                    }
                    "NATURAL" | "CROSS" => {
                        active.modifier_rejects_on = true;
                        active.table_position = false;
                    }
                    "LEFT" | "RIGHT" | "FULL" | "OUTER" | "INNER" => {
                        active.table_position = false;
                    }
                    "JOIN" => {
                        active.join = true;
                        active.join_allows_on = !previously_rejecting;
                        active.boundary = true;
                        active.modifier_rejects_on = false;
                        active.table_position = active.select || active.delete || active.update;
                        active.from_list = false;
                    }
                    word if WHITESPACE_CLAUSE_BOUNDARIES.contains(&word) => {
                        active.boundary = true;
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                        active.from_list = false;
                    }
                    _ => {
                        active.modifier_rejects_on = false;
                        active.table_position = false;
                    }
                }
                active.last = Some(WhitespaceLast::Word(normalized));
                continue;
            }
            _ => {}
        }
        if let Some(active) = scopes.last_mut() {
            active.last = Some(WhitespaceLast::Other);
            active.modifier_rejects_on = false;
            active.table_position = false;
        }
    }

    let Some(active) = scopes.last() else {
        return false;
    };
    let Some(last) = active.last.as_ref() else {
        return false;
    };
    let has_query_context = scopes.iter().any(WhitespaceScope::has_query_context);
    match last {
        WhitespaceLast::Word(word) => match word.as_str() {
            "WHERE" => active.from && (active.select || active.delete || active.update),
            "ON" => {
                active.join
                    && active.join_allows_on
                    && (active.from || active.update || active.delete || active.select)
                    && only_statement_end_after(sql, caret)
            }
            "SET" => active.update && active.set,
            "SELECT" | "DISTINCT" | "ALL" => active.select && !active.boundary,
            word if WHITESPACE_EXPRESSION_KEYWORDS.contains(&word) => has_query_context,
            _ if active.table_position => true,
            _ => false,
        },
        WhitespaceLast::Comma => {
            (active.select && !active.boundary)
                || (active.update && active.set)
                || active.table_position
        }
        WhitespaceLast::Other => false,
    }
}

/// Whether only whitespace (then `;` or the end of the input) follows `caret`: the `JOIN ... ON `
/// condition slot only opens when there is no existing condition after the caret.
fn only_statement_end_after(sql: &str, caret: usize) -> bool {
    let Some(rest) = sql.get(caret..) else {
        return false;
    };
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with(';')
}

/// The built-in function names offered by completion for `dialect`.
pub fn functions_for(dialect: DriverDialect) -> &'static [&'static str] {
    dialect.builtin_functions()
}

fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$'
}

/// The byte offset of the character before `index` (which must be a char boundary).
fn previous_boundary(text: &str, index: usize) -> usize {
    let mut previous = index.saturating_sub(1);
    while previous > 0 && !text.is_char_boundary(previous) {
        previous -= 1;
    }
    previous
}

/// The dotted qualifier immediately before byte offset `start`, handling `` ` ``/`"`/`[]` quoting.
fn qualifier_parts(sql: &str, start: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut index = start;
    while index > 0 {
        let dot = previous_boundary(sql, index);
        if &sql[dot..index] != "." {
            break;
        }
        let (name_start, name) = identifier_before(sql, dot);
        if name.is_empty() {
            break;
        }
        parts.push(name);
        index = name_start;
    }
    parts.reverse();
    parts
}

/// Read the identifier ending at `end`, unquoting `` ` ``/`"`/`[...]` when present.
fn identifier_before(sql: &str, end: usize) -> (usize, String) {
    if end == 0 {
        return (0, String::new());
    }
    let last = previous_boundary(sql, end);
    let last_char = sql[last..end].chars().next().unwrap_or(' ');
    match last_char {
        '`' | '"' => {
            let mut index = last;
            while index > 0 {
                let previous = previous_boundary(sql, index);
                if sql[previous..index] == sql[last..end] {
                    return (previous, sql[previous + 1..last].to_string());
                }
                index = previous;
            }
            (0, String::new())
        }
        ']' => {
            let mut index = last;
            while index > 0 {
                let previous = previous_boundary(sql, index);
                if &sql[previous..index] == "[" {
                    return (previous, sql[previous + 1..last].to_string());
                }
                index = previous;
            }
            (0, String::new())
        }
        character if is_identifier_char(character) => {
            let mut index = last;
            while index > 0 {
                let previous = previous_boundary(sql, index);
                if is_identifier_char(sql[previous..index].chars().next().unwrap_or(' ')) {
                    index = previous;
                } else {
                    break;
                }
            }
            (index, sql[index..end].to_string())
        }
        _ => (end, String::new()),
    }
}

/// Whether the caret at `before` is where a table name is expected next: right after
/// `FROM`/`JOIN`/`INTO`/`UPDATE`/`TABLE`, or after the comma of a `FROM a, b` table list.
fn expects_table_name(sql: &str, before: usize, dialect: DriverDialect) -> bool {
    let mut index = before;
    while index > 0 {
        let previous = previous_boundary(sql, index);
        if sql[previous..index]
            .chars()
            .next()
            .unwrap_or(' ')
            .is_whitespace()
        {
            index = previous;
        } else {
            break;
        }
    }
    if index > 0 {
        let previous = previous_boundary(sql, index);
        if &sql[previous..index] == "," {
            // `FROM a, |`: the comma continues a table list only when what precedes it is a
            // complete table reference (not SELECT-list / ORDER BY / function-argument commas).
            return ends_with_table_reference(&sql[..previous], dialect);
        }
    }
    let (_, word) = identifier_before(sql, index);
    matches!(
        word.to_ascii_uppercase().as_str(),
        "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE"
    )
}

/// Every table referenced by `statement` (across `FROM`/`JOIN`/`INTO`/`UPDATE`), with aliases.
/// Tokenized with the connection's dialect so quoted identifiers (`"schema"."table"`, `db.table`
/// with backticks, ...) parse the way the engine sees them.
pub fn referenced_tables(statement: &str, dialect: DriverDialect) -> Vec<SqlTableRef> {
    let tables = referenced_tables_with(statement, sqlparser_dialect(dialect).as_ref());
    if !tables.is_empty() {
        return tables;
    }
    // Pasted SQL may carry another engine's quote style (e.g. MySQL backticks on a PostgreSQL
    // connection); the permissive dialect understands both `"..."` and `` `...` ``.
    let tables = referenced_tables_with(statement, &GenericDialect {});
    if !tables.is_empty() {
        return tables;
    }
    // SQL Server (and SQLite) bracket-quoted identifiers.
    referenced_tables_with(statement, &MsSqlDialect {})
}

fn referenced_tables_with(statement: &str, dialect: &dyn Dialect) -> Vec<SqlTableRef> {
    let tokens = meaningful_tokens_for(statement, dialect);
    let mut tables: Vec<SqlTableRef> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let trigger = matches!(
            &tokens[index],
            Token::Word(word)
                if word.keyword != Keyword::NoKeyword
                    && matches!(
                        word.value.to_ascii_uppercase().as_str(),
                        "FROM" | "JOIN" | "INTO" | "UPDATE"
                    )
        );
        if trigger && let Some((table, next)) = table_reference_at(&tokens, index + 1) {
            if !tables.contains(&table) {
                tables.push(table);
            }
            index = next;
            // A `FROM a, b` list names further tables after commas (JOIN has its own trigger).
            while matches!(tokens.get(index), Some(Token::Comma))
                && let Some((table, next)) = table_reference_at(&tokens, index + 1)
            {
                if !tables.contains(&table) {
                    tables.push(table);
                }
                index = next;
            }
            continue;
        }
        index += 1;
    }
    tables
}

/// The statement with a row limit clause added, for engines whose result-returning queries accept
/// one, so a large table is cut off by the server instead of being fetched whole and discarded.
///
/// `None` when `limit` is 0, the statement is not a single row-returning query (`SELECT` with an
/// optional CTE / `UNION`), it already carries its own `LIMIT`/`TOP`/`FETCH`, or adding the
/// clause is not safe for its syntax (row locks, `FOR XML`, ClickHouse `SETTINGS`/`FORMAT`,
/// SQL Server `SELECT INTO` / `OFFSET` / set operations, the generic dialect). Whatever a server
/// returns beyond `limit` is still dropped from the result, so skipping the rewrite costs speed
/// only, never correctness.
pub fn limit_query_sql(sql: &str, dialect: DriverDialect, limit: u32) -> Option<String> {
    if limit == 0 {
        return None;
    }
    if dialect == DriverDialect::SqlServer {
        return sql_server_limit_query(sql, limit);
    }
    let clause = match dialect {
        DriverDialect::Mysql
        | DriverDialect::Postgres
        | DriverDialect::Sqlite
        | DriverDialect::ClickHouse => format!("LIMIT {limit}"),
        DriverDialect::Oracle | DriverDialect::Db2 => format!("FETCH FIRST {limit} ROWS ONLY"),
        DriverDialect::SqlServer | DriverDialect::Generic => return None,
    };
    let boxed = sqlparser_dialect(dialect);
    let parsed = Parser::parse_sql(boxed.as_ref(), sql).ok()?;
    if parsed.len() != 1 {
        return None;
    }
    let Statement::Query(query) = &parsed[0] else {
        return None;
    };
    match query.body.as_ref() {
        SetExpr::Select(select) => {
            if select.top.is_some() || select.into.is_some() {
                return None;
            }
        }
        SetExpr::SetOperation { .. } | SetExpr::Query(_) => {}
        _ => return None,
    }
    if query.limit_clause.is_some()
        || query.fetch.is_some()
        || !query.locks.is_empty()
        || query.for_clause.is_some()
        || query.settings.is_some()
        || query.format_clause.is_some()
        || !query.pipe_operators.is_empty()
    {
        return None;
    }
    append_query_clause(sql, boxed.as_ref(), &clause)
}

/// Append `clause` after the statement's last meaningful token, ahead of any trailing semicolon
/// or comment, so a trailing `-- comment` cannot swallow it.
fn append_query_clause(sql: &str, dialect: &dyn Dialect, clause: &str) -> Option<String> {
    let mut tokenizer = Tokenizer::new(dialect, sql);
    let tokens = tokenizer.tokenize_with_location().ok()?;
    let starts = line_starts(sql);
    let mut insert_at = None;
    for TokenWithSpan { token, span } in tokens {
        if matches!(token, Token::Whitespace(_) | Token::EOF | Token::SemiColon) {
            continue;
        }
        let start = location_to_offset(sql, &starts, span.start);
        let end = location_to_offset(sql, &starts, span.end);
        if end > start {
            insert_at = Some(end);
        }
    }
    let insert_at = insert_at?;
    let mut out = String::with_capacity(sql.len() + clause.len() + 2);
    out.push_str(&sql[..insert_at]);
    out.push(' ');
    out.push_str(clause);
    out.push_str(&sql[insert_at..]);
    Some(out)
}

/// SQL Server's row limit is the `TOP (n)` modifier right after `SELECT [ALL|DISTINCT]`, not a
/// trailing clause. Only a plain top-level `SELECT` is extended: a CTE, set operation,
/// `SELECT INTO`, existing `TOP` or `OFFSET` keeps its statement untouched.
fn sql_server_limit_query(sql: &str, limit: u32) -> Option<String> {
    let mut tokenizer = Tokenizer::new(&MsSqlDialect {}, sql);
    let tokens = tokenizer.tokenize_with_location().ok()?;
    let starts = line_starts(sql);
    let mut meaningful: Vec<(Token, usize, usize)> = Vec::new();
    for TokenWithSpan { token, span } in tokens {
        if matches!(token, Token::Whitespace(_) | Token::EOF) {
            continue;
        }
        let start = location_to_offset(sql, &starts, span.start);
        let end = location_to_offset(sql, &starts, span.end);
        meaningful.push((token, start, end));
    }
    if !meaningful
        .first()
        .is_some_and(|(token, _, _)| is_keyword(token, "SELECT"))
    {
        return None;
    }
    let mut after_modifier = 1;
    if meaningful
        .get(after_modifier)
        .is_some_and(|(token, _, _)| is_keyword(token, "ALL") || is_keyword(token, "DISTINCT"))
    {
        after_modifier += 1;
    }
    if meaningful
        .get(after_modifier)
        .is_some_and(|(token, _, _)| is_keyword(token, "TOP"))
    {
        return None;
    }
    let insert_at = meaningful.get(after_modifier - 1)?.2;
    let mut depth = 0usize;
    for (token, _, _) in &meaningful {
        match token {
            Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            _ if depth == 0
                && ["UNION", "EXCEPT", "INTERSECT", "INTO", "OFFSET", "FOR"]
                    .iter()
                    .any(|keyword| is_keyword(token, keyword)) =>
            {
                return None;
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(sql.len() + 16);
    out.push_str(&sql[..insert_at]);
    out.push_str(&format!(" TOP ({limit})"));
    out.push_str(&sql[insert_at..]);
    Some(out)
}

/// Whether the significant tokens of `statement_before` end with a completed table reference in
/// the statement's table list (`FROM t [AS] alias`, `JOIN t alias`, `UPDATE t alias`, including
/// comma-separated tables and subqueries), so a clause keyword such as `WHERE` or `JOIN` comes
/// next. Returns false while the caret is still naming the table or an alias (`FROM t AS `,
/// which keeps the ordinary table/column completion positions).
fn ends_with_table_reference(statement_before: &str, dialect: DriverDialect) -> bool {
    let tokens = meaningful_tokens_for(statement_before, sqlparser_dialect(dialect).as_ref());
    if tokens.is_empty() {
        return false;
    }
    // Keep the tokens of the innermost parenthesis scope, collapsing each nested group to a
    // single `)` marker: completion inside a subquery sees that subquery's own `FROM` list.
    let mut scopes: Vec<Vec<Token>> = vec![Vec::new()];
    for token in tokens {
        match token {
            Token::LParen => scopes.push(Vec::new()),
            Token::RParen => {
                if scopes.len() > 1 {
                    scopes.pop();
                }
                if let Some(parent) = scopes.last_mut() {
                    parent.push(Token::RParen);
                }
            }
            other => {
                if let Some(scope) = scopes.last_mut() {
                    scope.push(other);
                }
            }
        }
    }
    let Some(scope) = scopes.last() else {
        return false;
    };
    let Some(trigger) = scope.iter().rposition(|token| {
        is_keyword(token, "FROM") || is_keyword(token, "JOIN") || is_keyword(token, "UPDATE")
    }) else {
        return false;
    };
    let table_list = &scope[trigger + 1..];
    !table_list.is_empty() && table_list_ends_with_reference(table_list)
}

/// Whether `tokens` (the tokens after a `FROM`/`JOIN`/`UPDATE` keyword up to the caret) end with
/// a complete table reference: a possibly qualified name or a collapsed subquery `)`, an optional
/// `AS`/bare alias, and any preceding comma-separated table references.
fn table_list_ends_with_reference(tokens: &[Token]) -> bool {
    let mut index = 0usize;
    while index < tokens.len() {
        match tokens.get(index) {
            Some(Token::Word(_)) => {
                index += 1;
                while matches!(tokens.get(index), Some(Token::Period))
                    && matches!(tokens.get(index + 1), Some(Token::Word(_)))
                {
                    index += 2;
                }
            }
            Some(Token::RParen) => index += 1,
            _ => return false,
        }
        if tokens
            .get(index)
            .is_some_and(|token| is_keyword(token, "AS"))
        {
            if matches!(tokens.get(index + 1), Some(Token::Word(_))) {
                index += 2;
            } else {
                return false;
            }
        } else if let Some(Token::Word(word)) = tokens.get(index)
            && word.keyword == Keyword::NoKeyword
        {
            index += 1;
        }
        if index == tokens.len() {
            return true;
        }
        if matches!(tokens.get(index), Some(Token::Comma)) {
            index += 1;
            if index == tokens.len() {
                return false;
            }
            continue;
        }
        return false;
    }
    false
}

/// Read one table reference starting at `start` (which must be a `Word`, not a subquery), plus its
/// optional `AS alias`/bare alias. Returns the reference and the index after it.
fn table_reference_at(tokens: &[Token], start: usize) -> Option<(SqlTableRef, usize)> {
    if matches!(tokens.get(start), Some(Token::LParen)) {
        return None;
    }
    let mut parts = Vec::new();
    let mut index = start;
    loop {
        match tokens.get(index) {
            Some(Token::Word(word)) => {
                parts.push(word.value.clone());
                index += 1;
            }
            _ => return None,
        }
        if matches!(tokens.get(index), Some(Token::Period)) {
            index += 1;
        } else {
            break;
        }
    }
    let name = parts.pop()?;
    let database = parts.pop();
    let mut alias = None;
    let mut next = index;
    if let Some(Token::Word(word)) = tokens.get(index) {
        if word.keyword == Keyword::AS {
            if let Some(Token::Word(alias_word)) = tokens.get(index + 1) {
                alias = Some(alias_word.value.clone());
                next = index + 2;
            }
        } else if word.keyword == Keyword::NoKeyword {
            alias = Some(word.value.clone());
            next = index + 1;
        }
    }
    Some((
        SqlTableRef {
            database,
            name,
            alias,
        },
        next,
    ))
}

/// If a dollar-quote opener (`$$`, `$tag$`) starts at `index`, return the byte offset just past the
/// matching closing tag (or the end of the input when unterminated). `$1`/`$2` placeholders are not
/// openers because a tag cannot start with a digit.
fn dollar_quote_end(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes.get(index) != Some(&b'$') {
        return None;
    }
    let mut j = index + 1;
    if bytes.get(j) == Some(&b'$') {
        j += 1;
    } else {
        let tag_start = j;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        if j == tag_start || bytes[tag_start].is_ascii_digit() || bytes.get(j) != Some(&b'$') {
            return None;
        }
        j += 1;
    }
    let opener = &bytes[index..j];
    let mut k = j;
    while k + opener.len() <= bytes.len() {
        if &bytes[k..k + opener.len()] == opener {
            return Some(k + opener.len());
        }
        k += 1;
    }
    Some(bytes.len())
}

/// If an Oracle alternative quote (`q'!x!'`, `q'[x]'`) starts at `index`, return the byte offset
/// just past the closing `'` (or the end of the input when unterminated).
fn q_quote_end(bytes: &[u8], index: usize) -> Option<usize> {
    // `bytes[index]` is `q`/`Q`, `bytes[index + 1]` is `'`.
    let delimiter = *bytes.get(index + 2)?;
    let closer = match delimiter {
        b'[' => b']',
        b'{' => b'}',
        b'(' => b')',
        b'<' => b'>',
        other => other,
    };
    let mut i = index + 3;
    while i + 1 < bytes.len() {
        if bytes[i] == closer && bytes[i + 1] == b'\'' {
            return Some(i + 2);
        }
        i += 1;
    }
    Some(bytes.len())
}

fn is_sql_word_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The raw `;`-delimited statement ranges of `sql`: each range excludes its terminating `;` and
/// starts just after the previous one (or at 0), so surrounding whitespace and comments stay in
/// the range. The final range always runs to the end of the text (and may be empty).
///
/// The `BEGIN … END;` nesting depth is tracked **only for Oracle**, where a `;` inside a PL/SQL
/// block is not a statement boundary. In MySQL/PostgreSQL/SQL Server a bare `BEGIN` starts a
/// transaction and `IF(...)`/`LOOP` are ordinary functions/statements, so counting them would
/// wrongly merge every following statement into one.
pub fn statement_ranges(sql: &str, dialect: DriverDialect) -> Vec<std::ops::Range<usize>> {
    let oracle_plsql = dialect == DriverDialect::Oracle;
    let bytes = sql.as_bytes();
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    let mut state = ScanState::Normal;
    let mut depth: i32 = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            ScanState::Normal => {
                if dialect == DriverDialect::SqlServer
                    && (byte == b'G' || byte == b'g')
                    && let Some(end) = sqlserver_go_end(bytes, index)
                {
                    // `GO` on a line of its own ends the batch (client-side separator).
                    ranges.push(start..index);
                    start = end;
                    index = end.saturating_sub(1);
                } else if dialect == DriverDialect::Oracle
                    && byte == b'/'
                    && let Some(end) = oracle_slash_line_end(bytes, index)
                {
                    // `/` on a line of its own runs/finishes the preceding PL/SQL block.
                    ranges.push(start..index);
                    start = end;
                    index = end.saturating_sub(1);
                } else {
                    match byte {
                        b'\'' => state = ScanState::Single,
                        b'"' => state = ScanState::Double,
                        b'`' => state = ScanState::Backtick,
                        b'[' if matches!(
                            dialect,
                            DriverDialect::Sqlite | DriverDialect::SqlServer
                        ) =>
                        {
                            state = ScanState::Bracket;
                        }
                        b'#' => state = ScanState::LineComment,
                        b'-' if bytes.get(index + 1) == Some(&b'-') => {
                            state = ScanState::LineComment;
                            index += 1;
                        }
                        b'/' if bytes.get(index + 1) == Some(&b'*') => {
                            state = ScanState::BlockComment;
                            index += 1;
                        }
                        b'q' | b'Q' if bytes.get(index + 1) == Some(&b'\'') => {
                            if let Some(end) = q_quote_end(bytes, index) {
                                index = end.saturating_sub(1);
                            }
                        }
                        b'$' => {
                            if let Some(end) = dollar_quote_end(bytes, index) {
                                // Skip the whole dollar-quoted body; its semicolons are not
                                // boundaries.
                                index = end.saturating_sub(1);
                            }
                        }
                        b';' => {
                            if depth <= 0 {
                                ranges.push(start..index);
                                start = index + 1;
                            }
                        }
                        byte if oracle_plsql
                            && (byte.is_ascii_alphabetic() || byte == b'_')
                            && (index == 0 || !is_sql_word_char(bytes[index - 1])) =>
                        {
                            // A standalone keyword adjusts the Oracle PL/SQL nesting depth; only
                            // a top-level `;` ends the statement.
                            let mut end = index;
                            while end < bytes.len() && is_sql_word_char(bytes[end]) {
                                end += 1;
                            }
                            match sql[index..end].to_ascii_uppercase().as_str() {
                                "BEGIN" | "CASE" | "LOOP" | "IF" => depth += 1,
                                "END" => depth = (depth - 1).max(0),
                                _ => {}
                            }
                            index = end.saturating_sub(1);
                        }
                        _ => {}
                    }
                }
            }
            ScanState::Single => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'\'' {
                    if bytes.get(index + 1) == Some(&b'\'') {
                        index += 1;
                    } else {
                        state = ScanState::Normal;
                    }
                }
            }
            ScanState::Double => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'"' {
                    if bytes.get(index + 1) == Some(&b'"') {
                        index += 1;
                    } else {
                        state = ScanState::Normal;
                    }
                }
            }
            ScanState::Backtick => {
                if byte == b'`' {
                    state = ScanState::Normal;
                }
            }
            ScanState::Bracket => {
                if byte == b']' {
                    if bytes.get(index + 1) == Some(&b']') {
                        index += 1;
                    } else {
                        state = ScanState::Normal;
                    }
                }
            }
            ScanState::LineComment => {
                if byte == b'\n' {
                    state = ScanState::Normal;
                }
            }
            ScanState::BlockComment => {
                if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                    state = ScanState::Normal;
                    index += 1;
                }
            }
        }
        index += 1;
    }
    ranges.push(start..sql.len());
    ranges
}

/// Whether `index` is the first non-whitespace byte on its line.
fn at_line_indent(bytes: &[u8], index: usize) -> bool {
    bytes[..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte != b'\n')
        .all(|byte| byte.is_ascii_whitespace())
}

/// The end (just past its newline) of a SQL Server `GO [count] [-- comment]` separator line
/// starting at `index`, or `None` when the line is not a separator.
fn sqlserver_go_end(bytes: &[u8], index: usize) -> Option<usize> {
    if !at_line_indent(bytes, index) {
        return None;
    }
    let tail = &bytes[index..];
    if tail.len() < 2
        || !tail[0].eq_ignore_ascii_case(&b'G')
        || !tail[1].eq_ignore_ascii_case(&b'O')
    {
        return None;
    }
    let is_ident =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'@' | b'#');
    if tail.get(2).is_some_and(|byte| is_ident(*byte)) {
        return None;
    }
    let mut i = index + 2;
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\r')) {
        i += 1;
    }
    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
        i += 1;
    }
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\r')) {
        i += 1;
    }
    match bytes.get(i) {
        None => Some(bytes.len()),
        Some(b'\n') => Some(i + 1),
        Some(b'-') if bytes.get(i + 1) == Some(&b'-') => {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            Some((i + 1).min(bytes.len()))
        }
        _ => None,
    }
}

/// The end (just past its newline) of an Oracle `/` line that runs the preceding PL/SQL block,
/// or `None` when `index` is not such a line.
fn oracle_slash_line_end(bytes: &[u8], index: usize) -> Option<usize> {
    if !at_line_indent(bytes, index) {
        return None;
    }
    let rest = &bytes[index + 1..];
    let line_end = rest
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(rest.len());
    if !rest[..line_end]
        .iter()
        .all(|byte| byte.is_ascii_whitespace())
    {
        return None;
    }
    Some(if line_end < rest.len() {
        index + 1 + line_end + 1
    } else {
        bytes.len()
    })
}

/// The executable statement ranges of `sql` for Run / Run Selected and the editor gutter's
/// per-statement run buttons. MySQL/MariaDB uses the app's script splitter (`DELIMITER`, routine
/// bodies); other engines use [`statement_ranges`] with whitespace trimmed and comment-only
/// fragments dropped.
pub fn run_statement_ranges(
    sql: &str,
    mysql: bool,
    dialect: DriverDialect,
) -> Vec<std::ops::Range<usize>> {
    if mysql {
        return crate::app::sql_lex::split_script(sql, true);
    }
    statement_ranges(sql, dialect)
        .into_iter()
        .filter_map(|range| {
            let slice = &sql[range.clone()];
            let start = range.start + (slice.len() - slice.trim_start().len());
            let end = range.start + slice.trim_end().len();
            (start < end && crate::app::sql_lex::has_code(&sql[start..end], false))
                .then_some(start..end)
        })
        .collect()
}

/// The `;`-delimited statement containing `caret`, quotation- and comment-aware. Falls back to the
/// whole text when no boundary is found. See [`statement_ranges`] for the Oracle-only PL/SQL
/// nesting rule.
/// The `;`-delimited statement range containing `caret`, quotation- and comment-aware.
fn statement_containing(
    sql: &str,
    caret: usize,
    dialect: DriverDialect,
) -> Option<std::ops::Range<usize>> {
    let ranges = statement_ranges(sql, dialect);
    ranges
        .iter()
        .find(|range| range.end >= caret)
        .or_else(|| ranges.last())
        .cloned()
}

#[derive(Clone, Copy)]
enum ScanState {
    Normal,
    Single,
    Double,
    Backtick,
    Bracket,
    LineComment,
    BlockComment,
}

/// Whether byte offset `caret` sits inside a string literal or comment — a context where the
/// editor must not offer completion.
fn in_string_or_comment(sql: &str, caret: usize) -> bool {
    let bytes = sql.as_bytes();
    let end = caret.min(bytes.len());
    let mut index = 0usize;
    let mut state = ScanState::Normal;
    while index < end {
        let byte = bytes[index];
        match state {
            ScanState::Normal => match byte {
                b'\'' => state = ScanState::Single,
                b'"' => state = ScanState::Double,
                b'`' => state = ScanState::Backtick,
                b'#' => state = ScanState::LineComment,
                b'-' if bytes.get(index + 1) == Some(&b'-') => {
                    state = ScanState::LineComment;
                    index += 1;
                }
                b'/' if bytes.get(index + 1) == Some(&b'*') => {
                    state = ScanState::BlockComment;
                    index += 1;
                }
                b'q' | b'Q' if bytes.get(index + 1) == Some(&b'\'') => {
                    if let Some(region_end) = q_quote_end(bytes, index) {
                        // The caret inside an Oracle alternative quote is not a completion context.
                        if region_end > end {
                            return true;
                        }
                        index = region_end.saturating_sub(1);
                    }
                }
                b'$' => {
                    if let Some(region_end) = dollar_quote_end(bytes, index) {
                        // The caret inside a dollar-quoted body is not a completion context.
                        if region_end > end {
                            return true;
                        }
                        index = region_end.saturating_sub(1);
                    }
                }
                _ => {}
            },
            ScanState::Single => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'\'' {
                    if bytes.get(index + 1) == Some(&b'\'') {
                        index += 1;
                    } else {
                        state = ScanState::Normal;
                    }
                }
            }
            ScanState::Double => {
                if byte == b'\\' {
                    index += 1;
                } else if byte == b'"' {
                    if bytes.get(index + 1) == Some(&b'"') {
                        index += 1;
                    } else {
                        state = ScanState::Normal;
                    }
                }
            }
            ScanState::Backtick => {
                if byte == b'`' {
                    state = ScanState::Normal;
                }
            }
            ScanState::Bracket => {}
            ScanState::LineComment => {
                if byte == b'\n' {
                    state = ScanState::Normal;
                }
            }
            ScanState::BlockComment => {
                if byte == b'*' && bytes.get(index + 1) == Some(&b'/') {
                    state = ScanState::Normal;
                    index += 1;
                }
            }
        }
        index += 1;
    }
    matches!(
        state,
        ScanState::Single | ScanState::Double | ScanState::LineComment | ScanState::BlockComment
    )
}

fn classify(token: &Token) -> Option<SqlToken> {
    match token {
        Token::Word(word) => Some(if word.quote_style.is_some() {
            SqlToken::Identifier
        } else if word.keyword != Keyword::NoKeyword {
            SqlToken::Keyword
        } else {
            SqlToken::Identifier
        }),
        Token::Number(_, _) => Some(SqlToken::Number),
        Token::SingleQuotedString(_)
        | Token::DoubleQuotedString(_)
        | Token::TripleSingleQuotedString(_)
        | Token::TripleDoubleQuotedString(_)
        | Token::DollarQuotedString(_)
        | Token::SingleQuotedByteStringLiteral(_)
        | Token::DoubleQuotedByteStringLiteral(_)
        | Token::TripleSingleQuotedByteStringLiteral(_)
        | Token::TripleDoubleQuotedByteStringLiteral(_)
        | Token::SingleQuotedRawStringLiteral(_)
        | Token::DoubleQuotedRawStringLiteral(_)
        | Token::TripleSingleQuotedRawStringLiteral(_)
        | Token::TripleDoubleQuotedRawStringLiteral(_)
        | Token::NationalStringLiteral(_)
        | Token::QuoteDelimitedStringLiteral(_)
        | Token::NationalQuoteDelimitedStringLiteral(_)
        | Token::EscapedStringLiteral(_)
        | Token::UnicodeStringLiteral(_)
        | Token::HexStringLiteral(_) => Some(SqlToken::String),
        Token::Whitespace(
            Whitespace::SingleLineComment { .. } | Whitespace::MultiLineComment(_),
        ) => Some(SqlToken::Comment),
        _ => None,
    }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// Convert a `sqlparser` `Location` (1-based line/column, counted in characters, end-exclusive)
/// into a byte offset in `text`.
fn location_to_offset(text: &str, starts: &[usize], location: Location) -> usize {
    let line = location.line as usize;
    if line == 0 || line > starts.len() {
        return text.len();
    }
    let start = starts[line - 1];
    let line_end = starts.get(line).copied().unwrap_or(text.len());
    let line_text = &text[start..line_end];

    let mut offset = start;
    for (column, character) in (1u64..).zip(line_text.chars()) {
        if column >= location.column {
            break;
        }
        offset += character.len_utf8();
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `;`-delimited statement containing `caret`, as tests of statement scoping expect.
    fn current_statement(sql: &str, caret: usize, dialect: DriverDialect) -> String {
        statement_containing(sql, caret, dialect)
            .map(|range| sql[range].to_string())
            .unwrap_or_default()
    }

    #[test]
    fn highlights_keywords_strings_and_comments() {
        let sql = "SELECT 'a' -- hi\nFROM t WHERE id = 1";
        let spans = highlight(sql);
        let kinds: Vec<SqlToken> = spans.iter().map(|span| span.token).collect();
        assert!(kinds.contains(&SqlToken::Keyword));
        assert!(kinds.contains(&SqlToken::String));
        assert!(kinds.contains(&SqlToken::Comment));
        assert!(kinds.contains(&SqlToken::Number));
        for span in &spans {
            assert!(span.start < span.end);
            assert!(span.end <= sql.len());
            assert!(sql.is_char_boundary(span.start));
            assert!(sql.is_char_boundary(span.end));
        }
    }

    #[test]
    fn formatting_uppercases_keywords() {
        let formatted = format("select id from users where a = 1");
        assert!(formatted.contains("SELECT"));
        assert!(formatted.contains("FROM"));
    }

    #[test]
    fn formatting_keeps_bracketed_identifiers_whole_on_every_connection() {
        // SQL Server SQL pasted into a MySQL/PostgreSQL tab must still format correctly.
        let query = "SELECT * FROM [jiepu_wms].[dbo].[WMS_ITEM] WHERE ([ALLOCATION_GROUP] = '默认分组') ORDER BY [ID] OFFSET 0 ROWS FETCH NEXT 1000 ROWS ONLY";
        let formatted = format(query);
        assert!(
            formatted.contains("[jiepu_wms].[dbo].[WMS_ITEM]"),
            "{formatted}"
        );
        assert!(formatted.contains("[ALLOCATION_GROUP]"), "{formatted}");
        assert!(formatted.contains("[ID]"), "{formatted}");
        assert!(!formatted.contains("[ jiepu_wms ]"), "{formatted}");
        assert!(formatted.contains("SELECT"), "{formatted}");
        assert!(
            formatted.contains("FETCH NEXT 1000 ROWS ONLY"),
            "{formatted}"
        );
    }

    #[test]
    fn formatting_preserves_brackets_in_other_engines_syntax() {
        let mysql = format("select json_extract(doc, '$[0]') from t where `id` = 1");
        assert!(mysql.contains("'$[0]'"), "{mysql}");
        assert!(mysql.contains("`id`"), "{mysql}");

        let postgres = format("select array[1, 2], arr[1] from t");
        assert!(postgres.contains("[1, 2]"), "{postgres}");
        assert!(postgres.contains("[1]"), "{postgres}");
    }

    #[test]
    fn builtin_functions_follow_the_dialect() {
        assert!(!functions_for(DriverDialect::Mysql).is_empty());
        assert!(functions_for(DriverDialect::SqlServer).contains(&"GETDATE"));
        assert!(functions_for(DriverDialect::Postgres).contains(&"NOW"));
        assert!(functions_for(DriverDialect::Oracle).contains(&"SYSDATE"));
        assert!(functions_for(DriverDialect::Sqlite).contains(&"STRFTIME"));
        assert!(functions_for(DriverDialect::Generic).is_empty());
    }

    #[test]
    fn keyword_list_is_populated() {
        assert!(keywords().contains(&"SELECT"));
    }

    #[test]
    fn parses_routine_identity_and_parameters() {
        let procedure = "CREATE DEFINER=`root`@`localhost` PROCEDURE `123`(IN a int, b varchar(10))\nBEGIN\nEND";
        assert_eq!(
            routine_identity_for(procedure, DriverDialect::Mysql),
            Some((RoutineKind::Procedure, "123".to_string()))
        );
        assert_eq!(
            routine_parameters_for(procedure, DriverDialect::Mysql),
            vec!["a", "b"]
        );

        let function = "CREATE FUNCTION new_function()\nRETURNS int\nBEGIN\nRETURN 0;\nEND";
        assert_eq!(
            routine_identity_for(function, DriverDialect::Mysql),
            Some((RoutineKind::Function, "new_function".to_string()))
        );
        assert!(routine_parameters_for(function, DriverDialect::Mysql).is_empty());

        assert_eq!(routine_identity_for("SELECT 1", DriverDialect::Mysql), None);
    }

    #[test]
    fn parses_view_identity_and_select() {
        let definition = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`localhost` SQL SECURITY DEFINER \
                          VIEW `view_wms_count_inventory` AS SELECT `a` AS `id` FROM `t`";
        assert_eq!(
            view_identity_for(definition, DriverDialect::Mysql),
            Some("view_wms_count_inventory".to_string())
        );
        assert_eq!(
            view_select_for(definition, DriverDialect::Mysql),
            Some("SELECT `a` AS `id` FROM `t`".to_string())
        );
        assert_eq!(view_identity_for("SELECT 1", DriverDialect::Mysql), None);
        assert_eq!(view_select_for("SELECT 1", DriverDialect::Mysql), None);
    }

    #[test]
    fn infers_editable_single_table_queries() {
        assert_eq!(
            infer_single_table_for("SELECT * FROM users", DriverDialect::Mysql),
            Some((None, "users".to_string()))
        );
        assert_eq!(
            infer_single_table_for(
                "select id from `app`.`users` where id = 1",
                DriverDialect::Mysql
            ),
            Some((Some("app".to_string()), "users".to_string()))
        );
        // Commas after the table list belong to `LIMIT`, `IN (...)` or `ORDER BY`, not to a
        // second table, so these stay editable.
        assert_eq!(
            infer_single_table_for(
                "SELECT * FROM `thorn_in_interface` WHERE (`ID` = '13') LIMIT 0,1000",
                DriverDialect::Mysql
            ),
            Some((None, "thorn_in_interface".to_string()))
        );
        assert_eq!(
            infer_single_table_for(
                "SELECT a, b FROM t WHERE id IN (1, 2) ORDER BY a, b",
                DriverDialect::Mysql
            ),
            Some((None, "t".to_string()))
        );
        assert_eq!(
            infer_single_table_for(
                "SELECT a FROM t1 JOIN t2 ON t1.id = t2.id",
                DriverDialect::Mysql
            ),
            None
        );
        assert_eq!(
            infer_single_table_for("SELECT a FROM t1, t2", DriverDialect::Mysql),
            None
        );
        assert_eq!(
            infer_single_table_for("SELECT 1", DriverDialect::Mysql),
            None
        );
        assert_eq!(
            infer_single_table_for("UPDATE users SET a = 1", DriverDialect::Mysql),
            None
        );
    }

    #[test]
    fn lists_builtin_functions() {
        let functions = functions_for(DriverDialect::Mysql);
        assert!(functions.contains(&"COUNT"));
        assert!(functions.contains(&"JSON_EXTRACT"));
    }

    #[test]
    fn extracts_referenced_tables_and_aliases() {
        let tables = referenced_tables(
            "SELECT a.id FROM `app`.`users` AS a JOIN orders o ON o.uid = a.id",
            DriverDialect::Mysql,
        );
        assert_eq!(
            tables,
            vec![
                SqlTableRef {
                    database: Some("app".to_string()),
                    name: "users".to_string(),
                    alias: Some("a".to_string()),
                },
                SqlTableRef {
                    database: None,
                    name: "orders".to_string(),
                    alias: Some("o".to_string()),
                },
            ]
        );
    }

    #[test]
    fn extracts_referenced_tables_with_dialect_quoting() {
        // PostgreSQL's double-quoted schema/table separates cleanly in the PostgreSQL dialect.
        let tables = referenced_tables(
            "SELECT * FROM \"public\".\"sys_role\" r WHERE r.id = 1",
            DriverDialect::Postgres,
        );
        assert_eq!(
            tables,
            vec![SqlTableRef {
                database: Some("public".to_string()),
                name: "sys_role".to_string(),
                alias: Some("r".to_string()),
            }]
        );
        // MySQL's backtick-qualified database/table.
        let tables = referenced_tables(
            "SELECT * FROM `test2`.`sys_role` WHERE id = 1",
            DriverDialect::Mysql,
        );
        assert_eq!(
            tables,
            vec![SqlTableRef {
                database: Some("test2".to_string()),
                name: "sys_role".to_string(),
                alias: None,
            }]
        );
        // SQL Server's bracket-quoted schema/table.
        let tables = referenced_tables(
            "SELECT * FROM [dbo].[sys_role] WHERE id = 1",
            DriverDialect::SqlServer,
        );
        assert_eq!(
            tables,
            vec![SqlTableRef {
                database: Some("dbo".to_string()),
                name: "sys_role".to_string(),
                alias: None,
            }]
        );
    }

    #[test]
    fn extracts_comma_separated_from_tables() {
        // Issue #169: `FROM a, b` listed only `a`, so `b`'s columns and `b.` qualifier were
        // missing in WHERE.
        let tables = referenced_tables(
            "SELECT * FROM orders o, customers c, `app`.`users` WHERE c.id = o.uid",
            DriverDialect::Mysql,
        );
        assert_eq!(
            tables,
            vec![
                SqlTableRef {
                    database: None,
                    name: "orders".to_string(),
                    alias: Some("o".to_string()),
                },
                SqlTableRef {
                    database: None,
                    name: "customers".to_string(),
                    alias: Some("c".to_string()),
                },
                SqlTableRef {
                    database: Some("app".to_string()),
                    name: "users".to_string(),
                    alias: None,
                },
            ]
        );

        // The statement after `FROM a, ` expects a table name, and `b.` resolves in WHERE.
        let sql = "SELECT * FROM orders o, customers c WHERE c.";
        let context = completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.qualifier, vec!["c".to_string()]);
        assert_eq!(context.tables.len(), 2);
        let sql = "SELECT * FROM orders, cust";
        let context = completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.kind, SqlCompletionKind::Table);
        // A comma outside the FROM table list is not a table-name slot.
        let sql = "SELECT order_no, cust";
        let context = completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.kind, SqlCompletionKind::Column);
    }

    #[test]
    fn limit_query_sql_adds_the_row_limit_only_where_it_is_safe() {
        // MySQL / PostgreSQL / SQLite / ClickHouse accept a trailing LIMIT.
        assert_eq!(
            limit_query_sql("SELECT * FROM users", DriverDialect::Mysql, 100).as_deref(),
            Some("SELECT * FROM users LIMIT 100")
        );
        assert_eq!(
            limit_query_sql("SELECT 1 LIMIT 5", DriverDialect::Mysql, 100),
            None,
            "a query with its own LIMIT is left alone"
        );
        assert_eq!(
            limit_query_sql("SELECT * FROM users FOR UPDATE", DriverDialect::Mysql, 100),
            None,
            "row locks are not extended"
        );
        assert_eq!(
            limit_query_sql(
                "SELECT a FROM t1 UNION SELECT a FROM t2",
                DriverDialect::Mysql,
                100
            )
            .as_deref(),
            Some("SELECT a FROM t1 UNION SELECT a FROM t2 LIMIT 100")
        );
        assert_eq!(
            limit_query_sql(
                "WITH recent AS (SELECT * FROM logs) SELECT * FROM recent",
                DriverDialect::Postgres,
                25
            )
            .as_deref(),
            Some("WITH recent AS (SELECT * FROM logs) SELECT * FROM recent LIMIT 25")
        );
        assert_eq!(
            limit_query_sql("SELECT 1; -- trailing", DriverDialect::Sqlite, 10).as_deref(),
            Some("SELECT 1 LIMIT 10; -- trailing")
        );
        assert_eq!(
            limit_query_sql("SELECT 1 -- trailing", DriverDialect::Sqlite, 10).as_deref(),
            Some("SELECT 1 LIMIT 10 -- trailing")
        );
        assert_eq!(
            limit_query_sql(
                "SELECT * FROM t SETTINGS max_threads = 0",
                DriverDialect::ClickHouse,
                10
            ),
            None
        );
        // Oracle / Db2 use FETCH FIRST.
        assert_eq!(
            limit_query_sql("SELECT * FROM users ORDER BY id", DriverDialect::Oracle, 50)
                .as_deref(),
            Some("SELECT * FROM users ORDER BY id FETCH FIRST 50 ROWS ONLY")
        );
        assert_eq!(
            limit_query_sql("SELECT * FROM users FOR UPDATE", DriverDialect::Oracle, 50),
            None
        );
        // SQL Server uses TOP after SELECT [ALL|DISTINCT].
        assert_eq!(
            limit_query_sql("SELECT * FROM users", DriverDialect::SqlServer, 50).as_deref(),
            Some("SELECT TOP (50) * FROM users")
        );
        assert_eq!(
            limit_query_sql(
                "SELECT DISTINCT name FROM users ORDER BY name",
                DriverDialect::SqlServer,
                50
            )
            .as_deref(),
            Some("SELECT DISTINCT TOP (50) name FROM users ORDER BY name")
        );
        assert_eq!(
            limit_query_sql("SELECT TOP (5) * FROM users", DriverDialect::SqlServer, 50),
            None
        );
        assert_eq!(
            limit_query_sql(
                "WITH c AS (SELECT 1 AS x) SELECT * FROM c",
                DriverDialect::SqlServer,
                50
            ),
            None
        );
        assert_eq!(
            limit_query_sql(
                "SELECT a FROM t1 UNION SELECT a FROM t2",
                DriverDialect::SqlServer,
                50
            ),
            None
        );
        assert_eq!(
            limit_query_sql(
                "SELECT * INTO copy FROM users",
                DriverDialect::SqlServer,
                50
            ),
            None
        );
        assert_eq!(
            limit_query_sql(
                "SELECT * FROM users ORDER BY id OFFSET 5 ROWS",
                DriverDialect::SqlServer,
                50
            ),
            None
        );
        assert_eq!(
            limit_query_sql(
                "SELECT * FROM users FOR XML PATH('')",
                DriverDialect::SqlServer,
                50
            ),
            None
        );
        // Non-row statements and the disabled limit are never rewritten.
        assert_eq!(
            limit_query_sql("UPDATE users SET a = 1", DriverDialect::Mysql, 10),
            None
        );
        assert_eq!(
            limit_query_sql("SELECT * FROM users", DriverDialect::Mysql, 0),
            None
        );
        assert_eq!(
            limit_query_sql("SELECT * FROM users", DriverDialect::Generic, 10),
            None
        );
    }

    #[test]
    fn analyzes_completion_context() {
        // The table after the caret is still offered (mirrors `SELECT |FROM t`).
        let sql = "SELECT \nFROM ams_item";
        let context = completion_context(sql, "SELECT \n".len(), DriverDialect::Mysql);
        assert_eq!(context.prefix, "");
        assert_eq!(context.kind, SqlCompletionKind::Column);
        assert_eq!(context.tables.len(), 1);
        assert_eq!(context.tables[0].name, "ams_item");

        // A partial identifier after FROM expects a table name.
        let sql = "SELECT * FROM ams";
        let context = completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.prefix, "ams");
        assert_eq!(context.prefix_start, "SELECT * FROM ".len());
        assert_eq!(context.kind, SqlCompletionKind::Table);

        // `alias.` and `db.table.` qualifiers are split out.
        let sql = "SELECT a. FROM t a";
        let context = completion_context(sql, "SELECT a.".len(), DriverDialect::Mysql);
        assert_eq!(context.prefix, "");
        assert_eq!(context.qualifier, vec!["a".to_string()]);

        let sql = "SELECT app.us.";
        let context = completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.qualifier, vec!["app".to_string(), "us".to_string()]);

        // Completion is suppressed inside strings and comments.
        assert!(
            completion_context("SELECT 'abc", "SELECT 'abc".len(), DriverDialect::Mysql).suppress
        );
        assert!(
            completion_context("SELECT 1 -- x", "SELECT 1 -- x".len(), DriverDialect::Mysql)
                .suppress
        );
        assert!(!completion_context("SELECT a.", "SELECT a.".len(), DriverDialect::Mysql).suppress);
    }

    #[test]
    fn detects_the_clause_slot_after_a_table_reference() {
        let dialect = DriverDialect::Mysql;
        for sql in [
            "SELECT * FROM nps_node w",
            "SELECT * FROM nps_node n w",
            "SELECT * FROM nps_node AS n w",
            "SELECT * FROM app.nps_node w",
            "SELECT * FROM a, b w",
            "SELECT * FROM a JOIN b u w",
            "UPDATE orders o w",
            "SELECT * FROM (SELECT * FROM inner_t w",
        ] {
            let context = completion_context(sql, sql.len(), dialect);
            assert!(
                context.clause_position,
                "expected a clause position after the table reference: {sql:?}"
            );
            assert_eq!(context.prefix, "w", "{sql:?}");
        }
        for sql in [
            "SELECT * FROM w",
            "SELECT * FROM orders WHERE w",
            "SELECT * FROM orders GROUP w",
            "SELECT * FROM orders ORDER BY w",
            "SELECT * FROM orders JOIN b u ON u.id = a.id w",
            "SELECT * FROM orders AS w",
            "SELECT w FROM orders",
        ] {
            let context = completion_context(sql, sql.len(), dialect);
            assert!(
                !context.clause_position,
                "did not expect a clause position: {sql:?}"
            );
        }
    }

    #[test]
    fn detects_the_word_after_the_caret_for_phrase_completion() {
        let dialect = DriverDialect::Mysql;
        let sql = "SELECT * FROM users ORD BY id";
        let caret = "SELECT * FROM users ORD".len();
        assert_eq!(
            completion_context(sql, caret, dialect)
                .following_word
                .as_deref(),
            Some("BY")
        );
        let sql = "SELECT * FROM users CR /* comment */ JOIN orders";
        let caret = "SELECT * FROM users CR".len();
        assert_eq!(
            completion_context(sql, caret, dialect)
                .following_word
                .as_deref(),
            Some("JOIN")
        );
        let sql = "SELECT * FROM users CR; SELECT * FROM orders";
        let caret = "SELECT * FROM users CR".len();
        assert_eq!(completion_context(sql, caret, dialect).following_word, None);
        let sql = "SELECT * FROM users CR";
        assert_eq!(
            completion_context(sql, sql.len(), dialect).following_word,
            None
        );
    }

    #[test]
    fn common_keywords_cover_dbxs_everyday_clauses() {
        for keyword in [
            "ORDER BY",
            "GROUP BY",
            "PARTITION BY",
            "LEFT JOIN",
            "LEFT OUTER JOIN",
            "RIGHT JOIN",
            "INNER JOIN",
            "FULL OUTER JOIN",
            "CROSS JOIN",
            "NATURAL JOIN",
            "PRIMARY KEY",
            "FOREIGN KEY",
            "UNION ALL",
            "INSERT INTO",
            "WITH",
            "RECURSIVE",
            "OVER",
            "ROLLUP",
            "CUBE",
            "FETCH",
            "FIRST",
            "ROWS",
            "ONLY",
            "SAVEPOINT",
            "PROCEDURE",
            "FUNCTION",
            "TRIGGER",
            "EXPLAIN",
            "ANALYZE",
            "TRUNCATE",
        ] {
            assert!(
                is_common_keyword(keyword),
                "missing common keyword {keyword}"
            );
        }
    }

    #[test]
    fn dialect_keywords_include_dbxs_engine_specific_phrases() {
        assert!(dialect_keywords(DriverDialect::Mysql).contains(&"ON DUPLICATE KEY UPDATE"));
        assert!(dialect_keywords(DriverDialect::Postgres).contains(&"ON CONFLICT"));
        assert!(dialect_keywords(DriverDialect::Sqlite).contains(&"WITHOUT ROWID"));
        assert!(dialect_keywords(DriverDialect::SqlServer).contains(&"CROSS APPLY"));
        assert!(dialect_keywords(DriverDialect::SqlServer).contains(&"BEGIN TRY"));
        assert!(dialect_keywords(DriverDialect::Oracle).contains(&"ORDER SIBLINGS BY"));
        assert!(dialect_keywords(DriverDialect::ClickHouse).contains(&"PREWHERE"));
    }

    #[test]
    fn whitespace_completion_follows_clause_keywords() {
        let mysql = DriverDialect::Mysql;
        let allowed_end = [
            "SELECT ",
            "SELECT DISTINCT ",
            "SELECT a, ",
            "SELECT * FROM ",
            "SELECT * FROM orders, ",
            "SELECT * FROM orders o, users u, ",
            "SELECT * FROM orders JOIN ",
            "SELECT * FROM orders WHERE id IN (SELECT id FROM ",
            "SELECT * FROM orders WHERE ",
            "SELECT * FROM orders WHERE order_no = 1 AND ",
            "SELECT * FROM orders WHERE (order_no = 1 AND ",
            "SELECT * FROM orders WHERE id IN (SELECT id FROM users WHERE ",
            "SELECT * FROM orders GROUP BY ",
            "SELECT * FROM orders ORDER BY ",
            "SELECT * FROM orders GROUP BY status HAVING ",
            "SELECT * FROM orders o JOIN users u ON ",
            "SELECT * FROM orders o LEFT OUTER JOIN users u ON ",
            "DELETE FROM ",
            "INSERT INTO ",
            "UPDATE ",
            "CREATE TABLE ",
            "UPDATE orders SET ",
            "UPDATE orders SET order_no = 1, ",
            "DELETE FROM orders WHERE ",
            "INSERT INTO orders (status) VALUES (1) RETURNING ",
        ];
        for sql in allowed_end {
            assert!(
                whitespace_completion_allowed(sql, sql.len(), mysql),
                "expected whitespace completion for {sql:?}"
            );
        }
        // A space at the end of a line before the next clause still opens (DBX's
        // `WHERE \nLIMIT` case).
        let where_before_limit = "SELECT * FROM orders WHERE \nLIMIT 10";
        assert!(whitespace_completion_allowed(
            where_before_limit,
            "SELECT * FROM orders WHERE ".len(),
            mysql
        ));
        // A trailing space after an existing word is not a field-list position.
        let mut blocked = vec![
            ("SELECT id, name FROM users", "SELECT id, ".len()),
            (
                "SELECT * FROM orders WHERE id = 1",
                "SELECT * FROM orders WHERE ".len(),
            ),
            (
                "SELECT * FROM orders ORDER BY id",
                "SELECT * FROM orders ORDER BY ".len(),
            ),
            ("UPDATE orders SET status = 'x'", "UPDATE orders SET ".len()),
            ("SELECT a,  FROM orders", "SELECT a,  ".len()),
            (
                "SELECT EXTRACT(YEAR FROM x)",
                "SELECT EXTRACT(YEAR FROM ".len(),
            ),
            (
                "SELECT a IS DISTINCT FROM b",
                "SELECT a IS DISTINCT FROM ".len(),
            ),
            (
                "SELECT * FROM t -- WHERE x",
                "SELECT * FROM t -- WHERE ".len(),
            ),
            ("SELECT 'FROM x'", "SELECT 'FROM ".len()),
            ("SELECT * FROM orders", "SELECT * FROM ".len()),
            (
                "SELECT EXTRACT(YEAR FROM ",
                "SELECT EXTRACT(YEAR FROM ".len(),
            ),
            (
                "SELECT a IS DISTINCT FROM ",
                "SELECT a IS DISTINCT FROM ".len(),
            ),
            (
                "SELECT * FROM orders FOR UPDATE ",
                "SELECT * FROM orders FOR UPDATE ".len(),
            ),
            (
                "SELECT * FROM orders CROSS JOIN users ON ",
                "SELECT * FROM orders CROSS JOIN users ON ".len(),
            ),
            (
                "SELECT * FROM orders JOIN users ON id = 1",
                "SELECT * FROM orders JOIN users ON ".len(),
            ),
            ("", 0),
            ("   ", 3),
        ];
        blocked.extend([
            (
                "SELECT * FROM orders JOIN users ON ",
                "SELECT * FROM orders JOIN users ".len(),
            ),
            (
                "SELECT * FROM orders GROUP BY id",
                "SELECT * FROM orders GROUP BY ".len(),
            ),
            ("UPDATE orders SET id = 1", "UPDATE orders ".len()),
            (
                "SELECT * FROM orders LIMIT 10 ",
                "SELECT * FROM orders LIMIT 10 ".len(),
            ),
        ]);
        for (sql, caret) in blocked {
            assert!(
                !whitespace_completion_allowed(sql, caret, mysql),
                "did not expect whitespace completion for {sql:?} at {caret}"
            );
        }
    }

    #[test]
    fn scopes_statements_around_the_caret() {
        assert_eq!(
            current_statement("SELECT 1; SELECT 2", 5, DriverDialect::Mysql),
            "SELECT 1"
        );
        assert_eq!(
            current_statement("SELECT 1; SELECT 2", 12, DriverDialect::Mysql),
            " SELECT 2"
        );
        assert_eq!(
            current_statement("SELECT ';' FROM t", 5, DriverDialect::Mysql),
            "SELECT ';' FROM t"
        );
    }

    #[test]
    fn plsql_depth_is_oracle_only() {
        // MySQL/PostgreSQL: a bare `BEGIN` starts a transaction, so the following statements are
        // still separate.
        let mysql = "BEGIN; INSERT INTO t VALUES (1); SELECT * FROM t";
        assert_eq!(
            current_statement(mysql, mysql.len(), DriverDialect::Mysql),
            " SELECT * FROM t"
        );
        // MySQL: `IF(...)` is a function, not a block opener.
        let if_fn = "SELECT IF(a, 1, 2) FROM t; SELECT * FROM u";
        assert_eq!(
            current_statement(if_fn, if_fn.len(), DriverDialect::Mysql),
            " SELECT * FROM u"
        );
        // SQL Server: `BEGIN TRANSACTION` is a statement.
        let mssql = "BEGIN TRANSACTION; UPDATE t SET a = 1; SELECT * FROM t";
        assert_eq!(
            current_statement(mssql, mssql.len(), DriverDialect::SqlServer),
            " SELECT * FROM t"
        );
        // Oracle still keeps a PL/SQL block whole.
        assert_eq!(
            current_statement(
                "BEGIN NULL; END; SELECT 1 FROM dual",
                5,
                DriverDialect::Oracle
            ),
            "BEGIN NULL; END"
        );
    }

    #[test]
    fn oracle_scanner_handles_q_quotes_and_plsql_blocks() {
        // A `;` inside an Oracle alternative quote is not a statement boundary.
        assert_eq!(
            current_statement(
                "SELECT q'[a;b]' FROM dual; SELECT 2 FROM dual",
                10,
                DriverDialect::Oracle
            ),
            "SELECT q'[a;b]' FROM dual"
        );
        assert!(
            completion_context("SELECT q'[a;b]' FROM dual", 12, DriverDialect::Oracle).suppress
        );
        // A PL/SQL block's inner `;` does not split the statement.
        let block = "CREATE OR REPLACE PROCEDURE p AS BEGIN NULL; END;";
        let caret = block.find("NULL").unwrap();
        assert_eq!(
            current_statement(block, caret, DriverDialect::Oracle),
            block.trim_end_matches(';')
        );
    }

    #[test]
    fn run_statement_ranges_cover_engine_splitters() {
        // MySQL: DELIMITER / routine bodies and blank lines between statements.
        let mysql = "TRUNCATE table a;\nTRUNCATE table b;\n\nTRUNCATE table c;\n";
        let starts: Vec<usize> = run_statement_ranges(mysql, true, DriverDialect::Mysql)
            .into_iter()
            .map(|range| range.start)
            .collect();
        assert_eq!(
            starts,
            vec![
                0,
                mysql.find("TRUNCATE table b").unwrap(),
                mysql.find("TRUNCATE table c").unwrap(),
            ]
        );
        // SQL Server `GO` ends a batch even without semicolons.
        let go = "SELECT 1\nGO\nSELECT 2\nGO\n";
        let statements: Vec<&str> = run_statement_ranges(go, false, DriverDialect::SqlServer)
            .into_iter()
            .map(|range| &go[range])
            .collect();
        assert_eq!(statements, vec!["SELECT 1", "SELECT 2"]);
        // Oracle `/` finishes a PL/SQL block without leaking into the next statement.
        let oracle = "BEGIN\n  NULL;\nEND;\n/\nSELECT 1 FROM dual;";
        let statements: Vec<&str> = run_statement_ranges(oracle, false, DriverDialect::Oracle)
            .into_iter()
            .map(|range| &oracle[range])
            .collect();
        assert_eq!(
            statements,
            vec!["BEGIN\n  NULL;\nEND", "SELECT 1 FROM dual"]
        );
        // Doubled quotes and SQL Server bracket identifiers hide their semicolons.
        let quoted = "SELECT 'it''s;ok' AS marker;\nSELECT 2;";
        let statements: Vec<&str> = run_statement_ranges(quoted, false, DriverDialect::Postgres)
            .into_iter()
            .map(|range| &quoted[range])
            .collect();
        assert_eq!(statements, vec!["SELECT 'it''s;ok' AS marker", "SELECT 2"]);
        let bracket = "SELECT [a;b] FROM t;\nSELECT 2;";
        let statements: Vec<&str> = run_statement_ranges(bracket, false, DriverDialect::SqlServer)
            .into_iter()
            .map(|range| &bracket[range])
            .collect();
        assert_eq!(statements, vec!["SELECT [a;b] FROM t", "SELECT 2"]);
    }

    #[test]
    fn oracle_names_are_schema_qualified() {
        assert_eq!(
            view_identity_for(
                "CREATE OR REPLACE VIEW \"APP\".\"V\" AS SELECT 1 FROM dual",
                DriverDialect::Oracle
            ),
            Some("APP.V".to_string())
        );
        assert_eq!(
            routine_identity_for(
                "CREATE OR REPLACE FUNCTION \"APP\".\"F\"(p1 NUMBER) RETURN NUMBER AS BEGIN RETURN 0; END;",
                DriverDialect::Oracle
            ),
            Some((RoutineKind::Function, "APP.F".to_string()))
        );
        assert!(is_schema_qualified(DriverDialect::Oracle));
        assert!(is_schema_qualified(DriverDialect::Postgres));
        assert!(!is_schema_qualified(DriverDialect::Mysql));
    }
}
