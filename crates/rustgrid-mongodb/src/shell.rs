//! The MongoDB shell equivalent of one table page, for the grid's copyable status line.
//!
//! SQL engines show the statement the grid ran in its status bar. A document store has no SQL,
//! so this renders the page's filter, sort and slice as the `db.getCollection(...).find(...)`
//! call a MongoDB user would type into the shell.

use base64::Engine as _;
use mongodb::bson::{Bson, Document};
use rustgrid_core::{ColumnInfo, FilterNode, SortColumn};

use crate::{filter, value};

/// Build the `db.getCollection(...)` shell statement for one page.
pub fn page_query(
    collection: &str,
    filters: &[FilterNode],
    order_by: &[SortColumn],
    columns: &[ColumnInfo],
    offset: u64,
    page_size: u64,
) -> String {
    let mut statement = format!(
        "db.getCollection({}).find({})",
        quote(collection),
        document(&filter::build(filters, columns))
    );
    if !order_by.is_empty() {
        let mut sort = Document::new();
        for column in order_by {
            sort.insert(
                column.column.clone(),
                Bson::Int32(if column.descending { -1 } else { 1 }),
            );
        }
        statement.push_str(".sort(");
        statement.push_str(&document(&sort));
        statement.push(')');
    }
    statement.push_str(&format!(".limit({page_size}).skip({offset})"));
    statement
}

/// A JSON string literal, which is also a valid shell string literal.
fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{}\"", text.replace('"', "\\\"")))
}

fn document(document: &Document) -> String {
    if document.is_empty() {
        return "{}".to_string();
    }
    let entries = document
        .iter()
        .map(|(key, value)| format!("{}: {}", quote(key), bson_value(value)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {entries} }}")
}

fn bson_value(value: &Bson) -> String {
    match value {
        Bson::Double(value) => {
            if value.is_nan() {
                "NaN".to_string()
            } else if value.is_infinite() {
                if value.is_sign_positive() {
                    "Infinity".to_string()
                } else {
                    "-Infinity".to_string()
                }
            } else {
                value.to_string()
            }
        }
        Bson::String(value) => quote(value),
        Bson::Document(value) => document(value),
        Bson::Array(items) => {
            let values = items.iter().map(bson_value).collect::<Vec<_>>().join(", ");
            format!("[{values}]")
        }
        Bson::Boolean(value) => value.to_string(),
        Bson::Null | Bson::Undefined => "null".to_string(),
        Bson::RegularExpression(regex) => format!(
            "/{}/{}",
            regex.pattern.to_string().replace('/', "\\/"),
            regex.options
        ),
        Bson::JavaScriptCode(code) => format!("Code({})", quote(code)),
        Bson::JavaScriptCodeWithScope(code) => {
            format!("Code({}, {})", quote(&code.code), document(&code.scope))
        }
        Bson::Int32(value) => value.to_string(),
        Bson::Int64(value) => format!("NumberLong({})", quote(&value.to_string())),
        Bson::Timestamp(value) => format!("Timestamp({}, {})", value.time, value.increment),
        Bson::Binary(binary) => format!(
            "BinData({}, {})",
            u8::from(binary.subtype),
            quote(&base64::engine::general_purpose::STANDARD.encode(&binary.bytes))
        ),
        Bson::ObjectId(value) => format!("ObjectId({})", quote(&value.to_hex())),
        Bson::DateTime(value) => format!("ISODate({})", quote(&value::date_text(*value))),
        Bson::Symbol(value) => quote(value),
        Bson::Decimal128(value) => format!("NumberDecimal({})", quote(&value.to_string())),
        Bson::MaxKey => "MaxKey()".to_string(),
        Bson::MinKey => "MinKey()".to_string(),
        Bson::DbPointer(_) => value::compact_json(value),
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Bson, doc, oid::ObjectId};
    use rustgrid_core::{
        ColumnInfo, FilterCondition, FilterConjunction, FilterNode, FilterOperator, SortColumn,
    };

    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }
    }

    fn equality(column: &str, value: &str) -> FilterNode {
        FilterNode::Condition(FilterCondition {
            column: column.into(),
            operator: FilterOperator::Equal,
            value: value.into(),
            value2: String::new(),
            conjunction: FilterConjunction::And,
            enabled: true,
        })
    }

    #[test]
    fn page_query_matches_the_shell_form() {
        let columns = vec![column("delivery_id", "int")];
        let statement = page_query(
            "tsa_delivery_material_data",
            &[equality("delivery_id", "4769")],
            &[],
            &columns,
            0,
            1000,
        );
        assert_eq!(
            statement,
            "db.getCollection(\"tsa_delivery_material_data\").find({ \"delivery_id\": 4769 }).limit(1000).skip(0)"
        );
    }

    #[test]
    fn no_filter_is_an_empty_query_document() {
        assert_eq!(
            page_query("users", &[], &[], &[], 20, 10),
            "db.getCollection(\"users\").find({}).limit(10).skip(20)"
        );
    }

    #[test]
    fn sort_rules_and_typed_values_render_as_shell_literals() {
        let columns = vec![
            column("age", "int"),
            column("name", "string"),
            column("price", "decimal"),
            column("at", "date"),
        ];
        let filter = vec![
            FilterNode::Condition(FilterCondition {
                column: "name".into(),
                operator: FilterOperator::Contains,
                value: "a\"b".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
            equality("price", "12.50"),
            FilterNode::Condition(FilterCondition {
                column: "at".into(),
                operator: FilterOperator::GreaterOrEqual,
                value: "2024-01-02T03:04:05Z".into(),
                value2: String::new(),
                conjunction: FilterConjunction::And,
                enabled: true,
            }),
        ];
        let sorts = vec![
            SortColumn {
                column: "age".into(),
                descending: true,
            },
            SortColumn {
                column: "name".into(),
                descending: false,
            },
        ];
        let statement = page_query("people", &filter, &sorts, &columns, 50, 25);
        assert_eq!(
            statement,
            "db.getCollection(\"people\").find({ \"$and\": [{ \"$and\": [{ \"name\": { \"$regex\": \"a\\\"b\", \"$options\": \"i\" } }, { \"price\": NumberDecimal(\"12.50\") }] }, { \"at\": { \"$gte\": ISODate(\"2024-01-02T03:04:05.000Z\") } }] }).sort({ \"age\": -1, \"name\": 1 }).limit(25).skip(50)"
        );
    }

    #[test]
    fn special_bson_values_use_shell_constructors() {
        let id = ObjectId::parse_str("65f0c0ffee00000000000001").unwrap();
        let document = doc! {
            "id": Bson::ObjectId(id),
            "bin": Bson::Binary(mongodb::bson::Binary {
                subtype: mongodb::bson::spec::BinarySubtype::Generic,
                bytes: vec![1, 2],
            }),
        };
        assert_eq!(
            super::document(&document),
            "{ \"id\": ObjectId(\"65f0c0ffee00000000000001\"), \"bin\": BinData(0, \"AQI=\") }"
        );
    }
}
