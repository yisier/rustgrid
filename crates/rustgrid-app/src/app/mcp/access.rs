//! Which SQL an agent may run without the user's approval.
//!
//! `rustgrid_core::read_only` guards against accidental writes and knows the statement kinds; it is
//! not enough on its own here, because an agent can be steered by hostile text it read. Anything
//! the scan below cannot vouch for is not refused, it only needs approval, so it errs on that side.

use rustgrid_core::{DriverDialect, read_only::sql_is_read_only};

/// Functions known to have no side effects. Others (user functions, `nextval`,
/// `pg_terminate_backend`, `openquery`, ...) need approval.
const SAFE_FUNCTIONS: &[&str] = &[
    "abs",
    "avg",
    "cast",
    "ceil",
    "ceiling",
    "char_length",
    "charindex",
    "coalesce",
    "concat",
    "concat_ws",
    "convert",
    "count",
    "count_big",
    "cume_dist",
    "current_database",
    "current_date",
    "current_schema",
    "current_timestamp",
    "current_user",
    "database",
    "date",
    "date_add",
    "date_format",
    "date_part",
    "date_sub",
    "date_trunc",
    "dateadd",
    "datediff",
    "datefromparts",
    "datename",
    "datepart",
    "datetrunc",
    "day",
    "db_name",
    "decode",
    "dense_rank",
    "eomonth",
    "extract",
    "first_value",
    "floor",
    "format",
    "getdate",
    "getutcdate",
    "greatest",
    "group_concat",
    "grouping",
    "hour",
    "ifnull",
    "iif",
    "instr",
    "isnull",
    "isnumeric",
    "julianday",
    "lag",
    "last_day",
    "last_value",
    "lead",
    "least",
    "left",
    "len",
    "length",
    "listagg",
    "lower",
    "lpad",
    "ltrim",
    "max",
    "median",
    "min",
    "minute",
    "mod",
    "month",
    "months_between",
    "now",
    "nth_value",
    "ntile",
    "nullif",
    "nvl",
    "nvl2",
    "patindex",
    "percent_rank",
    "percentile_cont",
    "percentile_disc",
    "position",
    "power",
    "quarter",
    "rank",
    "regexp_replace",
    "regexp_substr",
    "replace",
    "reverse",
    "right",
    "round",
    "row_number",
    "rpad",
    "rtrim",
    "schema_name",
    "second",
    "sign",
    "split_part",
    "sqrt",
    "stddev",
    "stdev",
    "strftime",
    "string_agg",
    "stuff",
    "substr",
    "substring",
    "sum",
    "sysdate",
    "sysdatetime",
    "to_char",
    "to_date",
    "to_number",
    "to_timestamp",
    "trim",
    "trunc",
    "try_cast",
    "try_convert",
    "upper",
    "var",
    "variance",
    "version",
    "week",
    "year",
];

/// Keywords and types that may precede `(` without being a call.
const BEFORE_PAREN: &[&str] = &[
    "all",
    "and",
    "any",
    "as",
    "between",
    "bigint",
    "binary",
    "by",
    "case",
    "char",
    "cross",
    "decimal",
    "distinct",
    "else",
    "except",
    "exists",
    "filter",
    "float",
    "from",
    "group",
    "having",
    "in",
    "int",
    "integer",
    "intersect",
    "join",
    "like",
    "materialized",
    "not",
    "numeric",
    "nvarchar",
    "on",
    "or",
    "over",
    "partition",
    "recursive",
    "select",
    "sets",
    "then",
    "time",
    "timestamp",
    "top",
    "union",
    "using",
    "values",
    "varbinary",
    "varchar",
    "when",
    "where",
    "within",
];

/// Words that never belong in a plain read. An unquoted column with one of these names only costs
/// an approval.
const WRITE_WORDS: &[&str] = &[
    "alter",
    "analyze",
    "attach",
    "backup",
    "call",
    "commit",
    "copy",
    "create",
    "dbcc",
    "deallocate",
    "declare",
    "delete",
    "deny",
    "detach",
    "do",
    "drop",
    "exec",
    "execute",
    "grant",
    "insert",
    "into",
    "kill",
    "load",
    "lock",
    "merge",
    "openquery",
    "openrowset",
    "opendatasource",
    "optimize",
    "outfile",
    "dumpfile",
    "pragma",
    "prepare",
    "reconfigure",
    "refresh",
    "rename",
    "restore",
    "revoke",
    "rollback",
    "set",
    "shutdown",
    "truncate",
    "update",
    "use",
    "vacuum",
    "waitfor",
];

const FIRST_WORDS: &[&str] = &[
    "select", "with", "show", "describe", "desc", "explain", "values", "table",
];

/// Whether the whole script is a plain read an agent may run unattended.
pub(super) fn runs_without_approval(sql: &str, dialect: DriverDialect) -> bool {
    sql_is_read_only(sql, dialect) && scan(sql, dialect)
}

