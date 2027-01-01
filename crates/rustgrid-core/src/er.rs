//! Entity-relationship metadata for the ER diagram.
//!
//! A driver answers [`Connection::er_model`](crate::Connection::er_model) with an [`ErModel`]:
//! the raw catalog facts of one database (or one schema of a schema-qualified engine) — tables,
//! their columns, unique keys and foreign keys. Engines read it with a handful of batched catalog
//! queries; [`collect_from_table_schemas`] is the engine-agnostic fallback that walks
//! [`Connection::table_schema`](crate::Connection::table_schema) table by table.
//!
//! [`ErGraph::build`] turns the model into the graph the diagram draws: every foreign key resolved
//! to the two tables it joins, with the multiplicity of each end derived from the keys
//! (crow's-foot notation: a unique foreign key is one-to-one, a nullable one makes the parent end
//! optional). Nothing here knows about an engine, SQL or the UI.

use std::collections::HashMap;

use crate::driver::Connection;
use crate::error::Result;
use crate::model::{ObjectKind, TableSchema};
use crate::sync::column_type_text;

/// One column of an [`ErTable`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErColumn {
    pub name: String,
    /// The type as the diagram shows it, e.g. `varchar(255)` or `bigint unsigned`.
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    /// Whether the column takes part in one of the table's foreign keys. Drivers leave it `false`;
    /// [`ErGraph::build`] sets it from the model's foreign keys.
    pub foreign_key: bool,
    pub comment: String,
}

impl ErColumn {
    pub fn new(name: impl Into<String>, data_type: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            ..Self::default()
        }
    }
}

/// One table of an [`ErModel`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErTable {
    /// The table's schema on schema-qualified engines; empty elsewhere.
    pub schema: String,
    /// The bare table name (never schema-qualified).
    pub name: String,
    pub comment: String,
    /// Columns in ordinal order.
    pub columns: Vec<ErColumn>,
    /// The column sets of the table's unique constraints and unique indexes (not the primary
    /// key, which the columns' [`ErColumn::primary_key`] flags describe).
    pub unique_keys: Vec<Vec<String>>,
}

impl ErTable {
    pub fn new(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: schema.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// `schema.name`, or the bare name when the table has no schema.
    pub fn qualified_name(&self) -> String {
        if self.schema.is_empty() {
            self.name.clone()
        } else {
            format!("{}.{}", self.schema, self.name)
        }
    }

    pub fn column(&self, name: &str) -> Option<&ErColumn> {
        self.columns
            .iter()
            .find(|column| column.name == name)
            .or_else(|| {
                self.columns
                    .iter()
                    .find(|column| column.name.eq_ignore_ascii_case(name))
            })
    }

    /// The primary key's columns, in ordinal order.
    pub fn primary_key(&self) -> Vec<&str> {
        self.columns
            .iter()
            .filter(|column| column.primary_key)
            .map(|column| column.name.as_str())
            .collect()
    }

    /// Whether `columns` (in any order) are exactly the primary key or one of the unique keys, so
    /// at most one row can carry each combination of their values.
    pub fn is_unique_set(&self, columns: &[String]) -> bool {
        if columns.is_empty() {
            return false;
        }
        let same_set = |key: &[&str]| {
            key.len() == columns.len()
                && columns
                    .iter()
                    .all(|column| key.iter().any(|k| k.eq_ignore_ascii_case(column)))
        };
        let primary = self.primary_key();
        if !primary.is_empty() && same_set(&primary) {
            return true;
        }
        self.unique_keys.iter().any(|key| {
            let key: Vec<&str> = key.iter().map(String::as_str).collect();
            same_set(&key)
        })
    }
}

/// One foreign key of an [`ErModel`], as the catalog reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErForeignKey {
    pub name: String,
    /// The referencing (child) table's schema; empty on engines without schemas.
    pub schema: String,
    /// The referencing (child) table.
    pub table: String,
    pub columns: Vec<String>,
    /// The referenced (parent) table's schema. Empty means the engine has no schema layer or the
    /// parent is in the child's schema.
    pub referenced_schema: String,
    pub referenced_table: String,
    pub referenced_columns: Vec<String>,
    /// `CASCADE`, `SET NULL`, `RESTRICT`, `NO ACTION`, ...; empty when unspecified.
    pub on_delete: String,
    pub on_update: String,
}

/// The raw entity-relationship facts of one database or schema.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErModel {
    pub tables: Vec<ErTable>,
    pub foreign_keys: Vec<ErForeignKey>,
}

/// How many rows one end of a relationship may have, in crow's-foot terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Multiplicity {
    /// `|o` — zero or one row.
    ZeroOrOne,
    /// `||` — exactly one row.
    ExactlyOne,
    /// `o<` — any number of rows.
    ZeroOrMany,
}

