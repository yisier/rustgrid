//! Ready-made statements for the query editor, written for the engine at hand.
//!
//! A template marks the parts to fill in as `${1:name}`; the marks never reach the document, and
//! part 1 is selected after the insertion. A `schema_name.` in a part is dropped for engines whose
//! tables have no schema.

use std::ops::Range;

use rustgrid_core::DriverDialect;

use super::line_edit::LineEdit;

/// The sections of the toolbar menu, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnippetGroup {
    Query,
    Change,
    Structure,
    Routine,
}

impl SnippetGroup {
    pub(super) fn label_key(self) -> &'static str {
        match self {
            Self::Query => "snippet.group.query",
            Self::Change => "snippet.group.change",
            Self::Structure => "snippet.group.structure",
            Self::Routine => "snippet.group.routine",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Snippet {
    /// What to type to be offered it. Its label is the key `snippet.<trigger>`, except for the
    /// commands of non-SQL engines, which are listed by their own name.
    pub trigger: &'static str,
    pub group: SnippetGroup,
    template: &'static str,
}

/// A snippet ready for the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Expansion {
    pub text: String,
    /// The bytes of `text` to select: the first part to fill in, else the end.
    pub selection: Range<usize>,
}

/// Which language a query tab speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnippetLanguage {
    Sql(DriverDialect),
    /// One JSON command per run (MongoDB).
    Documents,
    /// One command per line (Redis).
    KeyValue,
}

const fn snippet(trigger: &'static str, group: SnippetGroup, template: &'static str) -> Snippet {
    Snippet {
        trigger,
        group,
        template,
    }
}

/// The snippets of a language, in menu order.
pub(super) fn snippets(language: SnippetLanguage) -> Vec<Snippet> {
    match language {
        SnippetLanguage::Sql(dialect) => sql_snippets(dialect),
        SnippetLanguage::Documents => DOCUMENTS.to_vec(),
        SnippetLanguage::KeyValue => KEY_VALUE.to_vec(),
    }
}

impl Snippet {
    /// What the menu and the completion popup call it.
    pub(super) fn label(&self, language: SnippetLanguage) -> String {
        match language {
            SnippetLanguage::Sql(_) => t!(format!("snippet.{}", self.trigger)).to_string(),
            _ => self.trigger.to_string(),
        }
    }

    /// Whether it is a whole statement, rather than an expression to use inside one.
    pub(super) fn is_statement(&self) -> bool {
        self.trigger != "case"
    }

    /// The text to insert, with every line after the first starting with `indent`.
    pub(super) fn expand(&self, language: SnippetLanguage, indent: &str) -> Expansion {
        let schemas = matches!(
            language,
            SnippetLanguage::Sql(
                DriverDialect::SqlServer
                    | DriverDialect::Postgres
                    | DriverDialect::Oracle
                    | DriverDialect::Db2
            )
        );
        let mut text = String::new();
        let mut selection = None;
        let mut rest = self.template;
        while let Some(at) = rest.find("${") {
            text.push_str(&rest[..at]);
            let (number, tail) = rest[at + 2..].split_once(':').unwrap_or_default();
            let (part, tail) = tail.split_once('}').unwrap_or_default();
            let start = text.len();
            text.push_str(match part.strip_prefix("schema_name.") {
                Some(bare) if !schemas => bare,
                _ => part,
            });
            if number == "1" && selection.is_none() {
                selection = Some(start..text.len());
            }
            rest = tail;
        }
        text.push_str(rest);
        let selection = selection.unwrap_or(text.len()..text.len());
        if indent.is_empty() {
            return Expansion { text, selection };
        }
        let shift = |at: usize| at + text[..at].matches('\n').count() * indent.len();
        Expansion {
            selection: shift(selection.start)..shift(selection.end),
            text: text.replace('\n', &format!("\n{indent}")),
        }
    }

    /// The edit that puts it in place of `selection`.
    pub(super) fn insertion(
        &self,
        language: SnippetLanguage,
        text: &str,
        selection: Range<usize>,
    ) -> LineEdit {
        let expansion = self.expand(language, indent_at(text, selection.start));
        LineEdit {
            selection: selection.start + expansion.selection.start
                ..selection.start + expansion.selection.end,
            range: selection,
            text: expansion.text,
        }
    }
}

