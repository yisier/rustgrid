//! Inferred ("virtual") relationships for databases that declare no foreign keys.
//!
//! Many schemas keep their references by convention only: `orders.customer_id` points at
//! `customers.id`, but no constraint says so (an application-managed schema, a dump imported from
//! SQLite, a warehouse). Navicat and DBeaver can draw such links as "virtual" relationships; this
//! module finds them from column names, the way a reader of the schema would:
//!
//! 1. A column named `<stem>_id`, `<stem>Id`, `<stem>_fk` or `id_<stem>` refers to the table named
//!    `<stem>` or its plural (`clan_id` → `clans`, `category_id` → `categories`). A compound stem
//!    falls back to its last words (`owner_player_id` → `players`), so a role prefix still links.
//! 2. Otherwise a column named like another table's own, non-generic single-column primary key
//!    refers to that table (`player_id` → the table whose primary key is `player_id`).
//!
//! The parent must have a single-column primary key (or a single-column unique key) whose type is
//! compatible with the child column (integer with integer, text with text, ...), the same-schema
//! table wins over one elsewhere, and an ambiguous name infers nothing. A column that already
//! takes part in a declared foreign key is left alone. Everything is hash lookups over the
//! columns, so a schema with thousands of tables infers in one pass.

use std::collections::{HashMap, HashSet};

use crate::er::{ErGraph, ErRelation, ErTable, Multiplicity};

/// Primary-key names too generic to identify a table on their own (rule 2).
const GENERIC_KEYS: &[&str] = &["id", "rowid", "oid", "uuid", "guid", "key", "code", "name"];

/// The relationships the column names suggest but no foreign key declares, in child-table and
/// column order. Each has [`ErRelation::inferred`] set and indexes into `graph.tables`.
pub fn infer_relations(graph: &ErGraph) -> Vec<ErRelation> {
    let index = ParentIndex::new(&graph.tables);
    let declared: HashSet<(usize, String)> = graph
        .relations
        .iter()
        .flat_map(|relation| {
            relation
                .child_columns
                .iter()
                .map(move |column| (relation.child, column.to_lowercase()))
        })
        .collect();

    let mut relations = Vec::new();
    for (child, table) in graph.tables.iter().enumerate() {
        for column in &table.columns {
            if column.foreign_key || declared.contains(&(child, column.name.to_lowercase())) {
                continue;
            }
            let Some((parent, key)) = index.parent_for(&graph.tables, child, &column.name) else {
                continue;
            };
            let parent_table = &graph.tables[parent];
            let Some(parent_key) = parent_table.column(key) else {
                continue;
            };
            if child == parent && parent_key.name.eq_ignore_ascii_case(&column.name) {
                continue;
            }
            if !types_compatible(&column.data_type, &parent_key.data_type) {
                continue;
            }
            let columns = vec![column.name.clone()];
            relations.push(ErRelation {
                name: format!(
                    "{}.{} → {}.{}",
                    table.name, column.name, parent_table.name, parent_key.name
                ),
                child,
                parent,
                child_end: if table.is_unique_set(&columns) {
                    Multiplicity::ZeroOrOne
                } else {
                    Multiplicity::ZeroOrMany
                },
                parent_end: if column.nullable {
                    Multiplicity::ZeroOrOne
                } else {
                    Multiplicity::ExactlyOne
                },
                identifying: column.primary_key,
                child_columns: columns,
                parent_columns: vec![parent_key.name.clone()],
                on_delete: String::new(),
                on_update: String::new(),
                inferred: true,
            });
        }
    }
    relations
}

impl ErGraph {
    /// This graph plus the relationships [`infer_relations`] finds, after the declared ones (so
    /// declared relation indexes stay the same).
    pub fn with_inferred(mut self) -> Self {
        let inferred = infer_relations(&self);
        self.relations.extend(inferred);
        self
    }

    /// How many of the relations are inferred rather than declared.
    pub fn inferred_count(&self) -> usize {
        self.relations.iter().filter(|r| r.inferred).count()
    }
}

