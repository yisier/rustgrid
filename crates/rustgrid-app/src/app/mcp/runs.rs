//! What each agent ran: its state, and a copy of the results it may read.

use crate::session::RunEntry;
use rustgrid_core::{CellValue, ColumnInfo};
use serde_json::{Value, json};

const DEFAULT_PAGE_SIZE: usize = 100;
const MAX_PAGE_SIZE: usize = 1000;
/// Rows kept per result set; the grid in the window still shows all of them.
const MAX_KEPT_ROWS: usize = 10_000;
/// Finished runs kept per agent; the oldest is dropped first.
const MAX_FINISHED_RUNS: usize = 20;
/// The longest answer of any tool, in characters.
pub(super) const RESPONSE_LIMIT: usize = 40_000;
/// What a page's rows may take, leaving room for column names and the surrounding fields.
const ROWS_LIMIT: usize = 26_000;
const COLUMNS_LIMIT: usize = 100;
const STATEMENT_LIMIT: usize = 500;

struct ResultSet {
    statement: String,
    columns: Vec<ColumnInfo>,
    rows: Vec<Vec<CellValue>>,
    total_rows: usize,
    rows_affected: u64,
    has_result_set: bool,
    error: Option<String>,
}

enum RunState {
    AwaitingApproval,
    Running {
        tab_id: u64,
        generation: u64,
    },
    Finished {
        tab_id: u64,
        sets: Vec<ResultSet>,
        skipped: usize,
    },
    /// It never ran, or was stopped.
    Ended {
        status: &'static str,
        message: String,
    },
}

struct Run {
    id: String,
    owner: String,
    connection_id: String,
    state: RunState,
}

#[derive(Default)]
pub(super) struct Runs {
    runs: Vec<Run>,
}