impl Multiplicity {
    /// The end's upper bound is one.
    pub fn is_single(self) -> bool {
        !matches!(self, Multiplicity::ZeroOrMany)
    }

    /// The end's lower bound is zero.
    pub fn is_optional(self) -> bool {
        !matches!(self, Multiplicity::ExactlyOne)
    }
}

/// The cardinality of a relationship, as a diagram label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cardinality {
    OneToOne,
    OneToMany,
}

impl Cardinality {
    /// `1:1` or `1:N`.
    pub fn label(self) -> &'static str {
        match self {
            Cardinality::OneToOne => "1:1",
            Cardinality::OneToMany => "1:N",
        }
    }
}

/// A foreign key resolved to the two tables it joins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErRelation {
    pub name: String,
    /// Index of the referencing table in [`ErGraph::tables`].
    pub child: usize,
    /// Index of the referenced table in [`ErGraph::tables`].
    pub parent: usize,
    pub child_columns: Vec<String>,
    pub parent_columns: Vec<String>,
    /// How many child rows may reference one parent row.
    pub child_end: Multiplicity,
    /// How many parent rows one child row references (one, or none when a key column is NULL).
    pub parent_end: Multiplicity,
    /// Every foreign-key column is also a primary-key column of the child (drawn solid; a
    /// non-identifying relationship is drawn dashed, as Navicat and DBeaver do).
    pub identifying: bool,
    pub on_delete: String,
    pub on_update: String,
    /// Suggested by column names ([`crate::er_infer`]) rather than declared by a foreign key.
    pub inferred: bool,
}

impl ErRelation {
    pub fn cardinality(&self) -> Cardinality {
        if self.child_end.is_single() {
            Cardinality::OneToOne
        } else {
            Cardinality::OneToMany
        }
    }

    pub fn is_self_reference(&self) -> bool {
        self.child == self.parent
    }

    /// Whether the relation touches table `index` on either end.
    pub fn touches(&self, index: usize) -> bool {
        self.child == index || self.parent == index
    }
}

/// The diagram's graph: tables plus the foreign keys resolved between them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ErGraph {
    pub tables: Vec<ErTable>,
    pub relations: Vec<ErRelation>,
    /// Foreign keys whose referenced table is not part of the model (another schema or database,
    /// or a table the account cannot see). They mark their columns but draw no line.
    pub unresolved: Vec<ErForeignKey>,
}

/// Looks tables up by name the way catalogs report references: exact first, then
/// case-insensitive, and for a reference without a schema, by bare name (preferring the child's
/// own schema, then any single match).
struct TableIndex {
    exact: HashMap<(String, String), usize>,
    folded: HashMap<(String, String), Vec<usize>>,
    by_name: HashMap<String, Vec<usize>>,
}

impl TableIndex {
    fn new(tables: &[ErTable]) -> Self {
        let mut exact = HashMap::with_capacity(tables.len());
        let mut folded: HashMap<(String, String), Vec<usize>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, table) in tables.iter().enumerate() {
            exact
                .entry((table.schema.clone(), table.name.clone()))
                .or_insert(index);
            folded
                .entry((table.schema.to_lowercase(), table.name.to_lowercase()))
                .or_default()
                .push(index);
            by_name
                .entry(table.name.to_lowercase())
                .or_default()
                .push(index);
        }
        Self {
            exact,
            folded,
            by_name,
        }
    }

    fn find(&self, schema: &str, name: &str) -> Option<usize> {
        if let Some(&index) = self.exact.get(&(schema.to_string(), name.to_string())) {
            return Some(index);
        }
        match self
            .folded
            .get(&(schema.to_lowercase(), name.to_lowercase()))
            .map(Vec::as_slice)
        {
            Some([index]) => Some(*index),
            _ => None,
        }
    }

    fn resolve(
        &self,
        tables: &[ErTable],
        child_schema: &str,
        schema: &str,
        name: &str,
    ) -> Option<usize> {
        if !schema.is_empty() {
            return self.find(schema, name);
        }
        if let Some(index) = self.find(child_schema, name) {
            return Some(index);
        }
        let candidates = self.by_name.get(&name.to_lowercase())?;
        if let Some(&index) = candidates.iter().find(|&&index| tables[index].name == name)
            && candidates
                .iter()
                .filter(|&&other| tables[other].name == name)
                .count()
                == 1
        {
            return Some(index);
        }
        match candidates.as_slice() {
            [index] => Some(*index),
            _ => None,
        }
    }
}