/// Candidate parent tables by name and by primary-key name.
struct ParentIndex {
    /// Lower-cased table name and its singular form -> tables that can be referenced.
    by_name: HashMap<String, Vec<usize>>,
    /// Lower-cased non-generic single-column primary-key name -> tables.
    by_key: HashMap<String, Vec<usize>>,
    /// The referenced column of each table, when it has a single-column key.
    keys: Vec<Option<String>>,
}

impl ParentIndex {
    fn new(tables: &[ErTable]) -> Self {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        let mut keys = Vec::with_capacity(tables.len());
        for (position, table) in tables.iter().enumerate() {
            let key = single_key(table);
            if key.is_some() {
                let name = table.name.to_lowercase();
                let singular = singular(&name);
                if singular != name {
                    by_name.entry(singular).or_default().push(position);
                }
                by_name.entry(name).or_default().push(position);
                let primary = table.primary_key();
                if let [only] = primary.as_slice() {
                    let lower = only.to_lowercase();
                    if !GENERIC_KEYS.contains(&lower.as_str()) {
                        by_key.entry(lower).or_default().push(position);
                    }
                }
            }
            keys.push(key);
        }
        Self {
            by_name,
            by_key,
            keys,
        }
    }

    /// The table a column of `child` refers to, with the referenced column's name.
    fn parent_for<'a>(
        &'a self,
        tables: &[ErTable],
        child: usize,
        column: &str,
    ) -> Option<(usize, &'a str)> {
        let schema = &tables[child].schema;
        let hit = reference_stem(column)
            .and_then(|stem| {
                stem_candidates(&stem).find_map(|candidate| {
                    let singular = singular(&candidate);
                    let mut hits: Vec<usize> =
                        self.by_name.get(&candidate).cloned().unwrap_or_default();
                    if singular != candidate {
                        for &hit in self.by_name.get(&singular).into_iter().flatten() {
                            if !hits.contains(&hit) {
                                hits.push(hit);
                            }
                        }
                    }
                    pick(tables, schema, &hits)
                })
            })
            .or_else(|| {
                let hits = self.by_key.get(&column.to_lowercase())?;
                let hits: Vec<usize> = hits.iter().copied().filter(|&t| t != child).collect();
                pick(tables, schema, &hits)
            })?;
        Some((hit, self.keys[hit].as_deref()?))
    }
}

/// The one table among `hits`: the only one, or the only one in the child's schema.
fn pick(tables: &[ErTable], schema: &str, hits: &[usize]) -> Option<usize> {
    match hits {
        [] => None,
        [only] => Some(*only),
        _ => {
            let mut same = hits.iter().filter(|&&hit| tables[hit].schema == schema);
            match (same.next(), same.next()) {
                (Some(&hit), None) => Some(hit),
                _ => None,
            }
        }
    }
}

/// The column a reference to `table` points at: its single-column primary key, else its only
/// single-column unique key.
fn single_key(table: &ErTable) -> Option<String> {
    match table.primary_key().as_slice() {
        [only] => return Some((*only).to_string()),
        [] => {}
        _ => return None,
    }
    let mut single = table.unique_keys.iter().filter(|key| key.len() == 1);
    match (single.next(), single.next()) {
        (Some(key), None) => Some(key[0].clone()),
        _ => None,
    }
}

/// The referenced entity a column name spells, lower-cased snake case: `clan_id`, `clanId`,
/// `clan_fk`, `id_clan` and `ClanID` all give `clan`. `None` for a column that is not a
/// reference by name (`id`, `name`, `valid`).
pub(crate) fn reference_stem(column: &str) -> Option<String> {
    let snake = snake_case(column);
    let stem = snake
        .strip_suffix("_id")
        .or_else(|| snake.strip_suffix("_fk"))
        .or_else(|| snake.strip_prefix("id_"))?;
    let stem = stem.trim_matches('_');
    (!stem.is_empty()).then(|| stem.to_string())
}

