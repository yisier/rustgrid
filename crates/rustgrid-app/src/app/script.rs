//! "Script As": generate common SQL statements (`SELECT` / `INSERT` / `UPDATE` / `DELETE`) for a
//! table and open them in a new query tab. The column metadata is read through
//! [`Connection::columns`], and the statement itself is built by [`rustgrid_core::table_script`]
//! with the engine's own identifier quoting, so no engine-specific SQL lives here.

use super::*;

impl AppView {
    /// The 编写脚本为 menu entries on a table/view: load its columns and open a query tab
    /// pre-filled with the chosen statement.
    pub(super) fn open_table_script(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: String,
        kind: TableScript,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        let Some(connection) = self.connection_arc(connection_index) else {
            self.error_dialog = Some(t!("sqlfile.not_connected").to_string());
            cx.notify();
            return;
        };
        let dialect = self.driver_dialect(connection_index);
        let schema_qualified = self.driver_supports(connection_index, DriverCapability::Schemas);
        let split_schema = schema_qualified
            || (name.contains('.')
                && matches!(
                    dialect,
                    DriverDialect::SqlServer | DriverDialect::Postgres | DriverDialect::Oracle
                ));
        let qualified = super::dump::quote_object_name(dialect, schema_qualified, &name);
        let schema = split_schema
            .then(|| sidebar::split_schema(&name).map(|(schema, _)| schema))
            .flatten();
        let runtime = self.runtime.clone();
        let call_database = database.clone();
        let table = name.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.columns(&call_database, &table).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |app, cx| match result {
                Ok(columns) => {
                    let sql = rustgrid_core::table_script(kind, &qualified, &columns, dialect);
                    app.open_query_with_sql(connection_index, Some(database), schema, sql, cx);
                }
                Err(error) => {
                    app.error_dialog = Some(super::widgets::error_text(&error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Open a new query tab on `connection_index`/`database`/`schema`, pre-filled with `sql`.
    /// The generated text is the tab's baseline, so closing an untouched tab needs no prompt
    /// while any edit marks it dirty as usual.
    pub(super) fn open_query_with_sql(
        &mut self,
        connection_index: usize,
        database: Option<String>,
        schema: Option<String>,
        sql: String,
        cx: &mut Context<'_, Self>,
    ) {
        let id = self.next_query_id;
        self.next_query_id += 1;
        let mut tab = QueryTab::new(id);
        tab.connection_index = Some(connection_index);
        tab.database = database;
        tab.schema = schema;
        tab.baseline = sql.clone();
        tab.sql = sql;
        self.queries.push(tab);
        self.active_query = Some(self.queries.len() - 1);
        self.active_grid = None;
        self.active_design = None;
        self.clear_object_search_unless_kept(cx);
        self.query_focus_pending = true;
        self.main_tab = MainTab::Queries;
        cx.notify();
    }
}