/// The white space that starts the line `at` is on, up to `at`.
pub(super) fn indent_at(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |found| found + 1)..at];
    &line[..line.len() - line.trim_start().len()]
}

/// What to select after an edit that turned `old` into `new`, when it was the completion popup
/// putting a snippet in place of its typed trigger. The popup itself can only insert plain text.
pub(super) fn accepted(
    old: &str,
    new: &str,
    caret: usize,
    dialect: DriverDialect,
) -> Option<Range<usize>> {
    let grown = new.len().checked_sub(old.len())?;
    let before = new.get(..caret)?;
    let language = SnippetLanguage::Sql(dialect);
    sql_snippets(dialect).iter().find_map(|snippet| {
        let first_line = snippet.expand(language, "").text;
        let first_line = first_line.lines().next()?;
        // The caret ends up behind the inserted text, whose indentation is its first line's.
        let start = before.rfind(first_line)?;
        let expansion = snippet.expand(language, indent_at(new, start));
        let typed = expansion.text.len().checked_sub(grown)?;
        (before[start..] == expansion.text
            && (1..=snippet.trigger.len()).contains(&typed)
            && old.get(..start) == Some(&new[..start])
            && old.get(start + typed..) == Some(&new[caret..])
            && is_subsequence(&old[start..start + typed], snippet.trigger))
        .then(|| start + expansion.selection.start..start + expansion.selection.end)
    })
}

fn is_subsequence(typed: &str, trigger: &str) -> bool {
    let mut letters = trigger.chars();
    typed
        .chars()
        .all(|typed| letters.any(|letter| letter == typed.to_ascii_lowercase()))
}