impl ErGraph {
    /// Resolve the model's foreign keys into relations and flag the foreign-key columns.
    ///
    /// Runs in `O(tables + columns + foreign keys)`; tables keep the model's order, relations
    /// the order of the foreign keys.
    pub fn build(model: ErModel) -> Self {
        let ErModel {
            mut tables,
            foreign_keys,
        } = model;
        let index = TableIndex::new(&tables);
        let mut relations = Vec::with_capacity(foreign_keys.len());
        let mut unresolved = Vec::new();
        for key in foreign_keys {
            let Some(child) = index.find(&key.schema, &key.table) else {
                unresolved.push(key);
                continue;
            };
            let columns = &mut tables[child].columns;
            for column in &key.columns {
                let position = columns.iter().position(|c| c.name == *column).or_else(|| {
                    columns
                        .iter()
                        .position(|c| c.name.eq_ignore_ascii_case(column))
                });
                if let Some(position) = position {
                    columns[position].foreign_key = true;
                }
            }
            let child_schema = tables[child].schema.clone();
            let Some(parent) = index.resolve(
                &tables,
                &child_schema,
                &key.referenced_schema,
                &key.referenced_table,
            ) else {
                unresolved.push(key);
                continue;
            };
            let child_table = &tables[child];
            let nullable = key.columns.iter().any(|column| {
                child_table
                    .column(column)
                    .map(|column| column.nullable)
                    .unwrap_or(true)
            });
            let child_end = if child_table.is_unique_set(&key.columns) {
                Multiplicity::ZeroOrOne
            } else {
                Multiplicity::ZeroOrMany
            };
            let parent_end = if nullable {
                Multiplicity::ZeroOrOne
            } else {
                Multiplicity::ExactlyOne
            };
            let identifying = !key.columns.is_empty()
                && key.columns.iter().all(|column| {
                    child_table
                        .column(column)
                        .is_some_and(|column| column.primary_key)
                });
            relations.push(ErRelation {
                name: key.name,
                child,
                parent,
                child_columns: key.columns,
                parent_columns: key.referenced_columns,
                child_end,
                parent_end,
                identifying,
                on_delete: key.on_delete,
                on_update: key.on_update,
                inferred: false,
            });
        }
        Self {
            tables,
            relations,
            unresolved,
        }
    }

    /// The index of the table `schema.name` (case-insensitive fallback, like references).
    pub fn table_index(&self, schema: &str, name: &str) -> Option<usize> {
        self.tables
            .iter()
            .position(|table| table.schema == schema && table.name == name)
            .or_else(|| {
                let matches: Vec<usize> = self
                    .tables
                    .iter()
                    .enumerate()
                    .filter(|(_, table)| {
                        table.schema.eq_ignore_ascii_case(schema)
                            && table.name.eq_ignore_ascii_case(name)
                    })
                    .map(|(index, _)| index)
                    .collect();
                (matches.len() == 1).then(|| matches[0])
            })
    }

    /// The tables adjacent to each table (both directions, self-references left out, each
    /// neighbour listed once), indexed like [`Self::tables`].
    pub fn adjacency(&self) -> Vec<Vec<usize>> {
        let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); self.tables.len()];
        for relation in &self.relations {
            if relation.is_self_reference() {
                continue;
            }
            let (a, b) = (relation.child, relation.parent);
            if !adjacency[a].contains(&b) {
                adjacency[a].push(b);
            }
            if !adjacency[b].contains(&a) {
                adjacency[b].push(a);
            }
        }
        adjacency
    }

    /// The tables within `depth` relationship hops of any table in `seeds` (the seeds included),
    /// as a keep-mask indexed like [`Self::tables`]. Out-of-range seeds are ignored.
    pub fn neighbourhood(&self, seeds: &[usize], depth: usize) -> Vec<bool> {
        let adjacency = self.adjacency();
        let mut keep = vec![false; self.tables.len()];
        let mut frontier: Vec<usize> = Vec::new();
        for &seed in seeds {
            if seed < keep.len() && !keep[seed] {
                keep[seed] = true;
                frontier.push(seed);
            }
        }
        for _ in 0..depth {
            let mut next = Vec::new();
            for table in frontier {
                for &neighbour in &adjacency[table] {
                    if !keep[neighbour] {
                        keep[neighbour] = true;
                        next.push(neighbour);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
        keep
    }

    /// The graph restricted to the tables whose `keep` entry is `true` (missing entries count as
    /// `false`). Relations with an end outside the subset are dropped and the rest re-indexed;
    /// the returned map gives each kept table's index in `self`.
    pub fn subset(&self, keep: &[bool]) -> (ErGraph, Vec<usize>) {
        let mut remap = vec![usize::MAX; self.tables.len()];
        let mut original = Vec::new();
        let mut tables = Vec::new();
        for (index, table) in self.tables.iter().enumerate() {
            if keep.get(index).copied().unwrap_or(false) {
                remap[index] = tables.len();
                original.push(index);
                tables.push(table.clone());
            }
        }
        let relations = self
            .relations
            .iter()
            .filter(|relation| {
                remap[relation.child] != usize::MAX && remap[relation.parent] != usize::MAX
            })
            .map(|relation| ErRelation {
                child: remap[relation.child],
                parent: remap[relation.parent],
                ..relation.clone()
            })
            .collect();
        (
            ErGraph {
                tables,
                relations,
                unresolved: Vec::new(),
            },
            original,
        )
    }
}

/// One column row of a batched catalog query (see [`ErModel::from_catalog`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CatalogColumn {
    pub schema: String,
    pub table: String,
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub comment: String,
}

/// What a key constraint is, for [`CatalogKeyColumn`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogKeyKind {
    Primary,
    Unique,
    Foreign {
        referenced_schema: String,
        referenced_table: String,
        referenced_column: String,
        on_delete: String,
        on_update: String,
    },
}

/// One column of one key constraint, as a batched catalog query returns it: one row per
/// (constraint, column), with the column's position inside the constraint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogKeyColumn {
    pub schema: String,
    pub table: String,
    pub constraint: String,
    pub kind: CatalogKeyKind,
    pub column: String,
    /// 1-based (or any ascending) position of the column inside the constraint.
    pub position: i64,
}

