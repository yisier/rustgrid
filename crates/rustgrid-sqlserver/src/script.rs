//! Query editor sessions for SQL Server's schema selector.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::ControlFlow;

use async_trait::async_trait;
use bb8::ManageConnection;
use futures_util::TryStreamExt;
use rustgrid_core::{Error, QueryResult, Result, ScriptSession};
use sqlparser::ast::{self, ObjectNamePart, Statement, TableFactor, VisitMut, VisitorMut};
use sqlparser::dialect::MsSqlDialect;
use sqlparser::parser::Parser;
use tiberius::ToSql;

use crate::connection::{ensure_sql_read_only, needs_single_batch, run_batch_sets, use_database};
use crate::helpers::split_statements;
use crate::pool::{ConnectionManager, SqlClient};

pub(crate) struct SqlServerScriptSession {
    client: SqlClient,
    schema: String,
    objects: HashSet<String>,
    read_only: bool,
    rewrite_enabled: bool,
}

impl SqlServerScriptSession {
    pub(crate) async fn open(
        manager: &ConnectionManager,
        database: Option<&str>,
        schema: &str,
        read_only: bool,
    ) -> Result<Self> {
        let mut client = manager
            .connect()
            .await
            .map_err(|error| Error::Connection(error.to_string()))?;
        if let Some(database) = database {
            use_database(&mut client, database).await?;
        }
        let objects = load_schema_objects(&mut client, schema).await?;
        // This is a dedicated, non-pooled connection. Dropping it at session end prevents open
        // transactions, SET changes, USE, and temporary tables from leaking into a later borrower.
        Ok(Self {
            client,
            schema: schema.to_string(),
            objects,
            read_only,
            rewrite_enabled: true,
        })
    }

    fn prepare(&mut self, sql: &str) -> String {
        prepare_sql(sql, &self.schema, &self.objects, &mut self.rewrite_enabled)
    }

    async fn refresh_objects(&mut self) -> Result<()> {
        self.objects = load_schema_objects(&mut self.client, &self.schema).await?;
        Ok(())
    }
}

async fn load_schema_objects(client: &mut SqlClient, schema: &str) -> Result<HashSet<String>> {
    // @P1 is bound by Tiberius; the selected schema never becomes catalog SQL text.
    let query = "SELECT name FROM sys.objects WHERE schema_id = SCHEMA_ID(@P1) AND type IN ('U', 'V') UNION ALL SELECT name FROM sys.synonyms WHERE schema_id = SCHEMA_ID(@P1)";
    let bind: &dyn ToSql = &schema;
    let mut stream = client
        .query(Cow::Borrowed(query), &[bind])
        .await
        .map_err(crate::driver::map_query_error)?;
    let mut objects = HashSet::new();
    while let Some(item) = stream
        .try_next()
        .await
        .map_err(crate::driver::map_query_error)?
    {
        if let tiberius::QueryItem::Row(row) = item
            && let Some(name) = row.get::<&str, _>(0)
        {
            objects.insert(name.to_ascii_lowercase());
        }
    }
    drop(stream);
    Ok(objects)
}

fn prepare_sql(
    sql: &str,
    schema: &str,
    objects: &HashSet<String>,
    rewrite_enabled: &mut bool,
) -> String {
    if starts_with_use(sql) {
        *rewrite_enabled = false;
        return sql.to_string();
    }
    if !*rewrite_enabled {
        return sql.to_string();
    }
    rewrite_relations(sql, schema, objects)
}

#[async_trait]
impl ScriptSession for SqlServerScriptSession {
    async fn execute(&mut self, sql: &str) -> Result<QueryResult> {
        let mut results = self.execute_many(sql).await?;
        Ok(results.remove(0))
    }

    async fn execute_many(&mut self, sql: &str) -> Result<Vec<QueryResult>> {
        ensure_sql_read_only(self.read_only, sql)?;
        let statements = split_statements(sql);
        let statements = if statements.is_empty() {
            vec![sql.to_string()]
        } else {
            statements
        };
        if statements
            .iter()
            .any(|statement| starts_with_use(statement))
        {
            self.rewrite_enabled = false;
            return run_batch_sets(&mut self.client, sql).await;
        }
        if needs_single_batch(&statements) {
            let prepared = if self.rewrite_enabled {
                rewrite_relations(sql, &self.schema, &self.objects)
            } else {
                sql.to_string()
            };
            let results = run_batch_sets(&mut self.client, &prepared).await?;
            if statements.iter().any(|statement| is_ddl(statement)) {
                self.refresh_objects().await?;
            }
            return Ok(results);
        }
        let mut results = Vec::new();
        for statement in statements {
            let prepared = self.prepare(&statement);
            let statement_results = run_batch_sets(&mut self.client, &prepared).await?;
            if is_ddl(&statement) {
                self.refresh_objects().await?;
            }
            results.extend(statement_results);
        }
        Ok(results)
    }
}

