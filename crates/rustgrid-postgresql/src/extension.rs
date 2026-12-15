//! PostgreSQL extension catalog access and extension DDL generation.
//!
//! Extensions are database-scoped: `pg_extension` records the installed ones in the current
//! database, while `pg_available_extensions` lists the control files the server can install.

use std::collections::HashMap;

use futures_util::TryStreamExt;
use rustgrid_core::{ExtensionChange, ExtensionInfo, ExtensionVersionInfo, Result};
use sqlx::{AssertSqlSafe, Row};

use crate::connection::{PostgresConnection, map_query_error};
use crate::helpers::{quote_identifier, quote_literal, split_statements};

/// List the installed and installable extensions of `database`.
pub(crate) async fn list_extensions(
    connection: &PostgresConnection,
    database: &str,
) -> Result<Vec<ExtensionInfo>> {
    let pool = connection.pool_for(database).await?;

    let rows = sqlx::query(
        "SELECT COALESCE(a.name, e.extname)::text, \
                e.extversion::text, \
                COALESCE(a.default_version, e.extversion, '')::text, \
                n.nspname::text, \
                e.extrelocatable, \
                COALESCE(obj_description(e.oid, 'pg_extension'), a.comment, '')::text, \
                CASE WHEN e.extowner IS NULL THEN '' \
                     ELSE pg_get_userbyid(e.extowner)::text END \
         FROM pg_available_extensions a \
         FULL OUTER JOIN pg_extension e ON e.extname = a.name \
         LEFT JOIN pg_namespace n ON n.oid = e.extnamespace \
         ORDER BY e.extname IS NULL, COALESCE(a.name, e.extname)",
    )
    .fetch_all(&pool)
    .await
    .map_err(map_query_error)?;

    let mut extensions = Vec::with_capacity(rows.len());
    for row in rows {
        let name: String = row.try_get(0).map_err(map_query_error)?;
        let installed_version: Option<String> = row.try_get(1).map_err(map_query_error)?;
        let default_version: String = row.try_get(2).map_err(map_query_error)?;
        let schema: Option<String> = row.try_get(3).map_err(map_query_error)?;
        let relocatable: Option<bool> = row.try_get(4).map_err(map_query_error)?;
        let comment: String = row.try_get(5).map_err(map_query_error)?;
        let owner: String = row.try_get(6).map_err(map_query_error)?;
        extensions.push(ExtensionInfo {
            name,
            installed_version,
            default_version,
            schema,
            comment,
            owner,
            relocatable: relocatable.unwrap_or(false),
            requires: Vec::new(),
            versions: Vec::new(),
            update_versions: Vec::new(),
        });
    }

    let version_rows = sqlx::query(
        "SELECT name::text, version::text, relocatable, \
                NULLIF(\"schema\"::text, ''), \
                COALESCE(requires::text[], '{}'::text[]), \
                superuser \
         FROM pg_available_extension_versions \
         ORDER BY name, version",
    )
    .fetch_all(&pool)
    .await
    .map_err(map_query_error)?;

    let mut versions: HashMap<String, Vec<ExtensionVersionInfo>> = HashMap::new();
    for row in version_rows {
        let name: String = row.try_get(0).map_err(map_query_error)?;
        let version: String = row.try_get(1).map_err(map_query_error)?;
        let relocatable: bool = row.try_get(2).map_err(map_query_error)?;
        let schema: Option<String> = row.try_get(3).map_err(map_query_error)?;
        let requires: Vec<String> = row.try_get(4).map_err(map_query_error)?;
        let superuser: bool = row.try_get(5).map_err(map_query_error)?;
        versions
            .entry(name)
            .or_default()
            .push(ExtensionVersionInfo {
                version,
                relocatable,
                schema,
                requires,
                superuser,
            });
    }

    // Only the installed extensions have update paths. `pg_extension_update_paths` returns rows
    // with a NULL path for directions that are not possible (for example a downgrade), so those
    // are filtered out and the UI only offers real targets.
    let update_rows = sqlx::query(
        "SELECT e.extname::text, p.target::text \
         FROM pg_extension e \
         CROSS JOIN LATERAL pg_extension_update_paths(e.extname) p \
         WHERE p.source = e.extversion \
           AND p.target <> e.extversion \
           AND COALESCE(p.path::text, '') <> '' \
         ORDER BY e.extname, p.target",
    )
    .fetch_all(&pool)
    .await
    .map_err(map_query_error)?;

    let mut updates: HashMap<String, Vec<String>> = HashMap::new();
    for row in update_rows {
        let name: String = row.try_get(0).map_err(map_query_error)?;
        let target: String = row.try_get(1).map_err(map_query_error)?;
        updates.entry(name).or_default().push(target);
    }

    for extension in &mut extensions {
        extension.versions = versions.remove(&extension.name).unwrap_or_default();
        extension.update_versions = updates.remove(&extension.name).unwrap_or_default();
        let active = extension.active_version_info().cloned();
        if !extension.is_installed() {
            extension.relocatable = active.as_ref().is_some_and(|info| info.relocatable);
        }
        extension.requires = active.map(|info| info.requires).unwrap_or_default();
    }

    Ok(extensions)
}

