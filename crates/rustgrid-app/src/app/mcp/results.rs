use rustgrid_core::QueryResult;
use std::collections::HashMap;
use uuid::Uuid;

const DEFAULT_PAGE_SIZE: usize = 100;
const MAX_PAGE_SIZE: usize = 1000;
const RESPONSE_LIMIT: usize = 40_000;

#[derive(Default)]
pub(super) struct ResultStore {
    results: HashMap<String, (String, String, QueryResult)>,
}
impl ResultStore {
    pub fn insert(&mut self, owner: &str, query_id: &str, result: QueryResult) -> String {
        let id = Uuid::new_v4().simple().to_string();
        self.results
            .insert(id.clone(), (owner.to_owned(), query_id.to_owned(), result));
        id
    }
    pub fn read(
        &self,
        owner: &str,
        id: &str,
        offset: usize,
        page_size: Option<usize>,
    ) -> Option<serde_json::Value> {
        let (stored_owner, _, result) = self.results.get(id)?;
        if stored_owner != owner {
            return None;
        }
        let page_size = page_size
            .unwrap_or(DEFAULT_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let end = offset.saturating_add(page_size).min(result.rows.len());
        let rows = if offset < result.rows.len() {
            &result.rows[offset..end]
        } else {
            &[]
        };
        let mut accepted = Vec::new();
        let mut truncated = false;
        for row in rows {
            accepted.push(row);
            let candidate = serde_json::json!({"columns":result.columns,"rows":accepted,"rows_affected":result.rows_affected,"has_result_set":result.has_result_set,"offset":offset});
            if serde_json::to_string(&candidate).unwrap_or_default().len() > RESPONSE_LIMIT {
                accepted.pop();
                truncated = true;
                break;
            }
        }
        if end < result.rows.len() {
            truncated = true;
        }
        let accepted_end = offset.saturating_add(accepted.len()).min(result.rows.len());
        let mut value = serde_json::json!({"columns":result.columns,"rows":accepted,"rows_affected":result.rows_affected,"has_result_set":result.has_result_set,"offset":offset,"next_offset":(accepted_end < result.rows.len()).then_some(accepted_end)});
        value
            .as_object_mut()
            .unwrap()
            .insert("truncated".into(), serde_json::Value::Bool(truncated));
        Some(value)
    }
    pub fn remove_owner(&mut self, owner: &str) {
        self.results.retain(|_, (stored, _, _)| stored != owner);
    }
    pub fn remove_query(&mut self, query_id: &str) {
        self.results.retain(|_, (_, stored, _)| stored != query_id);
    }
    pub fn query_for(&self, owner: &str, id: &str) -> Option<&str> {
        let (stored, query, _) = self.results.get(id)?;
        (stored == owner).then_some(query.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opaque_result_ids_are_owned_and_pages_are_capped() {
        let result = QueryResult {
            statement: "select".into(),
            columns: vec![],
            rows: vec![vec![]; 1001],
            rows_affected: 0,
            has_result_set: true,
            last_insert_id: None,
        };
        let mut store = ResultStore::default();
        let id = store.insert("agent-a", "q", result);
        assert_eq!(
            store.read("agent-a", &id, 0, Some(50_000)).unwrap()["next_offset"],
            1000
        );
        assert!(store.read("agent-b", &id, 0, None).is_none());
        store.remove_owner("agent-a");
        assert!(store.read("agent-a", &id, 0, None).is_none());
    }

    #[test]
    fn large_rows_are_trimmed_with_a_truncation_marker() {
        let result = QueryResult {
            statement: "select large".into(),
            columns: vec![],
            rows: vec![vec![rustgrid_core::CellValue::Text("x".repeat(25_000))]; 3],
            rows_affected: 0,
            has_result_set: true,
            last_insert_id: None,
        };
        let mut store = ResultStore::default();
        let id = store.insert("agent", "tab", result);
        let page = store.read("agent", &id, 0, Some(100)).unwrap();
        assert_eq!(page["truncated"], true);
        assert!(serde_json::to_string(&page).unwrap().len() <= RESPONSE_LIMIT + 64);
    }
}