fn starts_with_use(sql: &str) -> bool {
    sql.trim_start()
        .get(..3)
        .is_some_and(|keyword| keyword.eq_ignore_ascii_case("USE"))
        && sql
            .trim_start()
            .as_bytes()
            .get(3)
            .is_none_or(|byte| byte.is_ascii_whitespace())
}

fn is_ddl(sql: &str) -> bool {
    sql.trim_start()
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .next()
        .is_some_and(|keyword| {
            matches!(
                keyword.to_ascii_uppercase().as_str(),
                "CREATE" | "ALTER" | "DROP"
            )
        })
}

/// Qualify one-part relation identifiers in their original SQL text. A parse failure leaves the
/// input intact; inserts are based on sqlparser's identifier spans, preserving every other byte.
pub(crate) fn rewrite_relations(sql: &str, schema: &str, objects: &HashSet<String>) -> String {
    if is_module_definition(sql) {
        return sql.to_string();
    }
    let dialect = MsSqlDialect {};
    let Ok(mut statements) = Parser::parse_sql(&dialect, sql) else {
        return sql.to_string();
    };
    let mut names = NameCollector::default();
    for statement in &mut statements {
        let _ = statement.visit(&mut names);
    }

    let mut edits = Vec::new();
    let _ = ast::visit_relations_mut(&mut statements, |name| {
        if name.0.len() == 1
            && let ObjectNamePart::Identifier(identifier) = &name.0[0]
        {
            push_ident_edit(sql, identifier, objects, &names, &mut edits);
        }
        ControlFlow::<()>::Continue(())
    });
    for identifier in &names.drop_targets {
        push_ident_edit(sql, identifier, objects, &names, &mut edits);
    }
    edits.sort_unstable();
    edits.dedup();
    let qualifier = format!("[{}].", schema.replace(']', "]]"));
    let mut rewritten = sql.to_string();
    for offset in edits.into_iter().rev() {
        rewritten.insert_str(offset, &qualifier);
    }
    rewritten
}

fn is_module_definition(sql: &str) -> bool {
    let dialect = MsSqlDialect {};
    let Ok(tokens) = sqlparser::tokenizer::Tokenizer::new(&dialect, sql).tokenize() else {
        return false;
    };
    let words: Vec<String> = tokens
        .iter()
        .filter_map(|token| match token {
            sqlparser::tokenizer::Token::Word(word) => Some(word.value.to_ascii_uppercase()),
            _ => None,
        })
        .take(5)
        .collect();
    if !matches!(words.first().map(String::as_str), Some("CREATE" | "ALTER")) {
        return false;
    }
    let mut index = 1;
    if words.get(index).is_some_and(|word| word == "OR") {
        index += 1;
        if words.get(index).is_some_and(|word| word == "ALTER") {
            index += 1;
        }
    }
    matches!(
        words.get(index).map(String::as_str),
        Some("VIEW" | "PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER")
    )
}

fn push_ident_edit(
    sql: &str,
    identifier: &sqlparser::ast::Ident,
    objects: &HashSet<String>,
    names: &NameCollector,
    edits: &mut Vec<usize>,
) {
    let lower = identifier.value.to_ascii_lowercase();
    if !identifier.value.starts_with(['#', '@'])
        && !names.ctes.contains(&lower)
        && !names.aliases.contains(&lower)
        && !names.functions.contains(&lower)
        && objects.contains(&lower)
    {
        let offset = location_offset(
            sql,
            identifier.span.start.line,
            identifier.span.start.column,
        );
        if offset <= sql.len() && sql.is_char_boundary(offset) {
            edits.push(offset);
        }
    }
}

#[derive(Default)]
struct NameCollector {
    ctes: HashSet<String>,
    aliases: HashSet<String>,
    functions: HashSet<String>,
    drop_targets: Vec<sqlparser::ast::Ident>,
}

impl VisitorMut for NameCollector {
    type Break = ();

    fn pre_visit_statement(&mut self, statement: &mut Statement) -> ControlFlow<Self::Break> {
        if let Statement::Drop { names, .. } = statement {
            for name in names {
                if name.0.len() == 1
                    && let ObjectNamePart::Identifier(identifier) = &name.0[0]
                {
                    self.drop_targets.push(identifier.clone());
                }
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, query: &mut ast::Query) -> ControlFlow<Self::Break> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.ctes.insert(cte.alias.name.value.to_ascii_lowercase());
            }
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
            if args.is_some()
                && name.0.len() == 1
                && let Some(identifier) = name.0[0].as_ident()
            {
                self.functions.insert(identifier.value.to_ascii_lowercase());
            }
        }
        ControlFlow::Continue(())
    }
}