impl ErModel {
    /// Assemble a model from the flat rows of batched catalog queries, the shape every driver's
    /// `information_schema`/system-catalog reads produce:
    ///
    /// * `tables` — `(schema, table, comment)` in display order; only these tables are kept, so
    ///   column or key rows of views or other objects are ignored;
    /// * `columns` — in ordinal order within each table;
    /// * `keys` — one row per constraint column, in any order.
    pub fn from_catalog(
        tables: Vec<(String, String, String)>,
        columns: Vec<CatalogColumn>,
        keys: Vec<CatalogKeyColumn>,
    ) -> ErModel {
        let mut index: HashMap<(String, String), usize> = HashMap::with_capacity(tables.len());
        let mut model = ErModel {
            tables: Vec::with_capacity(tables.len()),
            foreign_keys: Vec::new(),
        };
        for (schema, name, comment) in tables {
            if index.contains_key(&(schema.clone(), name.clone())) {
                continue;
            }
            index.insert((schema.clone(), name.clone()), model.tables.len());
            let mut table = ErTable::new(schema, name);
            table.comment = comment;
            model.tables.push(table);
        }
        for column in columns {
            if let Some(&table) = index.get(&(column.schema, column.table)) {
                model.tables[table].columns.push(ErColumn {
                    name: column.name,
                    data_type: column.data_type,
                    nullable: column.nullable,
                    primary_key: false,
                    foreign_key: false,
                    comment: column.comment,
                });
            }
        }

        // Group the key rows by constraint, keeping the first-seen order of constraints so the
        // result is deterministic for a deterministic query.
        let mut groups: Vec<(usize, String, Vec<CatalogKeyColumn>)> = Vec::new();
        let mut group_of: HashMap<(usize, String), usize> = HashMap::new();
        for key in keys {
            let Some(&table) = index.get(&(key.schema.clone(), key.table.clone())) else {
                continue;
            };
            let slot = *group_of
                .entry((table, key.constraint.clone()))
                .or_insert_with(|| {
                    groups.push((table, key.constraint.clone(), Vec::new()));
                    groups.len() - 1
                });
            groups[slot].2.push(key);
        }
        for (table, constraint, mut rows) in groups {
            rows.sort_by_key(|row| row.position);
            let columns: Vec<String> = rows.iter().map(|row| row.column.clone()).collect();
            match &rows[0].kind {
                CatalogKeyKind::Primary => {
                    for column in &mut model.tables[table].columns {
                        if columns.contains(&column.name) {
                            column.primary_key = true;
                        }
                    }
                }
                CatalogKeyKind::Unique => model.tables[table].unique_keys.push(columns),
                CatalogKeyKind::Foreign {
                    referenced_schema,
                    referenced_table,
                    on_delete,
                    on_update,
                    ..
                } => {
                    let referenced_columns = rows
                        .iter()
                        .map(|row| match &row.kind {
                            CatalogKeyKind::Foreign {
                                referenced_column, ..
                            } => referenced_column.clone(),
                            _ => String::new(),
                        })
                        .collect();
                    let owner = &model.tables[table];
                    model.foreign_keys.push(ErForeignKey {
                        name: constraint,
                        schema: owner.schema.clone(),
                        table: owner.name.clone(),
                        columns,
                        referenced_schema: referenced_schema.clone(),
                        referenced_table: referenced_table.clone(),
                        referenced_columns,
                        on_delete: on_delete.clone(),
                        on_update: on_update.clone(),
                    });
                }
            }
        }
        model
    }
}

