//! Client-side read-only SQL checks for drivers whose engine has no session-level read-only
//! switch (Oracle, SQL Server).
//!
//! A connection opened in 只读安全模式 must never let a write slip through, so a script is
//! allowed only when `sqlparser` parses all of it in the dialect and every statement is provably
//! read-only: `SELECT`/`WITH … SELECT`/`TABLE`/`VALUES` without `SELECT … INTO` or row-locking
//! clauses, `EXPLAIN` of a read-only statement, `SHOW`/`DESCRIBE`, `USE`, session `SET`/
//! `ALTER SESSION`, variable `DECLARE`, and transaction control. Anything the parser cannot
//! classify — procedural blocks, `CALL`/`EXEC`, dynamic SQL, unknown syntax — is refused.
//!
//! This is a guard against accidental writes from normal statements, not a security sandbox:
//! an expression may still invoke a stored function with autonomous side effects, so real
//! protection is a read-only database account.

use sqlparser::ast::{Cte, Query, Select, SetExpr, Statement};
use sqlparser::dialect::{Dialect, GenericDialect, MsSqlDialect, OracleDialect};
use sqlparser::parser::Parser;

use crate::DriverDialect;

/// The message drivers return when read-only mode refuses a statement. Kept identical to the
/// client-side guards of the other drivers (ClickHouse, MongoDB, Redis).
pub const READ_ONLY_ERROR: &str =
    "This connection is read-only; enable writes in the connection settings.";

/// Whether every statement in `sql` is provably read-only in `dialect`'s grammar. Unparseable or
/// empty input is refused (`false`), so a read-only connection never runs a statement it could
/// not classify.
pub fn sql_is_read_only(sql: &str, dialect: DriverDialect) -> bool {
    let stripped;
    let sql = if dialect == DriverDialect::SqlServer {
        stripped = strip_batch_separators(sql);
        stripped.as_str()
    } else {
        sql
    };
    let Ok(statements) = Parser::parse_sql(dialect_for(dialect).as_ref(), sql) else {
        return false;
    };
    !statements.is_empty() && statements.iter().all(statement_is_read_only)
}

