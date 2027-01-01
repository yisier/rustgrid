//! Shared name matching for object lists, the connection tree and table pickers.
//!
//! Database object names are commonly built from words joined by `_` (or `-`, `.`, `:` when an
//! engine qualifies or namespaces them), but typing those characters is awkward — `_` in
//! particular needs Shift. Searches therefore ignore word separators on both sides: `order_item`,
//! `order item` and `orderitem` all compare as `orderitem` and find the table `order_item`.

/// A prepared search query over object names. Build once per list rebuild and reuse for every
/// name instead of re-folding the query for each candidate.
pub(super) struct NameSearch {
    /// Lower-cased query with its word separators removed.
    needle: String,
    /// Trimmed, lower-cased query without separators removed; only used when `needle` is empty
    /// (a punctuation-only query such as `_` or `.`), so those keep their literal meaning.
    literal: String,
}

impl NameSearch {
    pub(super) fn new(query: &str) -> Self {
        let trimmed = query.trim();
        Self {
            needle: fold(trimmed),
            literal: trimmed.to_lowercase(),
        }
    }

    /// Whether `name` matches the query. An empty query shows everything.
    pub(super) fn matches(&self, name: &str) -> bool {
        if self.literal.is_empty() {
            return true;
        }
        if self.needle.is_empty() {
            return name.to_lowercase().contains(&self.literal);
        }
        fold(name).contains(&self.needle)
    }
}

/// One-off match for callers that test a single name per query.
pub(super) fn name_search_matches(query: &str, name: &str) -> bool {
    NameSearch::new(query).matches(name)
}

/// Lower-case `text` and drop word separators, so name and query variants compare equal.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|character| !is_word_separator(*character))
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_word_separator(character: char) -> bool {
    matches!(character, '_' | '-' | '.' | '/' | '\\' | ':') || character.is_whitespace()
}

#[cfg(test)]
mod tests {
    use super::name_search_matches;

    #[test]
    fn spaces_and_missing_underscores_both_find_an_underscored_table() {
        for query in [
            "order_item",
            "order item",
            "orderitem",
            "ORDER ITEM",
            "  order   item  ",
            "order",
            "item",
            "order it",
        ] {
            assert!(
                name_search_matches(query, "order_item"),
                "{query:?} should find order_item"
            );
        }
        assert!(name_search_matches("order item", "order_item_lines"));
        assert!(!name_search_matches("orderother", "order_item"));
    }

    #[test]
    fn other_word_separators_compare_equal_too() {
        assert!(name_search_matches("order-item", "order_item"));
        assert!(name_search_matches("orderitem", "order-item"));
        assert!(name_search_matches("my table", "my.table"));
        assert!(name_search_matches("shop order item", "shop.order_item"));
        assert!(name_search_matches("shoporderitem", "shop.order_item"));
        assert!(name_search_matches("sys dict", "sys_dict:values"));
        assert!(name_search_matches("表 详情", "表_详情"));
    }

    #[test]
    fn word_order_still_matters() {
        assert!(!name_search_matches("item order", "order_item"));
    }

    #[test]
    fn an_empty_query_matches_everything() {
        assert!(name_search_matches("", "order_item"));
        assert!(name_search_matches("   ", "order_item"));
    }

    #[test]
    fn punctuation_only_queries_keep_their_literal_meaning() {
        assert!(name_search_matches("_", "order_item"));
        assert!(!name_search_matches("_", "orderitem"));
        assert!(name_search_matches(".", "shop.order_item"));
        assert!(!name_search_matches(".", "order_item"));
    }
}