/// `owner_player` → `owner_player`, `player`: the stem, then its shorter tails word by word.
fn stem_candidates(stem: &str) -> impl Iterator<Item = String> + '_ {
    std::iter::once(stem.to_string()).chain(
        stem.match_indices('_')
            .map(move |(at, _)| stem[at + 1..].to_string())
            .filter(|tail| !tail.is_empty()),
    )
}

/// `clanId` → `clan_id`, `ClanID` → `clan_id`, `Player_Id` → `player_id`.
fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1);
            let boundary = match prev {
                Some(p) if p.is_lowercase() || p.is_ascii_digit() => true,
                Some(p) if p.is_uppercase() => next.is_some_and(|n| n.is_lowercase()),
                _ => false,
            };
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else if c == '-' || c == ' ' {
            out.push('_');
        } else {
            out.push(c);
        }
    }
    out
}

/// A lower-cased English plural made singular: `categories` → `category`, `boxes` → `box`,
/// `clans` → `clan`. Words that do not look plural come back unchanged (`status`, `class`).
pub(crate) fn singular(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies")
        && stem.len() > 1
    {
        return format!("{stem}y");
    }
    for ending in ["sses", "shes", "ches", "xes", "zes"] {
        if word.ends_with(ending) {
            return word[..word.len() - 2].to_string();
        }
    }
    if word.len() > 3
        && word.ends_with('s')
        && !word.ends_with("ss")
        && !word.ends_with("us")
        && !word.ends_with("is")
    {
        return word[..word.len() - 1].to_string();
    }
    word.to_string()
}

/// The family of a column type for matching a reference to its key: integers and other exact
/// numbers match each other, character types match each other, UUIDs match UUIDs, anything else
/// matches the same base type.
fn type_family(data_type: &str) -> String {
    let lower = data_type.trim().to_lowercase();
    let base = lower
        .split('(')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_end_matches(" unsigned")
        .trim_end_matches(" signed")
        .trim();
    const NUMBER: &[&str] = &[
        "tinyint",
        "smallint",
        "mediumint",
        "int",
        "integer",
        "bigint",
        "int2",
        "int4",
        "int8",
        "serial",
        "smallserial",
        "bigserial",
        "serial4",
        "serial8",
        "number",
        "numeric",
        "decimal",
        "long",
    ];
    const TEXT: &[&str] = &[
        "text",
        "varchar",
        "char",
        "character",
        "character varying",
        "nvarchar",
        "nchar",
        "varchar2",
        "nvarchar2",
        "string",
        "citext",
        "bpchar",
        "tinytext",
        "mediumtext",
        "longtext",
        "clob",
        "nclob",
    ];
    if NUMBER.contains(&base) {
        "number".into()
    } else if TEXT.contains(&base) {
        "text".into()
    } else if base == "uuid" || base == "uniqueidentifier" {
        "uuid".into()
    } else {
        base.to_string()
    }
}

