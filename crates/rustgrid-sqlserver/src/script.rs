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

use crate::connection::{
    ensure_sql_read_only, needs_single_batch, run_batch_sets, run_statement, use_database,
};
use crate::helpers::{is_dml, split_statements};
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
        let connect = manager.connect();
        let connected = if let Some(timeout) = manager.connect_timeout() {
            tokio::time::timeout(timeout, connect)
                .await
                .map_err(|_| Error::Connection("SQL Server connection timed out".to_string()))?
        } else {
            connect.await
        };
        let mut client = connected.map_err(crate::driver::map_connect_error)?;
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
            objects.insert(name.to_lowercase());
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
        Ok(results
            .drain(..)
            .next()
            .unwrap_or_else(|| empty_script_result(sql)))
    }

    async fn execute_many(&mut self, sql: &str) -> Result<Vec<QueryResult>> {
        ensure_sql_read_only(self.read_only, sql)?;
        let statements = split_statements(sql);
        if statements.is_empty() {
            return Ok(vec![empty_script_result(sql)]);
        }
        if needs_single_batch(&statements) {
            let prepared = statements
                .iter()
                .map(|statement| self.prepare(statement))
                .collect::<Vec<_>>()
                .join(";\n");
            let results = run_batch_sets(&mut self.client, &prepared).await?;
            if statements.iter().any(|statement| is_ddl(statement)) {
                self.refresh_objects().await?;
            }
            return Ok(results);
        }
        let mut results = Vec::new();
        for statement in statements {
            let prepared = self.prepare(&statement);
            let statement_results = if is_dml(&prepared) {
                vec![run_statement(&mut self.client, &prepared, &[]).await?]
            } else {
                run_batch_sets(&mut self.client, &prepared).await?
            };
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

/// Qualify one-part relation identifiers in their original SQL text. AST spans handle normal SQL;
/// parser-rejected engine syntax uses the SQL parser tokenizer as a conservative fallback.
pub(crate) fn rewrite_relations(sql: &str, schema: &str, objects: &HashSet<String>) -> String {
    if is_module_definition(sql) {
        return sql.to_string();
    }
    let dialect = MsSqlDialect {};
    let Ok(mut statements) = Parser::parse_sql(&dialect, sql) else {
        return rewrite_unparsed_relations(sql, schema, objects);
    };
    let mut edits = Vec::new();
    for statement in &mut statements {
        let mut names = NameCollector::default();
        let _ = statement.visit(&mut names);
        let mut target_spans = HashSet::new();
        for identifier in &names.alias_targets {
            if names.aliases.contains(&identifier.value.to_lowercase()) {
                target_spans.insert((identifier.span.start.line, identifier.span.start.column));
            }
        }
        let _ = ast::visit_relations_mut(statement, |name| {
            if name.0.len() == 1
                && let ObjectNamePart::Identifier(identifier) = &name.0[0]
            {
                let alias_target = target_spans
                    .contains(&(identifier.span.start.line, identifier.span.start.column));
                push_ident_edit(sql, identifier, objects, &names, alias_target, &mut edits);
            }
            ControlFlow::<()>::Continue(())
        });
        for identifier in &names.drop_targets {
            push_ident_edit(sql, identifier, objects, &names, false, &mut edits);
        }
    }
    apply_qualifier_edits(sql, schema, edits)
}

fn empty_script_result(sql: &str) -> QueryResult {
    QueryResult {
        statement: sql.trim().to_string(),
        columns: Vec::new(),
        rows: Vec::new(),
        rows_affected: 0,
        has_result_set: false,
        last_insert_id: None,
    }
}

fn rewrite_unparsed_relations(sql: &str, schema: &str, objects: &HashSet<String>) -> String {
    use sqlparser::tokenizer::{Token, Tokenizer};
    let dialect = MsSqlDialect {};
    let Ok(tokens) = Tokenizer::new(&dialect, sql).tokenize_with_location() else {
        return sql.to_string();
    };
    let mut edits = Vec::new();
    let mut statement_start = 0;
    for statement_end in 0..=tokens.len() {
        let is_boundary = statement_end == tokens.len()
            || tokens
                .get(statement_end)
                .is_some_and(|token| matches!(token.token, Token::SemiColon));
        if !is_boundary {
            continue;
        }
        let statement_tokens = &tokens[statement_start..statement_end];
        rewrite_unparsed_statement(sql, statement_tokens, objects, &mut edits);
        statement_start = statement_end + 1;
    }
    apply_qualifier_edits(sql, schema, edits)
}

fn rewrite_unparsed_statement(
    sql: &str,
    tokens: &[sqlparser::tokenizer::TokenWithSpan],
    objects: &HashSet<String>,
    edits: &mut Vec<usize>,
) {
    use sqlparser::tokenizer::Token;
    let tokens: Vec<_> = tokens
        .iter()
        .filter(|token| !matches!(token.token, Token::Whitespace(_)))
        .collect();
    let ctes = declared_cte_names(&tokens);
    for (index, token) in tokens.iter().enumerate() {
        let keyword = match &token.token {
            Token::Word(word)
                if matches!(
                    word.value.to_ascii_uppercase().as_str(),
                    "FROM" | "JOIN" | "UPDATE" | "INTO"
                ) =>
            {
                word.value.to_ascii_uppercase()
            }
            _ => continue,
        };
        let Some(next) = tokens.get(index + 1) else {
            continue;
        };
        let Token::Word(identifier) = &next.token else {
            continue;
        };
        let lower = identifier.value.to_lowercase();
        if identifier.value.starts_with(['#', '@'])
            || ctes.contains(&lower)
            || !objects.contains(&lower)
            || tokens
                .get(index + 2)
                .is_some_and(|after| matches!(after.token, Token::Period))
            || matches!(keyword.as_str(), "FROM" | "JOIN")
                && tokens
                    .get(index + 2)
                    .is_some_and(|after| matches!(after.token, Token::LParen))
        {
            continue;
        }
        let offset = location_offset(sql, next.span.start.line, next.span.start.column);
        if offset <= sql.len() && sql.is_char_boundary(offset) {
            edits.push(offset);
        }
    }
}

fn declared_cte_names(tokens: &[&sqlparser::tokenizer::TokenWithSpan]) -> HashSet<String> {
    use sqlparser::tokenizer::Token;
    let mut names = HashSet::new();
    for (index, token) in tokens.iter().enumerate() {
        if !matches!(&token.token, Token::Word(word) if word.value.eq_ignore_ascii_case("WITH")) {
            continue;
        }
        let mut cursor = index + 1;
        while let Some(token) = tokens.get(cursor)
            && let Token::Word(word) = &token.token
        {
            if word.value.eq_ignore_ascii_case("AS") {
                break;
            }
            let name = word.value.to_lowercase();
            let mut after_name = cursor + 1;
            if tokens
                .get(after_name)
                .is_some_and(|token| matches!(token.token, Token::LParen))
            {
                after_name += 1;
                let mut depth = 1usize;
                while let Some(token) = tokens.get(after_name) {
                    match token.token {
                        Token::LParen => depth += 1,
                        Token::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    after_name += 1;
                }
                after_name += 1;
            }
            if tokens.get(after_name).is_some_and(|token| {
                matches!(&token.token, Token::Word(word) if word.value.eq_ignore_ascii_case("AS"))
            }) && tokens.get(after_name + 1).is_some_and(|token| matches!(token.token, Token::LParen)) {
                names.insert(name);
                cursor = after_name + 2;
                continue;
            }
            cursor += 1;
        }
    }
    names
}

fn apply_qualifier_edits(sql: &str, schema: &str, mut edits: Vec<usize>) -> String {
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
    alias_target: bool,
    edits: &mut Vec<usize>,
) {
    let lower = identifier.value.to_lowercase();
    if !identifier.value.starts_with(['#', '@'])
        && !names.ctes.contains(&lower)
        && !(alias_target && names.aliases.contains(&lower))
        && !names
            .function_spans
            .contains(&(identifier.span.start.line, identifier.span.start.column))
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
    function_spans: HashSet<(u64, u64)>,
    drop_targets: Vec<sqlparser::ast::Ident>,
    alias_targets: Vec<sqlparser::ast::Ident>,
}

impl VisitorMut for NameCollector {
    type Break = ();

    fn pre_visit_statement(&mut self, statement: &mut Statement) -> ControlFlow<Self::Break> {
        match statement {
            Statement::Drop { names, .. } => {
                for name in names {
                    if name.0.len() == 1
                        && let ObjectNamePart::Identifier(identifier) = &name.0[0]
                    {
                        self.drop_targets.push(identifier.clone());
                    }
                }
            }
            Statement::Update(update) => {
                if let TableFactor::Table { name, .. } = &update.table.relation
                    && name.0.len() == 1
                    && let Some(identifier) = name.0[0].as_ident()
                {
                    self.alias_targets.push(identifier.clone());
                }
            }
            Statement::Delete(delete) => {
                for name in &delete.tables {
                    if name.0.len() == 1
                        && let ObjectNamePart::Identifier(identifier) = &name.0[0]
                    {
                        self.alias_targets.push(identifier.clone());
                    }
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, query: &mut ast::Query) -> ControlFlow<Self::Break> {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                self.ctes.insert(cte.alias.name.value.to_lowercase());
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
                self.aliases.insert(alias.name.value.to_lowercase());
            }
            if args.is_some()
                && name.0.len() == 1
                && let Some(identifier) = name.0[0].as_ident()
            {
                self.function_spans
                    .insert((identifier.span.start.line, identifier.span.start.column));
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
        names.iter().map(|name| name.to_lowercase()).collect()
    }

    #[test]
    fn empty_script_execution_result_is_safe_and_has_no_result_set() {
        let result = empty_script_result("  ");
        assert!(result.statement.is_empty());
        assert!(result.columns.is_empty());
        assert!(result.rows.is_empty());
        assert!(!result.has_result_set);
    }

    #[test]
    fn dml_statements_use_the_row_count_execution_path() {
        for sql in [
            "INSERT INTO Matriz (Id) VALUES (1)",
            "UPDATE Matriz SET Id = 1",
            "DELETE FROM Matriz",
        ] {
            assert!(is_dml(sql), "{sql}");
        }
        assert!(!is_dml("SELECT * FROM Matriz"));
    }

    #[test]
    fn a_client_batch_separator_alone_has_no_server_statement() {
        assert!(split_statements("GO").is_empty());
    }

    #[test]
    fn split_batches_remove_go_before_single_batch_joining() {
        let statements = split_statements("DECLARE @x int; SELECT @x;\nGO\nSELECT 2");
        assert!(!statements.iter().any(|statement| statement.trim() == "GO"));
        assert_eq!(
            statements.join(";\n"),
            "DECLARE @x int;\nSELECT @x;\nSELECT 2"
        );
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
            (
                "SELECT * FROM Matriz Matriz",
                "SELECT * FROM [CyD].Matriz Matriz",
            ),
            (
                "SELECT * FROM Matriz AS matriz",
                "SELECT * FROM [CyD].Matriz AS matriz",
            ),
            (
                "UPDATE Matriz SET Id=1 FROM Matriz Matriz",
                "UPDATE Matriz SET Id=1 FROM [CyD].Matriz Matriz",
            ),
            ("DELETE m FROM Matriz m", "DELETE m FROM [CyD].Matriz m"),
            (
                "DELETE Matriz FROM Matriz Matriz",
                "DELETE Matriz FROM [CyD].Matriz Matriz",
            ),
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
        assert_eq!(
            rewrite_relations(broken, "CyD", &names),
            "SELECT * FROM [CyD].Matriz WHERE ("
        );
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

    #[test]
    fn fallback_qualifies_catalog_tables_when_engine_syntax_is_unparsed() {
        let names = objects(&["Matriz", "AÑO"]);
        for (sql, expected) in [
            (
                "SELECT * FROM Matriz OPTION (RECOMPILE)",
                "SELECT * FROM [CyD].Matriz OPTION (RECOMPILE)",
            ),
            (
                "SELECT * FROM Matriz FOR JSON PATH",
                "SELECT * FROM [CyD].Matriz FOR JSON PATH",
            ),
            (
                "SELECT * FROM other.Matriz JOIN Matriz ON 1=1",
                "SELECT * FROM other.Matriz JOIN [CyD].Matriz ON 1=1",
            ),
            (
                "WITH Matriz AS (SELECT 1 AS Id) SELECT * FROM Matriz OPTION (RECOMPILE)",
                "WITH Matriz AS (SELECT 1 AS Id) SELECT * FROM Matriz OPTION (RECOMPILE)",
            ),
            (
                "WITH c (Id) AS (SELECT 1) SELECT * FROM c OPTION (RECOMPILE)",
                "WITH c (Id) AS (SELECT 1) SELECT * FROM c OPTION (RECOMPILE)",
            ),
            (
                "WITH Matriz AS (SELECT 1) SELECT * FROM Matriz OPTION (RECOMPILE); SELECT * FROM Matriz OPTION (RECOMPILE)",
                "WITH Matriz AS (SELECT 1) SELECT * FROM Matriz OPTION (RECOMPILE); SELECT * FROM [CyD].Matriz OPTION (RECOMPILE)",
            ),
            (
                "SELECT N'café 😀' FROM AÑO OPTION (RECOMPILE)",
                "SELECT N'café 😀' FROM [CyD].AÑO OPTION (RECOMPILE)",
            ),
            (
                "INSERT INTO Matriz (Id) VALUES (1) OPTION (RECOMPILE)",
                "INSERT INTO [CyD].Matriz (Id) VALUES (1) OPTION (RECOMPILE)",
            ),
            (
                "UPDATE Matriz SET Id=1 OPTION (RECOMPILE)",
                "UPDATE [CyD].Matriz SET Id=1 OPTION (RECOMPILE)",
            ),
            (
                "SELECT * FROM #Matriz OPTION (RECOMPILE)",
                "SELECT * FROM #Matriz OPTION (RECOMPILE)",
            ),
            (
                "SELECT * FROM Matriz(1) OPTION (RECOMPILE)",
                "SELECT * FROM Matriz(1) OPTION (RECOMPILE)",
            ),
        ] {
            assert_eq!(rewrite_relations(sql, "CyD", &names), expected, "{sql}");
        }
    }

    #[test]
    fn names_from_one_statement_do_not_suppress_rewrites_in_another() {
        let names = objects(&["Matriz"]);
        assert_eq!(
            rewrite_relations(
                "WITH Matriz AS (SELECT 1) SELECT * FROM Matriz; SELECT * FROM Matriz",
                "CyD",
                &names,
            ),
            "WITH Matriz AS (SELECT 1) SELECT * FROM Matriz; SELECT * FROM [CyD].Matriz"
        );
        assert_eq!(
            rewrite_relations(
                "SELECT * FROM Matriz Matriz; SELECT * FROM Matriz(1); SELECT * FROM Matriz",
                "CyD",
                &names,
            ),
            "SELECT * FROM [CyD].Matriz Matriz; SELECT * FROM Matriz(1); SELECT * FROM [CyD].Matriz"
        );
    }

    #[test]
    fn object_and_alias_comparison_is_unicode_case_insensitive() {
        let names = ["año".to_lowercase()].into_iter().collect();
        assert_eq!(
            rewrite_relations("SELECT * FROM AÑO", "CyD", &names),
            "SELECT * FROM [CyD].AÑO"
        );
        assert_eq!(
            rewrite_relations("UPDATE año SET Id=1 FROM AÑO año", "CyD", &names),
            "UPDATE año SET Id=1 FROM [CyD].AÑO año"
        );
    }
}