/// Convert a designer [`TableSchema`] into an [`ErTable`] + its foreign keys.
pub fn er_table_from_schema(
    schema_name: &str,
    table_name: &str,
    schema: &TableSchema,
) -> (ErTable, Vec<ErForeignKey>) {
    let mut table = ErTable::new(schema_name, table_name);
    table.comment = schema.options.comment.clone();
    table.columns = schema
        .columns
        .iter()
        .map(|column| ErColumn {
            name: column.name.clone(),
            data_type: column_type_text(column),
            nullable: column.nullable,
            primary_key: column.primary_key,
            foreign_key: false,
            comment: column.comment.clone(),
        })
        .collect();
    // Some designers report the primary key only as an index.
    if !table.columns.iter().any(|column| column.primary_key)
        && let Some(primary) = schema.indexes.iter().find(|index| index.primary)
    {
        for key in &primary.columns {
            if let Some(column) = table
                .columns
                .iter_mut()
                .find(|column| column.name.eq_ignore_ascii_case(&key.name))
            {
                column.primary_key = true;
            }
        }
    }
    table.unique_keys = schema
        .indexes
        .iter()
        .filter(|index| index.unique && !index.primary)
        .map(|index| index.columns.iter().map(|c| c.name.clone()).collect())
        .chain(schema.unique_keys.iter().map(|key| key.columns.clone()))
        .filter(|columns: &Vec<String>| !columns.is_empty())
        .collect();
    let keys = schema
        .foreign_keys
        .iter()
        .map(|key| ErForeignKey {
            name: key.name.clone(),
            schema: schema_name.to_string(),
            table: table_name.to_string(),
            columns: key.columns.clone(),
            referenced_schema: key.referenced_schema.clone(),
            referenced_table: key.referenced_table.clone(),
            referenced_columns: key.referenced_columns.clone(),
            on_delete: key.on_delete.clone(),
            on_update: key.on_update.clone(),
        })
        .collect();
    (table, keys)
}

/// Split a `list_tables` name into `(schema, bare name)` for the requested schema: schema-scoped
/// engines list `schema.table`, others the bare name.
pub fn split_listed_name<'a>(listed: &'a str, schema: Option<&str>) -> Option<(String, &'a str)> {
    match schema {
        Some(schema) if !schema.is_empty() => {
            let rest = listed.strip_prefix(schema)?.strip_prefix('.')?;
            Some((schema.to_string(), rest))
        }
        _ => Some((String::new(), listed)),
    }
}