/// Apply one extension change in a transaction. The preview and the executed statements come from
/// [`extension_sql`], so they cannot diverge.
pub(crate) async fn apply_extension(
    connection: &PostgresConnection,
    database: &str,
    change: &ExtensionChange,
) -> Result<()> {
    let sql = extension_sql(change, connection.catalog_features().extension_cascade);
    let pool = connection.pool_for(database).await?;
    let mut transaction = pool.begin().await.map_err(map_query_error)?;
    for statement in split_statements(&sql) {
        let statement = statement.trim();
        if statement.is_empty() {
            continue;
        }
        let mut stream =
            sqlx::raw_sql(AssertSqlSafe(statement.to_string())).fetch_many(&mut *transaction);
        while stream.try_next().await.map_err(map_query_error)?.is_some() {}
    }
    transaction.commit().await.map_err(map_query_error)?;
    Ok(())
}

/// The SQL script for an extension change, shown in the preview and executed by
/// [`apply_extension`].
pub(crate) fn extension_sql(change: &ExtensionChange, cascade_supported: bool) -> String {
    match change {
        ExtensionChange::Install {
            name,
            schema,
            version,
            cascade,
            comment,
        } => {
            let mut sql = format!("CREATE EXTENSION {}", quote_identifier(name));
            if let Some(schema) = non_empty(schema.as_deref()) {
                sql.push_str(" WITH SCHEMA ");
                sql.push_str(&quote_identifier(schema));
            }
            if let Some(version) = non_empty(version.as_deref()) {
                sql.push_str(" VERSION ");
                sql.push_str(&quote_literal(version));
            }
            // PostgreSQL 9.3-9.5 has no CASCADE clause on CREATE EXTENSION. The UI hides the
            // option there; omitting it here also keeps the generated SQL valid if called anyway.
            if *cascade && cascade_supported {
                sql.push_str(" CASCADE");
            }
            sql.push(';');
            if let Some(comment) = non_empty(comment.as_deref()) {
                sql.push('\n');
                sql.push_str(&comment_statement(name, Some(comment)));
            }
            sql
        }
        ExtensionChange::Update { name, version } => {
            let mut sql = format!("ALTER EXTENSION {}", quote_identifier(name));
            match non_empty(version.as_deref()) {
                Some(version) => {
                    sql.push_str(" UPDATE TO ");
                    sql.push_str(&quote_literal(version));
                }
                None => sql.push_str(" UPDATE"),
            }
            sql.push(';');
            sql
        }
        ExtensionChange::SetSchema { name, schema } => format!(
            "ALTER EXTENSION {} SET SCHEMA {};",
            quote_identifier(name),
            quote_identifier(schema)
        ),
        ExtensionChange::Comment { name, comment } => comment_statement(name, comment.as_deref()),
        ExtensionChange::Drop { name, cascade } => format!(
            "DROP EXTENSION {}{};",
            quote_identifier(name),
            if *cascade { " CASCADE" } else { "" }
        ),
    }
}