/// The engines disagree on where some literals and comments end, and the parser follows only one of
/// them. A script using such constructs could hide a statement, so it is not vouched for.
fn scan(sql: &str, dialect: DriverDialect) -> bool {
    // `\'` (MySQL, ClickHouse), `/* /* */`, `/*! ... */`, `$tag$ ... $tag$`, `#` comments.
    if sql.contains(['\\', '#', '$']) || sql.contains("/*") || sql.contains("//") {
        return false;
    }
    // `[a'b]` is an identifier on SQL Server and SQLite and an index elsewhere.
    if dialect != DriverDialect::SqlServer && sql.contains('[') {
        return false;
    }
    let chars: Vec<char> = sql.chars().collect();
    let mut at = 0;
    // The previous token: a word (lower-cased, whether it was quoted) or a symbol.
    let mut word: Option<(String, bool)> = None;
    let mut after_dot = false;
    let mut statement_start = true;
    while at < chars.len() {
        let c = chars[at];
        if c.is_whitespace() {
            at += 1;
        } else if c == '-' && chars.get(at + 1) == Some(&'-') {
            // MySQL reads `--x` as two minus signs.
            if !chars.get(at + 2).is_none_or(|c| c.is_whitespace()) {
                return false;
            }
            while at < chars.len() && chars[at] != '\n' {
                // Some engines also end a line at a lone carriage return.
                if chars[at] == '\r' && chars.get(at + 1).is_some_and(|c| *c != '\n') {
                    return false;
                }
                at += 1;
            }
        } else if matches!(c, '\'' | '"' | '`' | '[') {
            // Oracle's `q'[ ... ]'` ends elsewhere than an ordinary literal.
            if c == '\''
                && word
                    .as_ref()
                    .is_some_and(|(word, quoted)| !quoted && matches!(word.as_str(), "q" | "nq"))
            {
                return false;
            }
            let close = if c == '[' { ']' } else { c };
            at += 1;
            loop {
                match chars.get(at) {
                    None => return false,
                    Some(found) if *found == close => {
                        at += 1;
                        if chars.get(at) != Some(&close) {
                            break;
                        }
                        at += 1;
                    }
                    Some(_) => at += 1,
                }
            }
            if statement_start {
                return false;
            }
            word = (c != '\'').then(|| (String::new(), true));
            after_dot = false;
        } else if c.is_alphanumeric() || matches!(c, '_' | '@') {
            let start = at;
            while at < chars.len()
                && (chars[at].is_alphanumeric() || matches!(chars[at], '_' | '@'))
            {
                at += 1;
            }
            let text: String = chars[start..at].iter().collect::<String>().to_lowercase();
            if statement_start && !FIRST_WORDS.contains(&text.as_str()) {
                return false;
            }
            statement_start = false;
            if !after_dot && WRITE_WORDS.contains(&text.as_str()) {
                return false;
            }
            // A qualified name is never one of the built-in functions.
            word = Some((text, after_dot));
            after_dot = false;
        } else {
            if c == '('
                && let Some((name, special)) = &word
                && (*special
                    || !(SAFE_FUNCTIONS.contains(&name.as_str())
                        || BEFORE_PAREN.contains(&name.as_str())))
            {
                return false;
            }
            statement_start = c == ';' || (statement_start && c == '(');
            after_dot = c == '.';
            word = None;
            at += 1;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use DriverDialect::*;

    #[test]
    fn plain_reads_run_unattended() {
        for (sql, dialect) in [
            ("SELECT 1", Generic),
            (
                "SELECT TOP (10) * FROM [ventas].[pedidos] WHERE id IN (1, 2)",
                SqlServer,
            ),
            (
                "SELECT count(*), max(\"a\") FROM public.t -- note; DROP\nGROUP BY b;",
                Postgres,
            ),
            (
                "WITH x AS (SELECT 1 AS a) SELECT * FROM x JOIN (SELECT 2 AS a) y ON (x.a = y.a)",
                Postgres,
            ),
            ("SELECT t.`update`, 'it''s; DELETE' FROM t", Mysql),
            ("SHOW TABLES", Mysql),
            ("SELECT current_database(), version()", Postgres),
            ("SELECT DB_NAME(), SCHEMA_NAME()", SqlServer),
            ("SELECT 1; SELECT 2", Sqlite),
        ] {
            assert!(runs_without_approval(sql, dialect), "{sql}");
        }
    }

    #[test]
    fn writes_and_side_effects_need_approval() {
        for (sql, dialect) in [
            ("", Generic),
            ("DELETE FROM t", Generic),
            ("SELECT 1; DELETE FROM t", Generic),
            ("SELECT * INTO copia FROM t", SqlServer),
            (
                "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
                Postgres,
            ),
            ("SELECT pg_terminate_backend(1)", Postgres),
            ("SELECT nextval('s')", Postgres),
            ("SELECT dbo.count(1)", SqlServer),
            ("SELECT * FROM OPENQUERY(srv, 'DELETE t')", SqlServer),
            ("SELECT * FROM t FOR UPDATE", Postgres),
            ("SELECT 1 INTO OUTFILE '/tmp/x'", Mysql),
            ("SET GLOBAL general_log = 1", Mysql),
            ("EXPLAIN ANALYZE DELETE FROM t", Postgres),
            ("EXEC sp_who", SqlServer),
            ("PRAGMA journal_mode = WAL", Sqlite),
        ] {
            assert!(!runs_without_approval(sql, dialect), "{sql}");
        }
    }

    /// Each hides a second statement from a parser that ends a literal or comment elsewhere than
    /// the engine does.
    #[test]
    fn text_the_engines_read_differently_needs_approval() {
        for (sql, dialect) in [
            (r"SELECT '\'' ; DELETE FROM t; -- '", Mysql),
            ("SELECT 1 /*! INTO OUTFILE '/tmp/x' */", Mysql),
            ("SELECT 1 /* /* */ ; DELETE FROM t; /* */ */", Mysql),
            ("SELECT 1 --1; DELETE FROM t", Mysql),
            ("SELECT 1 # '\n; DELETE FROM t; -- '", Mysql),
            ("SELECT $$ ; DELETE FROM t; $$", Mysql),
            ("SELECT x['] FROM t; DELETE FROM t; --']", Sqlite),
            (
                "SELECT q'[ ' ]' || ' ; DELETE FROM t; -- ' FROM dual",
                Oracle,
            ),
        ] {
            assert!(!scan(sql, dialect), "{sql}");
        }
    }
}