/// The engine-agnostic way to build an [`ErModel`]: list the tables, then read each one's
/// designer schema. Correct on every engine with a table designer, but one round trip per table,
/// so drivers with a queryable catalog override [`Connection::er_model`] with batched queries.
///
/// A table whose schema fails to load (dropped meanwhile, no privilege) is kept without columns
/// rather than failing the whole diagram.
pub async fn collect_from_table_schemas<C: Connection + ?Sized>(
    connection: &C,
    database: &str,
    schema: Option<&str>,
) -> Result<ErModel> {
    let listed = connection.list_tables(database).await?;
    let mut model = ErModel::default();
    for info in listed {
        if info.kind != ObjectKind::Table {
            continue;
        }
        let Some((schema_name, bare)) = split_listed_name(&info.name, schema) else {
            continue;
        };
        match connection.table_schema(database, &info.name).await {
            Ok(table_schema) => {
                let (table, keys) = er_table_from_schema(&schema_name, bare, &table_schema);
                model.tables.push(table);
                model.foreign_keys.extend(keys);
            }
            Err(_) => model.tables.push(ErTable::new(schema_name, bare)),
        }
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ColumnDef, ForeignKeyDef, IndexColumnDef, IndexDef};

    fn column(name: &str, nullable: bool, primary_key: bool) -> ErColumn {
        ErColumn {
            name: name.into(),
            data_type: "int".into(),
            nullable,
            primary_key,
            ..ErColumn::default()
        }
    }

    fn table(name: &str, columns: Vec<ErColumn>) -> ErTable {
        ErTable {
            name: name.into(),
            columns,
            ..ErTable::default()
        }
    }

    fn fk(table: &str, columns: &[&str], parent: &str, parent_columns: &[&str]) -> ErForeignKey {
        ErForeignKey {
            name: format!("fk_{table}_{parent}"),
            table: table.into(),
            columns: columns.iter().map(|c| c.to_string()).collect(),
            referenced_table: parent.into(),
            referenced_columns: parent_columns.iter().map(|c| c.to_string()).collect(),
            ..ErForeignKey::default()
        }
    }

    /// users(id) <- orders(user_id NOT NULL), orders(id) <- profile(order_id unique, nullable)
    fn shop() -> ErModel {
        let mut profile = table(
            "profile",
            vec![column("id", false, true), column("order_id", true, false)],
        );
        profile.unique_keys = vec![vec!["order_id".into()]];
        ErModel {
            tables: vec![
                table("users", vec![column("id", false, true)]),
                table(
                    "orders",
                    vec![column("id", false, true), column("user_id", false, false)],
                ),
                profile,
            ],
            foreign_keys: vec![
                fk("orders", &["user_id"], "users", &["id"]),
                fk("profile", &["order_id"], "orders", &["id"]),
            ],
        }
    }

    #[test]
    fn resolves_foreign_keys_and_derives_multiplicity() {
        let graph = ErGraph::build(shop());
        assert_eq!(graph.relations.len(), 2);
        assert!(graph.unresolved.is_empty());

        let orders = &graph.relations[0];
        assert_eq!((orders.child, orders.parent), (1, 0));
        assert_eq!(orders.child_end, Multiplicity::ZeroOrMany);
        assert_eq!(orders.parent_end, Multiplicity::ExactlyOne);
        assert_eq!(orders.cardinality(), Cardinality::OneToMany);
        assert_eq!(orders.cardinality().label(), "1:N");
        assert!(!orders.identifying);

        let profile = &graph.relations[1];
        assert_eq!((profile.child, profile.parent), (2, 1));
        assert_eq!(profile.child_end, Multiplicity::ZeroOrOne);
        assert_eq!(profile.parent_end, Multiplicity::ZeroOrOne);
        assert_eq!(profile.cardinality(), Cardinality::OneToOne);
    }

    #[test]
    fn flags_foreign_key_columns() {
        let graph = ErGraph::build(shop());
        let orders = &graph.tables[1];
        assert!(!orders.columns[0].foreign_key);
        assert!(orders.columns[1].foreign_key);
        assert!(graph.tables[2].columns[1].foreign_key);
    }

    #[test]
    fn foreign_key_equal_to_primary_key_is_one_to_one_and_identifying() {
        let model = ErModel {
            tables: vec![
                table("person", vec![column("id", false, true)]),
                table("employee", vec![column("person_id", false, true)]),
            ],
            foreign_keys: vec![fk("employee", &["person_id"], "person", &["id"])],
        };
        let graph = ErGraph::build(model);
        let relation = &graph.relations[0];
        assert!(relation.identifying);
        assert_eq!(relation.child_end, Multiplicity::ZeroOrOne);
        assert_eq!(relation.parent_end, Multiplicity::ExactlyOne);
    }

    #[test]
    fn part_of_composite_primary_key_is_identifying_but_many() {
        // order_items(order_id, line) PK; FK order_id -> orders: identifying, 1:N.
        let model = ErModel {
            tables: vec![
                table("orders", vec![column("id", false, true)]),
                table(
                    "order_items",
                    vec![column("order_id", false, true), column("line", false, true)],
                ),
            ],
            foreign_keys: vec![fk("order_items", &["order_id"], "orders", &["id"])],
        };
        let relation = &ErGraph::build(model).relations[0];
        assert!(relation.identifying);
        assert_eq!(relation.cardinality(), Cardinality::OneToMany);
    }

    #[test]
    fn composite_unique_key_matches_in_any_order() {
        let mut t = table(
            "t",
            vec![column("a", false, false), column("b", false, false)],
        );
        t.unique_keys = vec![vec!["B".into(), "a".into()]];
        assert!(t.is_unique_set(&["a".into(), "b".into()]));
        assert!(!t.is_unique_set(&["a".into()]));
        assert!(!t.is_unique_set(&[]));
    }

    #[test]
    fn self_reference_is_kept_but_not_adjacent() {
        let model = ErModel {
            tables: vec![table(
                "category",
                vec![column("id", false, true), column("parent_id", true, false)],
            )],
            foreign_keys: vec![fk("category", &["parent_id"], "category", &["id"])],
        };
        let graph = ErGraph::build(model);
        assert!(graph.relations[0].is_self_reference());
        assert_eq!(graph.adjacency(), vec![Vec::<usize>::new()]);
    }

    #[test]
    fn references_outside_the_model_are_unresolved() {
        let mut model = shop();
        model
            .foreign_keys
            .push(fk("orders", &["user_id"], "elsewhere", &["id"]));
        model
            .foreign_keys
            .push(fk("ghost", &["x"], "users", &["id"]));
        let graph = ErGraph::build(model);
        assert_eq!(graph.relations.len(), 2);
        assert_eq!(graph.unresolved.len(), 2);
    }

    #[test]
    fn resolves_schemas_and_case_differences() {
        let mut a = table("Users", vec![column("id", false, true)]);
        a.schema = "app".into();
        let mut b = table("users", vec![column("id", false, true)]);
        b.schema = "audit".into();
        let mut c = table("orders", vec![column("user_id", false, false)]);
        c.schema = "app".into();
        let mut d = table("log", vec![column("user_id", true, false)]);
        d.schema = "audit".into();
        let keys = vec![
            // No referenced schema: the child's own schema wins, case-insensitively.
            ErForeignKey {
                schema: "app".into(),
                ..fk("orders", &["user_id"], "USERS", &["id"])
            },
            // Explicit cross-schema reference.
            ErForeignKey {
                schema: "audit".into(),
                referenced_schema: "app".into(),
                ..fk("log", &["user_id"], "Users", &["id"])
            },
        ];
        let graph = ErGraph::build(ErModel {
            tables: vec![a, b, c, d],
            foreign_keys: keys,
        });
        assert!(graph.unresolved.is_empty(), "{:?}", graph.unresolved);
        assert_eq!(graph.relations[0].parent, 0);
        assert_eq!(graph.relations[1].parent, 0);
        assert_eq!(graph.table_index("audit", "USERS"), Some(1));
    }

    #[test]
    fn ambiguous_bare_reference_stays_unresolved() {
        let mut a = table("users", vec![column("id", false, true)]);
        a.schema = "one".into();
        let mut b = table("users", vec![column("id", false, true)]);
        b.schema = "two".into();
        let mut c = table("orders", vec![column("user_id", false, false)]);
        c.schema = "three".into();
        let graph = ErGraph::build(ErModel {
            tables: vec![a, b, c],
            foreign_keys: vec![ErForeignKey {
                schema: "three".into(),
                ..fk("orders", &["user_id"], "users", &["id"])
            }],
        });
        assert!(graph.relations.is_empty());
        assert_eq!(graph.unresolved.len(), 1);
    }

    #[test]
    fn neighbourhood_and_subset_reindex_relations() {
        let graph = ErGraph::build(shop());
        assert_eq!(graph.neighbourhood(&[2], 0), vec![false, false, true]);
        assert_eq!(graph.neighbourhood(&[2], 1), vec![false, true, true]);
        assert_eq!(graph.neighbourhood(&[2], 5), vec![true, true, true]);
        assert_eq!(graph.neighbourhood(&[99], 3), vec![false, false, false]);

        let (sub, original) = graph.subset(&[false, true, true]);
        assert_eq!(original, vec![1, 2]);
        assert_eq!(sub.tables.len(), 2);
        assert_eq!(sub.relations.len(), 1);
        assert_eq!((sub.relations[0].child, sub.relations[0].parent), (1, 0));
    }

    #[test]
    fn builds_large_models_in_linear_time() {
        // 2,000 tables in a chain plus a hub: well under a second even unoptimised.
        let count = 2_000;
        let mut model = ErModel::default();
        for index in 0..count {
            model.tables.push(table(
                &format!("t{index}"),
                vec![column("id", false, true), column("prev_id", true, false)],
            ));
            if index > 0 {
                model.foreign_keys.push(fk(
                    &format!("t{index}"),
                    &["prev_id"],
                    &format!("t{}", index - 1),
                    &["id"],
                ));
            }
        }
        let start = std::time::Instant::now();
        let graph = ErGraph::build(model);
        assert_eq!(graph.relations.len(), count - 1);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn converts_designer_schema() {
        let schema = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "id".into(),
                    data_type: "bigint".into(),
                    unsigned: true,
                    ..ColumnDef::default()
                },
                ColumnDef {
                    name: "email".into(),
                    data_type: "varchar".into(),
                    length: "255".into(),
                    nullable: true,
                    ..ColumnDef::default()
                },
            ],
            indexes: vec![
                IndexDef {
                    name: "PRIMARY".into(),
                    columns: vec![IndexColumnDef::new("id")],
                    primary: true,
                    unique: true,
                    ..IndexDef::default()
                },
                IndexDef {
                    name: "email_uq".into(),
                    columns: vec![IndexColumnDef::new("email")],
                    unique: true,
                    ..IndexDef::default()
                },
            ],
            foreign_keys: vec![ForeignKeyDef {
                name: "fk".into(),
                columns: vec!["id".into()],
                referenced_table: "accounts".into(),
                referenced_columns: vec!["id".into()],
                on_delete: "CASCADE".into(),
                ..ForeignKeyDef::default()
            }],
            ..TableSchema::default()
        };
        let (table, keys) = er_table_from_schema("app", "users", &schema);
        assert_eq!(table.qualified_name(), "app.users");
        assert_eq!(table.columns[0].data_type, "bigint unsigned");
        assert_eq!(table.columns[1].data_type, "varchar(255)");
        assert!(
            table.columns[0].primary_key,
            "primary key read from the index"
        );
        assert_eq!(table.unique_keys, vec![vec!["email".to_string()]]);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].schema, "app");
        assert_eq!(keys[0].table, "users");
        assert_eq!(keys[0].on_delete, "CASCADE");
    }

    fn key(
        table: &str,
        constraint: &str,
        kind: CatalogKeyKind,
        column: &str,
        position: i64,
    ) -> CatalogKeyColumn {
        CatalogKeyColumn {
            schema: "s".into(),
            table: table.into(),
            constraint: constraint.into(),
            kind,
            column: column.into(),
            position,
        }
    }

    fn catalog_column(table: &str, name: &str, nullable: bool) -> CatalogColumn {
        CatalogColumn {
            schema: "s".into(),
            table: table.into(),
            name: name.into(),
            data_type: "int".into(),
            nullable,
            comment: String::new(),
        }
    }

    fn foreign(table: &str, column: &str) -> CatalogKeyKind {
        CatalogKeyKind::Foreign {
            referenced_schema: "s".into(),
            referenced_table: table.into(),
            referenced_column: column.into(),
            on_delete: "CASCADE".into(),
            on_update: String::new(),
        }
    }

    #[test]
    fn assembles_a_model_from_catalog_rows() {
        let tables = vec![
            (
                "s".to_string(),
                "lines".to_string(),
                "order lines".to_string(),
            ),
            ("s".to_string(), "orders".to_string(), String::new()),
            (
                "s".to_string(),
                "orders".to_string(),
                "duplicate row".to_string(),
            ),
        ];
        let columns = vec![
            catalog_column("lines", "order_id", false),
            catalog_column("lines", "line_no", false),
            catalog_column("lines", "sku", true),
            catalog_column("orders", "id", false),
            catalog_column("orders", "tenant", false),
            catalog_column("a_view", "x", true),
        ];
        let keys = vec![
            // Composite FK delivered out of order.
            key(
                "lines",
                "fk_lines_orders",
                foreign("orders", "tenant"),
                "line_no",
                2,
            ),
            key(
                "lines",
                "fk_lines_orders",
                foreign("orders", "id"),
                "order_id",
                1,
            ),
            key("lines", "pk_lines", CatalogKeyKind::Primary, "line_no", 2),
            key("lines", "pk_lines", CatalogKeyKind::Primary, "order_id", 1),
            key("lines", "uq_sku", CatalogKeyKind::Unique, "sku", 1),
            key("orders", "pk_orders", CatalogKeyKind::Primary, "id", 1),
            key("a_view", "pk", CatalogKeyKind::Primary, "x", 1),
        ];
        let model = ErModel::from_catalog(tables, columns, keys);
        assert_eq!(model.tables.len(), 2);
        assert_eq!(model.tables[0].comment, "order lines");
        assert_eq!(model.tables[0].primary_key(), vec!["order_id", "line_no"]);
        assert_eq!(model.tables[0].unique_keys, vec![vec!["sku".to_string()]]);
        assert_eq!(model.tables[1].primary_key(), vec!["id"]);
        assert_eq!(model.foreign_keys.len(), 1);
        let fk = &model.foreign_keys[0];
        assert_eq!(fk.columns, vec!["order_id", "line_no"]);
        assert_eq!(fk.referenced_columns, vec!["id", "tenant"]);
        assert_eq!(fk.on_delete, "CASCADE");
        assert_eq!((fk.schema.as_str(), fk.table.as_str()), ("s", "lines"));

        let graph = ErGraph::build(model);
        assert_eq!(graph.relations.len(), 1);
        assert!(graph.relations[0].identifying);
        assert_eq!(
            graph.relations[0].child_end,
            Multiplicity::ZeroOrOne,
            "FK = PK"
        );
    }

    #[test]
    fn splits_listed_names_for_the_requested_schema() {
        assert_eq!(
            split_listed_name("public.users", Some("public")),
            Some(("public".to_string(), "users"))
        );
        assert_eq!(split_listed_name("other.users", Some("public")), None);
        assert_eq!(split_listed_name("publicx.users", Some("public")), None);
        assert_eq!(
            split_listed_name("my.table", None),
            Some((String::new(), "my.table"))
        );
    }
}