fn location_offset(sql: &str, line: u64, column: u64) -> usize {
    let line_start = sql
        .split_inclusive('\n')
        .take(line.saturating_sub(1) as usize)
        .map(str::len)
        .sum::<usize>();
    let line_text = sql.get(line_start..).unwrap_or_default();
    line_start
        + line_text
            .chars()
            .take(column.saturating_sub(1) as usize)
            .map(char::len_utf8)
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn objects(names: &[&str]) -> HashSet<String> {
        names.iter().map(|name| name.to_ascii_lowercase()).collect()
    }

    #[test]
    fn rewrites_table_positions_and_keeps_original_spacing() {
        let names = objects(&["Matriz"]);
        assert_eq!(
            rewrite_relations("SELECT * FROM Matriz", "CyD", &names),
            "SELECT * FROM [CyD].Matriz"
        );
        assert_eq!(
            rewrite_relations("SELECT Matriz.Id FROM Matriz", "CyD", &names),
            "SELECT Matriz.Id FROM [CyD].Matriz"
        );
    }

    #[test]
    fn skips_qualified_names_ctes_alias_targets_functions_and_literals() {
        let names = objects(&["Matriz", "m", "Calc"]);
        for (sql, expected) in [
            ("SELECT * FROM dbo.Matriz", "SELECT * FROM dbo.Matriz"),
            (
                "WITH Matriz AS (SELECT 1 AS Id) SELECT * FROM Matriz",
                "WITH Matriz AS (SELECT 1 AS Id) SELECT * FROM Matriz",
            ),
            (
                "UPDATE m SET Id = 1 FROM Matriz m",
                "UPDATE m SET Id = 1 FROM [CyD].Matriz m",
            ),
            ("DELETE m FROM Matriz m", "DELETE m FROM [CyD].Matriz m"),
            ("SELECT * FROM Calc(1)", "SELECT * FROM Calc(1)"),
            (
                "SELECT 'FROM Matriz' AS x -- Matriz\nFROM Matriz",
                "SELECT 'FROM Matriz' AS x -- Matriz\nFROM [CyD].Matriz",
            ),
            ("SELECT * FROM #Matriz", "SELECT * FROM #Matriz"),
            ("SELECT * FROM @Matriz", "SELECT * FROM @Matriz"),
            ("SELECT * FROM [Matriz]", "SELECT * FROM [CyD].[Matriz]"),
            ("SELECT * FROM other.Matriz", "SELECT * FROM other.Matriz"),
            (
                "CREATE TABLE NewObject (Id int)",
                "CREATE TABLE NewObject (Id int)",
            ),
            (
                "CREATE VIEW v AS SELECT * FROM Matriz",
                "CREATE VIEW v AS SELECT * FROM Matriz",
            ),
            (
                "CREATE OR ALTER PROCEDURE p AS SELECT * FROM Matriz",
                "CREATE OR ALTER PROCEDURE p AS SELECT * FROM Matriz",
            ),
            (
                "ALTER TABLE Matriz ADD Name varchar(10)",
                "ALTER TABLE [CyD].Matriz ADD Name varchar(10)",
            ),
            ("DROP TABLE Matriz", "DROP TABLE [CyD].Matriz"),
            (
                "INSERT INTO Matriz (Id) VALUES (1)",
                "INSERT INTO [CyD].Matriz (Id) VALUES (1)",
            ),
            ("UPDATE Matriz SET Id = 1", "UPDATE [CyD].Matriz SET Id = 1"),
            ("DELETE FROM Matriz", "DELETE FROM [CyD].Matriz"),
            (
                "SELECT * FROM Matriz, OtherTable",
                "SELECT * FROM [CyD].Matriz, OtherTable",
            ),
            (
                "SELECT * FROM Matriz CROSS APPLY dbo.fn(Matriz.Id)",
                "SELECT * FROM [CyD].Matriz CROSS APPLY dbo.fn(Matriz.Id)",
            ),
        ] {
            assert_eq!(rewrite_relations(sql, "CyD", &names), expected, "{sql}");
        }
    }

    #[test]
    fn schema_table_alias_collision_keeps_column_qualifier_and_rewrites_only_from_name() {
        let names = objects(&["Matriz"]);
        assert_eq!(
            rewrite_relations("SELECT Matriz.Id FROM Matriz", "CyD", &names),
            "SELECT Matriz.Id FROM [CyD].Matriz"
        );
    }

    #[test]
    fn preserves_multibyte_prefix_and_does_not_rewrite_unknown_names() {
        let names = objects(&["Matriz"]);
        assert_eq!(
            rewrite_relations("SELECT N'café 😀'; SELECT * FROM Matriz", "CyD", &names),
            "SELECT N'café 😀'; SELECT * FROM [CyD].Matriz"
        );
        let other = "SELECT * FROM dbo_only";
        assert_eq!(rewrite_relations(other, "CyD", &names), other);
    }

    #[test]
    fn parse_errors_are_sent_unchanged_and_use_disables_following_rewrites() {
        let names = objects(&["Matriz"]);
        let broken = "SELECT * FROM Matriz WHERE (";
        assert_eq!(rewrite_relations(broken, "CyD", &names), broken);
        let mut enabled = true;
        assert_eq!(
            prepare_sql("USE otherdb", "CyD", &names, &mut enabled),
            "USE otherdb"
        );
        assert_eq!(
            prepare_sql("SELECT * FROM Matriz", "CyD", &names, &mut enabled),
            "SELECT * FROM Matriz"
        );
    }
}
