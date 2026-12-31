//! Shared name matching for object lists, the connection tree and table pickers.
//!
//! Database object names are commonly built from words joined by `_` (or `-`, `.`, `:` when an
//! engine qualifies or namespaces them), but typing those characters is awkward — `_` in
//! particular needs Shift. Searches therefore ignore word separators on both sides: `asn_detail`,
//! `asn detail` and `asndetail` all compare as `asndetail` and find the table `asn_detail`.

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
            "asn_detail",
            "asn detail",
            "asndetail",
            "ASN DETAIL",
            "  asn   detail  ",
            "asn",
            "detail",
            "asn det",
        ] {
            assert!(
                name_search_matches(query, "asn_detail"),
                "{query:?} should find asn_detail"
            );
        }
        assert!(name_search_matches("asn detail", "asn_detail_items"));
        assert!(!name_search_matches("asnother", "asn_detail"));
    }

    #[test]
    fn other_word_separators_compare_equal_too() {
        assert!(name_search_matches("asn-detail", "asn_detail"));
        assert!(name_search_matches("asndetail", "asn-detail"));
        assert!(name_search_matches("my table", "my.table"));
        assert!(name_search_matches("shop asn detail", "shop.asn_detail"));
        assert!(name_search_matches("shopasndetail", "shop.asn_detail"));
        assert!(name_search_matches("sys dict", "sys_dict:values"));
        assert!(name_search_matches("表 详情", "表_详情"));
    }

    #[test]
    fn word_order_still_matters() {
        assert!(!name_search_matches("detail asn", "asn_detail"));
    }

    #[test]
    fn an_empty_query_matches_everything() {
        assert!(name_search_matches("", "asn_detail"));
        assert!(name_search_matches("   ", "asn_detail"));
    }

    #[test]
    fn punctuation_only_queries_keep_their_literal_meaning() {
        assert!(name_search_matches("_", "asn_detail"));
        assert!(!name_search_matches("_", "asndetail"));
        assert!(name_search_matches(".", "shop.asn_detail"));
        assert!(!name_search_matches(".", "asn_detail"));
    }
}