fn comment_statement(name: &str, comment: Option<&str>) -> String {
    match non_empty(comment) {
        Some(comment) => format!(
            "COMMENT ON EXTENSION {} IS {};",
            quote_identifier(name),
            quote_literal(comment)
        ),
        None => format!("COMMENT ON EXTENSION {} IS NULL;", quote_identifier(name)),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_sql_quotes_names_versions_and_schema() {
        let sql = extension_sql(
            &ExtensionChange::Install {
                name: "uuid-ossp".to_string(),
                schema: Some("public".to_string()),
                version: Some("1.1".to_string()),
                cascade: true,
                comment: Some("O'Brien's UUIDs".to_string()),
            },
            true,
        );
        assert_eq!(
            sql,
            "CREATE EXTENSION \"uuid-ossp\" WITH SCHEMA \"public\" VERSION '1.1' CASCADE;\n\
             COMMENT ON EXTENSION \"uuid-ossp\" IS 'O''Brien''s UUIDs';"
        );
    }

    #[test]
    fn install_sql_omits_absent_options() {
        let sql = extension_sql(
            &ExtensionChange::Install {
                name: "hstore".to_string(),
                schema: None,
                version: None,
                cascade: false,
                comment: None,
            },
            true,
        );
        assert_eq!(sql, "CREATE EXTENSION \"hstore\";");
    }

    #[test]
    fn update_sql_targets_a_version_or_the_default() {
        assert_eq!(
            extension_sql(
                &ExtensionChange::Update {
                    name: "intarray".to_string(),
                    version: Some("1.5".to_string()),
                },
                true
            ),
            "ALTER EXTENSION \"intarray\" UPDATE TO '1.5';"
        );
        assert_eq!(
            extension_sql(
                &ExtensionChange::Update {
                    name: "intarray".to_string(),
                    version: None,
                },
                true
            ),
            "ALTER EXTENSION \"intarray\" UPDATE;"
        );
    }

    #[test]
    fn set_schema_and_comment_quote_identifiers_and_literals() {
        assert_eq!(
            extension_sql(
                &ExtensionChange::SetSchema {
                    name: "we\"ird".to_string(),
                    schema: "ext_demo".to_string(),
                },
                true
            ),
            "ALTER EXTENSION \"we\"\"ird\" SET SCHEMA \"ext_demo\";"
        );
        assert_eq!(
            extension_sql(
                &ExtensionChange::Comment {
                    name: "hstore".to_string(),
                    comment: Some("key/value store".to_string()),
                },
                true
            ),
            "COMMENT ON EXTENSION \"hstore\" IS 'key/value store';"
        );
        assert_eq!(
            extension_sql(
                &ExtensionChange::Comment {
                    name: "hstore".to_string(),
                    comment: Some("  ".to_string()),
                },
                true
            ),
            "COMMENT ON EXTENSION \"hstore\" IS NULL;"
        );
    }

    #[test]
    fn drop_sql_has_an_optional_cascade() {
        assert_eq!(
            extension_sql(
                &ExtensionChange::Drop {
                    name: "hstore".to_string(),
                    cascade: false,
                },
                true
            ),
            "DROP EXTENSION \"hstore\";"
        );
        assert_eq!(
            extension_sql(
                &ExtensionChange::Drop {
                    name: "hstore".to_string(),
                    cascade: true,
                },
                true
            ),
            "DROP EXTENSION \"hstore\" CASCADE;"
        );
    }

    #[test]
    fn install_sql_omits_cascade_before_postgresql_9_6() {
        let sql = extension_sql(
            &ExtensionChange::Install {
                name: "earthdistance".to_string(),
                schema: None,
                version: None,
                cascade: true,
                comment: None,
            },
            false,
        );
        assert_eq!(sql, "CREATE EXTENSION \"earthdistance\";");
    }
}