fn sql_snippets(dialect: DriverDialect) -> Vec<Snippet> {
    use DriverDialect::*;
    use SnippetGroup::*;

    let mut list = Vec::new();
    let mut add = |trigger, group, template: &'static str| {
        if !template.is_empty() {
            list.push(snippet(trigger, group, template));
        }
    };
    let limit = matches!(dialect, Mysql | Sqlite | Postgres | ClickHouse);

    add(
        "sel",
        Query,
        match dialect {
            SqlServer => "SELECT TOP (10) *\nFROM ${1:schema_name.table_name};",
            _ if limit => "SELECT *\nFROM ${1:schema_name.table_name}\nLIMIT 10;",
            _ => "SELECT *\nFROM ${1:schema_name.table_name}\nFETCH FIRST 10 ROWS ONLY;",
        },
    );
    add(
        "selw",
        Query,
        "SELECT ${2:column_name}\nFROM ${1:schema_name.table_name}\nWHERE ${3:column_name} = ${4:value};",
    );
    // Oracle takes no AS before a table alias, and every engine does without it.
    add(
        "selj",
        Query,
        "SELECT a.*, b.*\nFROM ${1:schema_name.table_a} a\nINNER JOIN ${2:schema_name.table_b} b ON b.${3:id} = a.${4:id};",
    );
    add(
        "selg",
        Query,
        "SELECT ${2:column_name}, COUNT(*) AS total\nFROM ${1:schema_name.table_name}\nGROUP BY ${2:column_name}\nHAVING COUNT(*) > 1\nORDER BY total DESC;",
    );
    add(
        "cte",
        Query,
        "WITH ${1:cte_name} AS (\n    SELECT ${2:column_name}\n    FROM ${3:schema_name.table_name}\n)\nSELECT *\nFROM ${1:cte_name};",
    );
    add(
        "page",
        Query,
        if limit {
            "SELECT *\nFROM ${1:schema_name.table_name}\nORDER BY ${2:id}\nLIMIT 50 OFFSET 0;"
        } else {
            "SELECT *\nFROM ${1:schema_name.table_name}\nORDER BY ${2:id}\nOFFSET 0 ROWS FETCH NEXT 50 ROWS ONLY;"
        },
    );
    add(
        "win",
        Query,
        "SELECT ${2:column_name}, ROW_NUMBER() OVER (PARTITION BY ${2:column_name} ORDER BY ${3:id}) AS row_num\nFROM ${1:schema_name.table_name};",
    );
    add(
        "case",
        Query,
        "CASE\n    WHEN ${1:condition} THEN ${2:value}\n    ELSE ${3:NULL}\nEND",
    );
    add(
        "expl",
        Query,
        match dialect {
            Mysql | Postgres | ClickHouse => "EXPLAIN\nSELECT *\nFROM ${1:schema_name.table_name};",
            Sqlite => "EXPLAIN QUERY PLAN\nSELECT *\nFROM ${1:table_name};",
            Oracle => {
                "EXPLAIN PLAN FOR\nSELECT *\nFROM ${1:schema_name.table_name};\n\nSELECT *\nFROM TABLE(DBMS_XPLAN.DISPLAY);"
            }
            _ => "",
        },
    );

    add(
        "ins",
        Change,
        "INSERT INTO ${1:schema_name.table_name} (${2:column_name})\nVALUES (${3:value});",
    );
    add(
        "upd",
        Change,
        match dialect {
            ClickHouse => {
                "ALTER TABLE ${1:table_name}\nUPDATE ${2:column_name} = ${3:value}\nWHERE ${4:id} = ${5:value};"
            }
            _ => {
                "UPDATE ${1:schema_name.table_name}\nSET ${2:column_name} = ${3:value}\nWHERE ${4:id} = ${5:value};"
            }
        },
    );
    add(
        "del",
        Change,
        match dialect {
            ClickHouse => "ALTER TABLE ${1:table_name}\nDELETE WHERE ${2:id} = ${3:value};",
            _ => "DELETE FROM ${1:schema_name.table_name}\nWHERE ${2:id} = ${3:value};",
        },
    );
    add(
        "ups",
        Change,
        match dialect {
            SqlServer => {
                "MERGE INTO ${1:schema_name.table_name} AS t\nUSING (VALUES (${2:1}, ${3:value})) AS s (id, column_name)\n    ON t.id = s.id\nWHEN MATCHED THEN\n    UPDATE SET column_name = s.column_name\nWHEN NOT MATCHED THEN\n    INSERT (id, column_name) VALUES (s.id, s.column_name);"
            }
            Db2 => {
                "MERGE INTO ${1:schema_name.table_name} AS t\nUSING (VALUES (${2:1}, ${3:value})) AS s (id, column_name)\n    ON t.id = s.id\nWHEN MATCHED THEN\n    UPDATE SET t.column_name = s.column_name\nWHEN NOT MATCHED THEN\n    INSERT (id, column_name) VALUES (s.id, s.column_name);"
            }
            Oracle => {
                "MERGE INTO ${1:schema_name.table_name} t\nUSING (SELECT ${2:1} AS id, ${3:value} AS column_name FROM dual) s\n    ON (t.id = s.id)\nWHEN MATCHED THEN\n    UPDATE SET t.column_name = s.column_name\nWHEN NOT MATCHED THEN\n    INSERT (id, column_name) VALUES (s.id, s.column_name);"
            }
            Postgres | Sqlite => {
                "INSERT INTO ${1:schema_name.table_name} (id, ${2:column_name})\nVALUES (${3:1}, ${4:value})\nON CONFLICT (id) DO UPDATE\nSET ${2:column_name} = EXCLUDED.${2:column_name};"
            }
            Mysql => {
                "INSERT INTO ${1:table_name} (id, ${2:column_name})\nVALUES (${3:1}, ${4:value})\nON DUPLICATE KEY UPDATE ${2:column_name} = VALUES(${2:column_name});"
            }
            ClickHouse | Generic => "",
        },
    );
    add(
        "tran",
        Change,
        match dialect {
            SqlServer => {
                "BEGIN TRY\n    BEGIN TRANSACTION;\n\n    ${1:-- statements}\n\n    COMMIT TRANSACTION;\nEND TRY\nBEGIN CATCH\n    IF @@TRANCOUNT > 0\n        ROLLBACK TRANSACTION;\n    THROW;\nEND CATCH;"
            }
            Mysql => "START TRANSACTION;\n\n${1:-- statements}\n\nCOMMIT;",
            Postgres | Sqlite => "BEGIN;\n\n${1:-- statements}\n\nCOMMIT;",
            Oracle => {
                "BEGIN\n    ${1:NULL;}\n    COMMIT;\nEXCEPTION\n    WHEN OTHERS THEN\n        ROLLBACK;\n        RAISE;\nEND;"
            }
            _ => "",
        },
    );

    add(
        "ctab",
        Structure,
        match dialect {
            SqlServer => {
                "CREATE TABLE ${1:schema_name.table_name} (\n    id INT IDENTITY(1, 1) NOT NULL PRIMARY KEY,\n    ${2:name} NVARCHAR(100) NOT NULL,\n    created_at DATETIME2 NOT NULL DEFAULT SYSDATETIME()\n);"
            }
            Mysql => {
                "CREATE TABLE ${1:table_name} (\n    id INT NOT NULL AUTO_INCREMENT PRIMARY KEY,\n    ${2:name} VARCHAR(100) NOT NULL,\n    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP\n);"
            }
            Postgres => {
                "CREATE TABLE ${1:schema_name.table_name} (\n    id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n    ${2:name} TEXT NOT NULL,\n    created_at TIMESTAMPTZ NOT NULL DEFAULT now()\n);"
            }
            Sqlite => {
                "CREATE TABLE ${1:table_name} (\n    id INTEGER PRIMARY KEY,\n    ${2:name} TEXT NOT NULL,\n    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP\n);"
            }
            Oracle => {
                "CREATE TABLE ${1:schema_name.table_name} (\n    id NUMBER GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n    ${2:name} VARCHAR2(100) NOT NULL,\n    created_at TIMESTAMP DEFAULT SYSTIMESTAMP NOT NULL\n);"
            }
            ClickHouse => {
                "CREATE TABLE ${1:table_name} (\n    id UInt64,\n    ${2:name} String,\n    created_at DateTime DEFAULT now()\n)\nENGINE = MergeTree\nORDER BY id;"
            }
            Db2 => {
                "CREATE TABLE ${1:schema_name.table_name} (\n    id INTEGER NOT NULL GENERATED ALWAYS AS IDENTITY PRIMARY KEY,\n    ${2:name} VARCHAR(100) NOT NULL\n);"
            }
            Generic => {
                "CREATE TABLE ${1:table_name} (\n    id INTEGER NOT NULL PRIMARY KEY,\n    ${2:name} VARCHAR(100) NOT NULL\n);"
            }
        },
    );
    add(
        "acol",
        Structure,
        match dialect {
            SqlServer => {
                "ALTER TABLE ${1:schema_name.table_name}\nADD ${2:column_name} ${3:NVARCHAR(100)} NULL;"
            }
            Oracle => {
                "ALTER TABLE ${1:schema_name.table_name}\nADD (${2:column_name} ${3:VARCHAR2(100)});"
            }
            ClickHouse => "ALTER TABLE ${1:table_name}\nADD COLUMN ${2:column_name} ${3:String};",
            Sqlite => "ALTER TABLE ${1:table_name}\nADD COLUMN ${2:column_name} ${3:TEXT};",
            _ => {
                "ALTER TABLE ${1:schema_name.table_name}\nADD COLUMN ${2:column_name} ${3:VARCHAR(100)};"
            }
        },
    );
    add(
        "cidx",
        Structure,
        match dialect {
            ClickHouse => "",
            _ => "CREATE INDEX ${2:index_name}\nON ${1:schema_name.table_name} (${3:column_name});",
        },
    );
    add(
        "cview",
        Structure,
        "CREATE VIEW ${1:schema_name.view_name} AS\nSELECT ${2:column_name}\nFROM ${3:schema_name.table_name};",
    );

    add(
        "proc",
        Routine,
        match dialect {
            SqlServer => {
                "CREATE PROCEDURE ${1:schema_name.procedure_name}\n    @id INT\nAS\nBEGIN\n    SET NOCOUNT ON;\n\n    SELECT *\n    FROM ${2:schema_name.table_name}\n    WHERE id = @id;\nEND;"
            }
            Mysql => {
                "DELIMITER //\nCREATE PROCEDURE ${1:procedure_name}(IN p_id INT)\nBEGIN\n    SELECT *\n    FROM ${2:table_name}\n    WHERE id = p_id;\nEND //\nDELIMITER ;"
            }
            Postgres => {
                "CREATE OR REPLACE PROCEDURE ${1:schema_name.procedure_name}(p_id integer)\nLANGUAGE plpgsql\nAS $$\nBEGIN\n    UPDATE ${2:schema_name.table_name}\n    SET ${3:column_name} = ${4:value}\n    WHERE id = p_id;\nEND;\n$$;"
            }
            Oracle => {
                "CREATE OR REPLACE PROCEDURE ${1:schema_name.procedure_name} (p_id IN NUMBER) AS\nBEGIN\n    UPDATE ${2:schema_name.table_name}\n    SET ${3:column_name} = ${4:value}\n    WHERE id = p_id;\nEND;"
            }
            _ => "",
        },
    );
    add(
        "func",
        Routine,
        match dialect {
            SqlServer => {
                "CREATE FUNCTION ${1:schema_name.function_name} (@value INT)\nRETURNS INT\nAS\nBEGIN\n    RETURN @value;\nEND;"
            }
            Mysql => {
                "DELIMITER //\nCREATE FUNCTION ${1:function_name}(p_value INT)\nRETURNS INT\nDETERMINISTIC\nBEGIN\n    RETURN p_value;\nEND //\nDELIMITER ;"
            }
            Postgres => {
                "CREATE OR REPLACE FUNCTION ${1:schema_name.function_name}(p_value integer)\nRETURNS integer\nLANGUAGE plpgsql\nAS $$\nBEGIN\n    RETURN p_value;\nEND;\n$$;"
            }
            Oracle => {
                "CREATE OR REPLACE FUNCTION ${1:schema_name.function_name} (p_value IN NUMBER)\nRETURN NUMBER AS\nBEGIN\n    RETURN p_value;\nEND;"
            }
            _ => "",
        },
    );
    add(
        "trig",
        Routine,
        match dialect {
            SqlServer => {
                "CREATE TRIGGER ${2:schema_name.trigger_name}\nON ${1:schema_name.table_name}\nAFTER INSERT, UPDATE\nAS\nBEGIN\n    SET NOCOUNT ON;\n\n    ${3:-- statements}\nEND;"
            }
            Mysql => {
                "DELIMITER //\nCREATE TRIGGER ${2:trigger_name}\nBEFORE UPDATE ON ${1:table_name}\nFOR EACH ROW\nBEGIN\n    SET NEW.${3:column_name} = ${4:value};\nEND //\nDELIMITER ;"
            }
            // PROCEDURE rather than FUNCTION: servers before 11 only know that spelling.
            Postgres => {
                "CREATE OR REPLACE FUNCTION ${2:schema_name.trigger_function}()\nRETURNS trigger\nLANGUAGE plpgsql\nAS $$\nBEGIN\n    NEW.${3:column_name} := ${4:value};\n    RETURN NEW;\nEND;\n$$;\n\nCREATE TRIGGER ${5:trigger_name}\nBEFORE UPDATE ON ${1:schema_name.table_name}\nFOR EACH ROW\nEXECUTE PROCEDURE ${2:schema_name.trigger_function}();"
            }
            Oracle => {
                "CREATE OR REPLACE TRIGGER ${2:schema_name.trigger_name}\nBEFORE UPDATE ON ${1:schema_name.table_name}\nFOR EACH ROW\nBEGIN\n    :NEW.${3:column_name} := ${4:value};\nEND;"
            }
            Sqlite => {
                "CREATE TRIGGER ${2:trigger_name}\nAFTER UPDATE ON ${1:table_name}\nBEGIN\n    UPDATE ${1:table_name}\n    SET ${3:column_name} = ${4:value}\n    WHERE id = NEW.id;\nEND;"
            }
            _ => "",
        },
    );
    list
}