/// The `sqlparser` dialect used for the read-only check.
fn dialect_for(dialect: DriverDialect) -> Box<dyn Dialect> {
    match dialect {
        DriverDialect::Oracle => Box::new(OracleDialect {}),
        DriverDialect::SqlServer => Box::new(MsSqlDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

/// Drop T-SQL batch separator lines (`GO` alone on a line, optionally with a repeat count), which
/// are a client-side convention rather than SQL and would make the parser reject an otherwise
/// read-only script.
fn strip_batch_separators(sql: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for line in sql.lines() {
        let trimmed = line.trim();
        let is_go = trimmed.eq_ignore_ascii_case("go")
            || trimmed
                .strip_prefix("GO ")
                .or_else(|| trimmed.strip_prefix("go "))
                .is_some_and(|rest| {
                    !rest.trim().is_empty() && rest.trim().chars().all(|c| c.is_ascii_digit())
                });
        kept.push(if is_go { ";" } else { line });
    }
    kept.join("\n")
}

fn statement_is_read_only(statement: &Statement) -> bool {
    match statement {
        Statement::Query(query) => query_is_read_only(query),
        // `EXPLAIN ANALYZE` executes the inner statement, so it is only allowed when that
        // statement is read-only itself.
        Statement::Explain { statement, .. } => statement_is_read_only(statement),
        Statement::ExplainTable { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowCatalogs { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowProcessList { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowCharset(_)
        | Statement::ShowObjects(_)
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowCollation { .. } => true,
        Statement::Use(_) | Statement::Set(_) | Statement::AlterSession { .. } => true,
        // A cursor declaration's `FOR <query>` must itself be read-only; a plain variable
        // declaration changes no data.
        Statement::Declare { stmts } => stmts
            .iter()
            .all(|declare| declare.for_query.as_deref().is_none_or(query_is_read_only)),
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. } => true,
        _ => false,
    }
}

fn query_is_read_only(query: &Query) -> bool {
    if query
        .with
        .as_ref()
        .is_some_and(|with| !with.cte_tables.iter().all(cte_is_read_only))
    {
        return false;
    }
    // `FOR UPDATE` / `FOR SHARE` take write-intent locks, so a read-only session refuses them.
    if !query.locks.is_empty() {
        return false;
    }
    set_expr_is_read_only(&query.body)
}

fn cte_is_read_only(cte: &Cte) -> bool {
    query_is_read_only(&cte.query)
}

fn set_expr_is_read_only(body: &SetExpr) -> bool {
    match body {
        SetExpr::Select(select) => select_is_read_only(select),
        SetExpr::Query(query) => query_is_read_only(query),
        SetExpr::SetOperation { left, right, .. } => {
            set_expr_is_read_only(left) && set_expr_is_read_only(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => true,
        SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) => false,
    }
}

fn select_is_read_only(select: &Select) -> bool {
    // `SELECT … INTO new_table` (T-SQL) creates and fills a table.
    select.into.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oracle(sql: &str) -> bool {
        sql_is_read_only(sql, DriverDialect::Oracle)
    }

    fn sqlserver(sql: &str) -> bool {
        sql_is_read_only(sql, DriverDialect::SqlServer)
    }

    #[test]
    fn oracle_reads_are_allowed() {
        assert!(oracle("SELECT * FROM emp"));
        assert!(oracle("SELECT * FROM emp WHERE dept = 10 ORDER BY id"));
        assert!(oracle("WITH c AS (SELECT id FROM emp) SELECT id FROM c"));
        assert!(oracle("SELECT 1 FROM dual"));
        assert!(oracle("SELECT /*+ INDEX(e idx_emp) */ * FROM emp e"));
        assert!(oracle(
            "SELECT id, name FROM emp START WITH mgr IS NULL CONNECT BY PRIOR id = mgr"
        ));
    }

    #[test]
    fn oracle_writes_and_unclassifiable_blocks_are_refused() {
        assert!(!oracle("INSERT INTO emp (id) VALUES (1)"));
        assert!(!oracle("UPDATE emp SET name = 'x' WHERE id = 1"));
        assert!(!oracle("DELETE FROM emp WHERE id = 1"));
        assert!(!oracle(
            "MERGE INTO emp t USING src s ON (t.id = s.id) WHEN MATCHED THEN UPDATE SET t.name = s.name"
        ));
        assert!(!oracle("CREATE TABLE t (id NUMBER)"));
        assert!(!oracle("ALTER TABLE emp ADD (x NUMBER)"));
        assert!(!oracle("DROP TABLE emp"));
        assert!(!oracle("TRUNCATE TABLE emp"));
        assert!(!oracle("GRANT SELECT ON emp TO scott"));
        assert!(!oracle("REVOKE SELECT ON emp FROM scott"));
        assert!(!oracle("COMMENT ON TABLE emp IS 'x'"));
        assert!(!oracle("SELECT * FROM emp FOR UPDATE"));
        // Oracle's EXPLAIN PLAN inserts the plan into PLAN_TABLE, so it is a write.
        assert!(!oracle("EXPLAIN PLAN FOR SELECT * FROM emp"));
        assert!(!oracle(
            "WITH c AS (SELECT 1 FROM dual) INSERT INTO emp (id) SELECT 1 FROM dual"
        ));
        // PL/SQL blocks and dynamic SQL are not provably read-only.
        assert!(!oracle("BEGIN NULL; END;"));
        assert!(!oracle("BEGIN EXECUTE IMMEDIATE 'DROP TABLE emp'; END;"));
        assert!(!oracle(
            "DECLARE n NUMBER; BEGIN SELECT COUNT(*) INTO n FROM emp; END;"
        ));
        assert!(!oracle("CALL p_archive()"));
        assert!(!oracle(""));
        assert!(!oracle("   -- only a comment"));
    }

    #[test]
    fn sqlserver_reads_are_allowed() {
        assert!(sqlserver(
            "SELECT TOP 10 [id], [name] FROM [dbo].[users] ORDER BY [id]"
        ));
        assert!(sqlserver("WITH c AS (SELECT 1 AS x) SELECT x FROM c"));
        assert!(sqlserver("SELECT * FROM sys.objects WHERE type = 'U'"));
        assert!(sqlserver("SELECT @p1"));
        assert!(sqlserver("SELECT COUNT(*) FROM dbo.orders FOR JSON PATH"));
    }

    #[test]
    fn sqlserver_writes_and_dynamic_sql_are_refused() {
        assert!(!sqlserver("INSERT INTO t (a) VALUES (1)"));
        assert!(!sqlserver("UPDATE t SET a = 1"));
        assert!(!sqlserver("DELETE FROM t"));
        assert!(!sqlserver(
            "MERGE t USING s ON t.id = s.id WHEN MATCHED THEN DELETE;"
        ));
        assert!(!sqlserver("CREATE TABLE t (a INT)"));
        assert!(!sqlserver("DROP TABLE t"));
        assert!(!sqlserver("TRUNCATE TABLE t"));
        assert!(!sqlserver("SELECT * INTO new_table FROM t"));
        assert!(!sqlserver("EXEC('DROP TABLE t')"));
        assert!(!sqlserver("EXEC sp_help"));
        assert!(!sqlserver("EXECUTE ('DELETE FROM t')"));
        assert!(!sqlserver("EXEC sp_executesql N'DELETE FROM t'"));
        assert!(!sqlserver("BULK INSERT t FROM 'x.csv'"));
        assert!(!sqlserver("DBCC CHECKDB"));
        assert!(!sqlserver(
            "WITH c AS (SELECT 1 AS x) DELETE FROM t WHERE id IN (SELECT x FROM c)"
        ));
        assert!(!sqlserver(""));
    }

    #[test]
    fn sqlserver_batch_separators_and_session_statements() {
        assert!(sqlserver("SELECT 1\nGO\nSELECT 2\nGO"));
        assert!(sqlserver("USE [other]\nGO\nSELECT 1"));
        assert!(!sqlserver("USE [other]\nGO\nDELETE FROM t\nGO"));
        assert!(sqlserver("SET NOCOUNT ON;\nSELECT 1"));
    }
}