/// Whether a reference column of type `child` can hold values of a key of type `parent`. An
/// unknown (empty) type matches anything.
fn types_compatible(child: &str, parent: &str) -> bool {
    child.trim().is_empty() || parent.trim().is_empty() || type_family(child) == type_family(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::er::{ErColumn, ErForeignKey, ErModel};

    fn col(name: &str, data_type: &str) -> ErColumn {
        ErColumn::new(name, data_type)
    }

    fn pk(name: &str, data_type: &str) -> ErColumn {
        ErColumn {
            nullable: false,
            primary_key: true,
            ..ErColumn::new(name, data_type)
        }
    }

    fn table(schema: &str, name: &str, columns: Vec<ErColumn>) -> ErTable {
        ErTable {
            columns,
            ..ErTable::new(schema, name)
        }
    }

    fn graph(tables: Vec<ErTable>, foreign_keys: Vec<ErForeignKey>) -> ErGraph {
        ErGraph::build(ErModel {
            tables,
            foreign_keys,
        })
    }

    /// `child.column -> parent.column` for every inferred relation.
    fn links(graph: &ErGraph) -> Vec<String> {
        infer_relations(graph)
            .iter()
            .map(|r| {
                format!(
                    "{}.{}->{}.{}",
                    graph.tables[r.child].name,
                    r.child_columns[0],
                    graph.tables[r.parent].name,
                    r.parent_columns[0]
                )
            })
            .collect()
    }

    #[test]
    fn stems_cover_the_common_spellings() {
        for (column, stem) in [
            ("clan_id", Some("clan")),
            ("clanId", Some("clan")),
            ("ClanID", Some("clan")),
            ("clan_fk", Some("clan")),
            ("id_clan", Some("clan")),
            ("owner_player_id", Some("owner_player")),
            ("id", None),
            ("valid", None),
            ("name", None),
            ("_id", None),
        ] {
            assert_eq!(reference_stem(column).as_deref(), stem, "{column}");
        }
    }

    #[test]
    fn plurals_become_singular() {
        for (plural, single) in [
            ("clans", "clan"),
            ("categories", "category"),
            ("boxes", "box"),
            ("matches", "match"),
            ("classes", "class"),
            ("status", "status"),
            ("bus", "bus"),
            ("analysis", "analysis"),
            ("player", "player"),
        ] {
            assert_eq!(singular(plural), single, "{plural}");
        }
    }

    #[test]
    fn a_stem_links_to_the_plural_table_by_its_key() {
        let graph = graph(
            vec![
                table(
                    "public",
                    "clans",
                    vec![pk("id", "bigint"), col("name", "text")],
                ),
                table(
                    "public",
                    "players",
                    vec![pk("id", "text"), col("clan_id", "bigint")],
                ),
                table(
                    "public",
                    "categories",
                    vec![pk("id", "integer"), col("parent_category_id", "integer")],
                ),
            ],
            vec![],
        );
        assert_eq!(
            links(&graph),
            [
                "players.clan_id->clans.id",
                "categories.parent_category_id->categories.id"
            ]
        );
        let relation = &infer_relations(&graph)[0];
        assert!(relation.inferred);
        assert_eq!(relation.child_end, Multiplicity::ZeroOrMany);
        assert_eq!(relation.parent_end, Multiplicity::ZeroOrOne);
        assert!(!relation.identifying);
    }

    #[test]
    fn a_key_named_reference_is_one_to_one_and_identifying() {
        // player_telegram(player_id PK) extends players(id): a 1:1 link.
        let graph = graph(
            vec![
                table("", "players", vec![pk("id", "text")]),
                table(
                    "",
                    "player_telegram",
                    vec![pk("player_id", "text"), col("chat_id", "bigint")],
                ),
            ],
            vec![],
        );
        let relations = infer_relations(&graph);
        assert_eq!(links(&graph), ["player_telegram.player_id->players.id"]);
        assert_eq!(relations[0].cardinality(), crate::er::Cardinality::OneToOne);
        assert!(relations[0].identifying);
        assert_eq!(relations[0].parent_end, Multiplicity::ExactlyOne);
    }

    #[test]
    fn a_column_named_like_another_tables_key_links_to_it() {
        let graph = graph(
            vec![
                table("", "accounts", vec![pk("account_no", "varchar(20)")]),
                table(
                    "",
                    "ledger",
                    vec![pk("id", "bigint"), col("account_no", "varchar(20)")],
                ),
            ],
            vec![],
        );
        assert_eq!(links(&graph), ["ledger.account_no->accounts.account_no"]);
    }

    #[test]
    fn incompatible_types_and_missing_tables_infer_nothing() {
        let graph = graph(
            vec![
                table("", "clans", vec![pk("id", "uuid")]),
                table(
                    "",
                    "players",
                    vec![
                        pk("id", "text"),
                        col("clan_id", "bigint"),
                        col("chat_id", "bigint"),
                        col("telegram_id", "bigint"),
                    ],
                ),
            ],
            vec![],
        );
        assert!(links(&graph).is_empty());
    }

    #[test]
    fn a_parent_needs_a_single_column_key() {
        let graph = graph(
            vec![
                table("", "orders", vec![pk("shop", "int"), pk("number", "int")]),
                table("", "logs", vec![col("order_id", "int")]),
                table(
                    "",
                    "users",
                    vec![col("id", "int"), col("email", "text"), col("login", "text")],
                ),
                table("", "sessions", vec![col("user_id", "int")]),
            ],
            vec![],
        );
        assert!(links(&graph).is_empty());

        let mut tables = graph.tables.clone();
        tables[2].unique_keys = vec![vec!["id".into()]];
        let graph = super::ErGraph { tables, ..graph };
        assert_eq!(links(&graph), ["sessions.user_id->users.id"]);
    }

    #[test]
    fn declared_foreign_keys_are_not_inferred_again() {
        let graph = graph(
            vec![
                table("", "clans", vec![pk("id", "int")]),
                table(
                    "",
                    "players",
                    vec![
                        pk("id", "int"),
                        col("clan_id", "int"),
                        col("home_clan_id", "int"),
                    ],
                ),
            ],
            vec![ErForeignKey {
                name: "fk_clan".into(),
                table: "players".into(),
                columns: vec!["clan_id".into()],
                referenced_table: "clans".into(),
                referenced_columns: vec!["id".into()],
                ..ErForeignKey::default()
            }],
        );
        assert_eq!(links(&graph), ["players.home_clan_id->clans.id"]);
        let with = graph.clone().with_inferred();
        assert_eq!(with.relations.len(), 2);
        assert!(!with.relations[0].inferred, "declared ones stay first");
        assert_eq!(with.inferred_count(), 1);
    }

    #[test]
    fn the_same_schema_wins_and_an_ambiguous_name_infers_nothing() {
        let graph = graph(
            vec![
                table("sales", "customers", vec![pk("id", "int")]),
                table("crm", "customers", vec![pk("id", "int")]),
                table(
                    "sales",
                    "orders",
                    vec![pk("id", "int"), col("customer_id", "int")],
                ),
                table(
                    "audit",
                    "events",
                    vec![pk("id", "int"), col("customer_id", "int")],
                ),
            ],
            vec![],
        );
        assert_eq!(links(&graph), ["orders.customer_id->customers.id"]);
        let relation = &infer_relations(&graph)[0];
        assert_eq!(graph.tables[relation.parent].schema, "sales");
    }

    #[test]
    fn a_table_does_not_reference_itself_through_its_own_key() {
        let graph = graph(
            vec![table("", "player", vec![pk("player_id", "int")])],
            vec![],
        );
        assert!(links(&graph).is_empty());
    }

    #[test]
    fn type_families_match_across_engines() {
        assert!(types_compatible("bigint", "integer"));
        assert!(types_compatible("int(11) unsigned", "bigint"));
        assert!(types_compatible("NUMBER(19)", "number"));
        assert!(types_compatible("character varying(64)", "text"));
        assert!(types_compatible("uniqueidentifier", "uuid"));
        assert!(!types_compatible("text", "bigint"));
        assert!(!types_compatible("uuid", "bigint"));
        assert!(types_compatible("", "bigint"));
    }

    #[test]
    fn inference_scales_linearly() {
        // 3000 tables, each referencing the previous one by name: one pass of hash lookups.
        let tables: Vec<ErTable> = (0..3000)
            .map(|i| {
                let mut columns = vec![pk("id", "bigint")];
                if i > 0 {
                    columns.push(col(&format!("t{}_id", i - 1), "bigint"));
                }
                table("", &format!("t{i}"), columns)
            })
            .collect();
        let graph = graph(tables, vec![]);
        let started = std::time::Instant::now();
        let relations = infer_relations(&graph);
        assert_eq!(relations.len(), 2999);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
}