const DOCUMENTS: &[Snippet] = {
    use SnippetGroup::*;
    &[
        snippet(
            "find",
            Query,
            "{\n  \"find\": \"${1:collection}\",\n  \"filter\": {},\n  \"sort\": { \"_id\": -1 },\n  \"limit\": 10\n}",
        ),
        snippet(
            "aggregate",
            Query,
            "{\n  \"aggregate\": \"${1:collection}\",\n  \"pipeline\": [\n    { \"$group\": { \"_id\": \"$${2:field}\", \"total\": { \"$sum\": 1 } } },\n    { \"$sort\": { \"total\": -1 } }\n  ],\n  \"cursor\": {}\n}",
        ),
        snippet(
            "count",
            Query,
            "{\n  \"count\": \"${1:collection}\",\n  \"query\": {}\n}",
        ),
        snippet(
            "distinct",
            Query,
            "{\n  \"distinct\": \"${1:collection}\",\n  \"key\": \"${2:field}\"\n}",
        ),
        snippet(
            "insert",
            Change,
            "{\n  \"insert\": \"${1:collection}\",\n  \"documents\": [\n    { \"${2:field}\": \"${3:value}\" }\n  ]\n}",
        ),
        snippet(
            "update",
            Change,
            "{\n  \"update\": \"${1:collection}\",\n  \"updates\": [\n    {\n      \"q\": { \"${2:field}\": \"${3:value}\" },\n      \"u\": { \"$set\": { \"${4:field}\": \"${5:value}\" } }\n    }\n  ]\n}",
        ),
        snippet(
            "delete",
            Change,
            "{\n  \"delete\": \"${1:collection}\",\n  \"deletes\": [\n    { \"q\": { \"${2:field}\": \"${3:value}\" }, \"limit\": 1 }\n  ]\n}",
        ),
    ]
};