impl Runs {
    pub fn add(&mut self, owner: &str, connection_id: &str) -> String {
        let finished: Vec<usize> = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                run.owner == owner
                    && matches!(
                        run.state,
                        RunState::Finished { .. } | RunState::Ended { .. }
                    )
            })
            .map(|(index, _)| index)
            .collect();
        if finished.len() >= MAX_FINISHED_RUNS {
            self.runs.remove(finished[0]);
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        self.runs.push(Run {
            id: id.clone(),
            owner: owner.to_owned(),
            connection_id: connection_id.to_owned(),
            state: RunState::AwaitingApproval,
        });
        id
    }

    pub fn start(&mut self, id: &str, tab_id: u64, generation: u64) {
        if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
            run.state = RunState::Running { tab_id, generation };
        }
    }

    pub fn end(&mut self, id: &str, status: &'static str, message: impl Into<String>) {
        if let Some(run) = self.runs.iter_mut().find(|run| run.id == id) {
            run.state = RunState::Ended {
                status,
                message: message.into(),
            };
        }
    }

    /// Keep a copy of a finished run's results, when an agent started it.
    pub fn finish(&mut self, tab_id: u64, generation: u64, entries: &[RunEntry], skipped: usize) {
        let Some(run) = self.runs.iter_mut().find(|run| {
            matches!(run.state, RunState::Running { tab_id: tab, generation: started }
                if tab == tab_id && started == generation)
        }) else {
            return;
        };
        let sets = entries
            .iter()
            .map(|entry| match &entry.outcome {
                Ok(plan) => ResultSet {
                    statement: entry.statement.clone(),
                    columns: plan.result.columns.clone(),
                    rows: plan
                        .result
                        .rows
                        .iter()
                        .take(MAX_KEPT_ROWS)
                        .cloned()
                        .collect(),
                    total_rows: plan.result.rows.len(),
                    rows_affected: plan.result.rows_affected,
                    has_result_set: plan.result.has_result_set,
                    error: None,
                },
                Err(error) => ResultSet {
                    statement: entry.statement.clone(),
                    columns: Vec::new(),
                    rows: Vec::new(),
                    total_rows: 0,
                    rows_affected: 0,
                    has_result_set: false,
                    error: Some(error.clone()),
                },
            })
            .collect();
        run.state = RunState::Finished {
            tab_id,
            sets,
            skipped,
        };
    }

    /// The tab's run was stopped, by the user or by its agent.
    pub fn stopped(&mut self, tab_id: u64) {
        for run in &mut self.runs {
            if matches!(run.state, RunState::Running { tab_id: tab, .. } if tab == tab_id) {
                run.state = RunState::Ended {
                    status: "stopped",
                    message: "The run was stopped. The server may still finish the statement that \
                              was in progress."
                        .into(),
                };
            }
        }
    }

    /// The user closed the tab: its results are no longer available to the agent either.
    pub fn tab_closed(&mut self, tab_id: u64) {
        self.stopped(tab_id);
        self.runs.retain(
            |run| !matches!(run.state, RunState::Finished { tab_id: tab, .. } if tab == tab_id),
        );
    }

    pub fn remove_owner(&mut self, owner: &str) {
        self.runs.retain(|run| run.owner != owner);
    }

    fn get(&self, owner: &str, id: &str) -> Option<&Run> {
        self.runs
            .iter()
            .find(|run| run.id == id && run.owner == owner)
    }

    pub fn connection_of(&self, owner: &str, id: &str) -> Option<&str> {
        self.get(owner, id).map(|run| run.connection_id.as_str())
    }

    pub fn awaits_approval(&self, owner: &str, id: &str) -> bool {
        self.get(owner, id)
            .is_some_and(|run| matches!(run.state, RunState::AwaitingApproval))
    }

    pub fn running_tab(&self, owner: &str, id: &str) -> Option<u64> {
        match self.get(owner, id)?.state {
            RunState::Running { tab_id, .. } => Some(tab_id),
            _ => None,
        }
    }

    pub fn read(
        &self,
        owner: &str,
        id: &str,
        set: usize,
        offset: usize,
        page_size: Option<usize>,
    ) -> Option<Value> {
        let run = self.get(owner, id)?;
        Some(match &run.state {
            RunState::AwaitingApproval => json!({
                "run_id": id, "status": "awaiting_approval",
                "message": "Waiting for the user to approve this SQL in RustGrid. Call read_result to keep waiting.",
            }),
            RunState::Running { .. } => json!({
                "run_id": id, "status": "running",
                "message": "Still running. Call read_result to keep waiting, or cancel_query.",
            }),
            RunState::Ended { status, message } => {
                json!({"run_id": id, "status": status, "message": message})
            }
            RunState::Finished { sets, skipped, .. } => {
                let mut value = json!({
                    "run_id": id,
                    "status": "finished",
                    "result_count": sets.len(),
                });
                if *skipped > 0 {
                    value["skipped_statements"] = json!(skipped);
                }
                // An error after the shown result must not pass unnoticed.
                let failed: Vec<usize> = sets
                    .iter()
                    .enumerate()
                    .filter(|(_, set)| set.error.is_some())
                    .map(|(index, _)| index)
                    .collect();
                if !failed.is_empty() {
                    value["failed_results"] = json!(&failed[..failed.len().min(100)]);
                }
                match sets.get(set) {
                    Some(found) => value["result"] = found.page(set, offset, page_size),
                    None => value["message"] = json!("There is no result at this index."),
                }
                value
            }
        })
    }
}

impl ResultSet {
    fn page(&self, index: usize, offset: usize, page_size: Option<usize>) -> Value {
        let statement = clip(&self.statement, STATEMENT_LIMIT).0;
        if let Some(error) = &self.error {
            return json!({"index": index, "statement": statement, "error": clip(error, 4_000).0});
        }
        if !self.has_result_set {
            return json!({
                "index": index, "statement": statement, "rows_affected": self.rows_affected,
            });
        }
        let page_size = page_size
            .unwrap_or(DEFAULT_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let shown = self.columns.len().min(COLUMNS_LIMIT);
        let mut rows = Vec::new();
        let mut used = 0;
        let mut clipped = false;
        for row in self.rows.iter().skip(offset).take(page_size) {
            // One row always fits, however long its values are, so paging always advances.
            let cell_limit = (ROWS_LIMIT / shown.max(1) / 2).min(4_000);
            let mut row_clipped = false;
            let cells: Vec<Value> = row
                .iter()
                .take(shown)
                .map(|cell| cell_json(cell, cell_limit, &mut row_clipped))
                .collect();
            let size = serde_json::to_string(&cells).map_or(0, |text| text.chars().count());
            if used + size > ROWS_LIMIT && !rows.is_empty() {
                break;
            }
            used += size;
            clipped |= row_clipped;
            rows.push(Value::Array(cells));
        }
        let next = offset.saturating_add(rows.len());
        let mut value = json!({
            "index": index,
            "statement": statement,
            "columns": self.columns.iter().take(shown).map(|column| {
                json!({"name": clip(&column.name, 64).0, "type": clip(&column.data_type, 24).0})
            }).collect::<Vec<_>>(),
            "rows": rows,
            "offset": offset,
            "total_rows": self.total_rows,
            "next_offset": (next < self.rows.len()).then_some(next),
        });
        if clipped {
            value["values_cut"] = json!(true);
        }
        if shown < self.columns.len() {
            value["columns_cut"] = json!(self.columns.len() - shown);
        }
        if self.total_rows > self.rows.len() {
            value["rows_available"] = json!(self.rows.len());
        }
        value
    }
}

/// The first `limit` characters, and whether anything was left out.
pub(super) fn clip(text: &str, limit: usize) -> (String, bool) {
    match text.char_indices().nth(limit) {
        Some((end, _)) => (format!("{}…", &text[..end]), true),
        None => (text.to_owned(), false),
    }
}

fn cell_json(cell: &CellValue, limit: usize, clipped: &mut bool) -> Value {
    match cell {
        CellValue::Null => Value::Null,
        CellValue::Bool(value) => json!(value),
        CellValue::Int(value) => json!(value),
        CellValue::Uint(value) => json!(value),
        CellValue::Float(value) if value.is_finite() => json!(value),
        CellValue::Bytes(bytes) => json!(format!("<{} bytes>", bytes.len())),
        other => {
            let (text, cut) = clip(&other.as_display(), limit);
            *clipped |= cut;
            json!(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::QueryResultPlan;
    use rustgrid_core::QueryResult;

    fn entry(rows: Vec<Vec<CellValue>>) -> RunEntry {
        let column = |index: usize| ColumnInfo {
            name: format!("c{index}"),
            data_type: "text".into(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        };
        RunEntry {
            statement: "select".into(),
            elapsed: Default::default(),
            outcome: Ok(QueryResultPlan {
                result: QueryResult {
                    statement: "select".into(),
                    columns: (0..rows.first().map_or(0, Vec::len)).map(column).collect(),
                    rows,
                    rows_affected: 0,
                    has_result_set: true,
                    last_insert_id: None,
                },
                editable: false,
                database: String::new(),
                schema: None,
                table: String::new(),
            }),
        }
    }

    fn finished(rows: Vec<Vec<CellValue>>) -> (Runs, String) {
        let mut runs = Runs::default();
        let id = runs.add("a", "c");
        runs.start(&id, 7, 1);
        runs.finish(7, 1, &[entry(rows)], 0);
        (runs, id)
    }

    #[test]
    fn results_belong_to_one_agent_and_end_with_the_tab() {
        let (mut runs, id) = finished(vec![vec![CellValue::Int(1)]; 1001]);
        let page = runs.read("a", &id, 0, 0, Some(50_000)).unwrap();
        assert_eq!(page["result"]["next_offset"], 1000);
        assert_eq!(page["result"]["rows"][0][0], 1);
        assert!(runs.read("b", &id, 0, 0, None).is_none());
        runs.tab_closed(7);
        assert!(runs.read("a", &id, 0, 0, None).is_none());
    }

    #[test]
    fn paging_through_huge_values_stays_small_and_always_advances() {
        let wide: Vec<_> = (0..300)
            .map(|_| CellValue::Text("ñ\"".repeat(9_000)))
            .collect();
        for row in [wide, vec![CellValue::Text("x".repeat(90_000))]] {
            let (runs, id) = finished(vec![row; 5]);
            let mut offset = 0;
            let mut seen = 0;
            loop {
                let page = runs.read("a", &id, 0, offset, Some(100)).unwrap();
                let text = serde_json::to_string(&page).unwrap();
                assert!(text.chars().count() <= RESPONSE_LIMIT, "{}", text.len());
                assert_eq!(page["result"]["values_cut"], true);
                seen += page["result"]["rows"].as_array().unwrap().len();
                match page["result"]["next_offset"].as_u64() {
                    Some(next) => {
                        assert!(next as usize > offset);
                        offset = next as usize;
                    }
                    None => break,
                }
            }
            assert_eq!(seen, 5);
        }
    }

    #[test]
    fn only_the_run_the_agent_started_is_recorded() {
        let mut runs = Runs::default();
        let id = runs.add("a", "c");
        runs.start(&id, 7, 1);
        runs.finish(7, 2, &[entry(vec![])], 0);
        assert_eq!(
            runs.read("a", &id, 0, 0, None).unwrap()["status"],
            "running"
        );
        runs.stopped(7);
        runs.finish(7, 1, &[entry(vec![])], 0);
        assert_eq!(
            runs.read("a", &id, 0, 0, None).unwrap()["status"],
            "stopped"
        );
    }
}