const KEY_VALUE: &[Snippet] = {
    use SnippetGroup::*;
    &[
        snippet("SCAN", Query, "SCAN 0 MATCH ${1:prefix:*} COUNT 100"),
        snippet("GET", Query, "GET ${1:key}"),
        snippet("HGETALL", Query, "HGETALL ${1:key}"),
        snippet("LRANGE", Query, "LRANGE ${1:key} 0 -1"),
        snippet("SMEMBERS", Query, "SMEMBERS ${1:key}"),
        snippet("ZRANGE", Query, "ZRANGE ${1:key} 0 -1 WITHSCORES"),
        snippet("TTL", Query, "TTL ${1:key}"),
        snippet("SET", Change, "SET ${1:key} ${2:value}"),
        snippet("HSET", Change, "HSET ${1:key} ${2:field} ${3:value}"),
        snippet("EXPIRE", Change, "EXPIRE ${1:key} 3600"),
    ]
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        sql_completion::{CompletionCatalog, CompletionScope},
        sql_diagnostics,
    };

    const DIALECTS: [DriverDialect; 8] = [
        DriverDialect::Mysql,
        DriverDialect::SqlServer,
        DriverDialect::Sqlite,
        DriverDialect::Postgres,
        DriverDialect::Oracle,
        DriverDialect::ClickHouse,
        DriverDialect::Db2,
        DriverDialect::Generic,
    ];

    fn languages() -> impl Iterator<Item = SnippetLanguage> {
        DIALECTS
            .into_iter()
            .map(SnippetLanguage::Sql)
            .chain([SnippetLanguage::Documents, SnippetLanguage::KeyValue])
    }

    fn get(language: SnippetLanguage, trigger: &str) -> Snippet {
        snippets(language)
            .into_iter()
            .find(|snippet| snippet.trigger == trigger)
            .unwrap()
    }

    #[test]
    fn every_snippet_expands_without_marks_and_selects_its_first_part() {
        for language in languages() {
            let mut seen = std::collections::HashSet::new();
            for snippet in snippets(language) {
                assert!(seen.insert(snippet.trigger), "{language:?} {snippet:?}");
                let expansion = snippet.expand(language, "");
                assert!(!expansion.text.contains("${"), "{}", expansion.text);
                assert!(!expansion.selection.is_empty(), "{}", expansion.text);
                assert!(snippet.template.contains(&format!(
                    "{}}}",
                    &expansion.text[expansion.selection.clone()]
                )));
            }
        }
    }

    /// Engine syntax `sqlparser` does not model; the engines' own manuals are the reference.
    fn unmodeled(dialect: DriverDialect, trigger: &str) -> bool {
        matches!(
            (dialect, trigger),
            // Client-side DELIMITER, TRY/CATCH, parameters without parentheses, PL/SQL blocks.
            (DriverDialect::Mysql, "proc" | "func" | "trig")
                | (DriverDialect::SqlServer, "tran" | "proc")
                | (DriverDialect::Postgres, "proc")
                | (DriverDialect::Oracle, "tran" | "proc" | "func" | "trig" | "expl" | "acol")
                // Mutations are written as ALTER TABLE.
                | (DriverDialect::ClickHouse, "upd" | "del")
        )
    }

    #[test]
    fn sql_snippets_parse_in_their_dialect() {
        let mut failures = Vec::new();
        for dialect in DIALECTS {
            for snippet in sql_snippets(dialect) {
                let text = snippet.expand(SnippetLanguage::Sql(dialect), "").text;
                let text = if snippet.is_statement() {
                    text
                } else {
                    format!("SELECT {text} FROM t")
                };
                let parsed = sqlparser::parser::Parser::parse_sql(
                    crate::sql::sqlparser_dialect(dialect).as_ref(),
                    &text,
                );
                if parsed.is_ok() == unmodeled(dialect, snippet.trigger) {
                    failures.push(format!("{dialect:?} {}: {parsed:?}", snippet.trigger));
                }
                let found = sql_diagnostics::diagnose(
                    &text,
                    dialect,
                    &CompletionCatalog::default(),
                    &CompletionScope::default(),
                    0,
                );
                assert!(found.is_empty(), "{dialect:?} {text}: {found:?}");
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn document_snippets_are_json_commands() {
        for snippet in DOCUMENTS {
            let text = snippet.expand(SnippetLanguage::Documents, "").text;
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value[snippet.trigger], "collection");
        }
    }

    #[test]
    fn changes_always_carry_a_condition() {
        for dialect in DIALECTS {
            for trigger in ["upd", "del"] {
                let language = SnippetLanguage::Sql(dialect);
                assert!(
                    get(language, trigger)
                        .expand(language, "")
                        .text
                        .contains("WHERE ")
                );
            }
        }
    }

    #[test]
    fn templates_follow_the_engine() {
        let text = |dialect, trigger| {
            let language = SnippetLanguage::Sql(dialect);
            get(language, trigger).expand(language, "").text
        };
        assert_eq!(
            text(DriverDialect::SqlServer, "sel"),
            "SELECT TOP (10) *\nFROM schema_name.table_name;"
        );
        assert_eq!(
            text(DriverDialect::Mysql, "sel"),
            "SELECT *\nFROM table_name\nLIMIT 10;"
        );
        assert_eq!(
            text(DriverDialect::Postgres, "func").matches("$$").count(),
            2
        );
    }

    #[test]
    fn labels_exist_in_every_language() {
        for locale in ["en", "zh-CN", "zh-TW", "ja", "ko", "ru"] {
            let mut keys: Vec<String> = DIALECTS
                .into_iter()
                .flat_map(sql_snippets)
                .map(|snippet| format!("snippet.{}", snippet.trigger))
                .collect();
            keys.extend(
                [
                    SnippetGroup::Query,
                    SnippetGroup::Change,
                    SnippetGroup::Structure,
                    SnippetGroup::Routine,
                ]
                .map(|group| group.label_key().to_string()),
            );
            for key in keys {
                // A missing key falls back to its own name, prefixed by the locale.
                let label = t!(&key, locale = locale);
                assert!(!label.contains("snippet."), "{locale} {key}");
                assert!(
                    locale == "en" || key == "snippet.tran" || label != t!(&key, locale = "en"),
                    "{locale} {key} is not translated"
                );
            }
        }
    }

    #[test]
    fn insertion_replaces_the_selection_and_keeps_the_indentation() {
        let language = SnippetLanguage::Sql(DriverDialect::Mysql);
        let text = "-- año 😀\n  XX";
        let start = text.find("XX").unwrap();
        let edit = get(language, "sel").insertion(language, text, start..start + 2);
        assert_eq!(edit.range, start..start + 2);
        assert_eq!(edit.text, "SELECT *\n  FROM table_name\n  LIMIT 10;");
        let result = format!("{}{}", &text[..start], edit.text);
        assert_eq!(&result[edit.selection], "table_name");
    }

    #[test]
    fn an_accepted_completion_is_recognised_and_other_edits_are_not() {
        let dialect = DriverDialect::SqlServer;
        let language = SnippetLanguage::Sql(dialect);
        let text = get(language, "sel").expand(language, "  ").text;
        let (old, new) = (
            "SELECT 1;\n  se\n-- fin".to_string(),
            format!("SELECT 1;\n  {text}\n-- fin"),
        );
        let caret = new.len() - "\n-- fin".len();
        let range = accepted(&old, &new, caret, dialect).unwrap();
        assert_eq!(&new[range], "schema_name.table_name");
        // A paste, and ordinary typing.
        assert_eq!(
            accepted("SELECT 1;\n  \n-- fin", &new, caret, dialect),
            None
        );
        assert_eq!(accepted("sel", "sele", 4, dialect), None);
    }
}
