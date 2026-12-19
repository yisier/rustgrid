use serde::{Deserialize, Serialize};

/// How an engine applies an edit to a sequence's start value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SequenceStartEdit {
    /// Changing the start changes only the value used by future restarts, leaving the current
    /// value alone (PostgreSQL, MariaDB).
    #[default]
    Independent,
    /// The engine applies a new start by restarting the sequence at it (SQL Server, Oracle).
    Restarts,
    /// The engine cannot change the start value after creation (Dameng).
    Unsupported,
}

/// One database sequence as listed by the Sequences category and shown by its property page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SequenceInfo {
    /// Schema-qualified name on engines that place sequences in schemas
    /// (`public.users_id_seq`), otherwise the bare name (MariaDB, Dameng schemas are the tree's
    /// database nodes).
    pub name: String,
    /// The engine's data type (`bigint`, `integer`, `NUMBER`, `decimal(20,0)`, ...).
    pub data_type: String,
    /// Recorded start value, when the engine exposes one.
    pub start: Option<i128>,
    pub minimum: Option<i128>,
    pub maximum: Option<i128>,
    pub increment: Option<i128>,
    /// Cache size; `0` means no cache (`NOCACHE` / `NO CACHE`).
    pub cache: Option<i128>,
    pub cycle: bool,
    /// The stored / last generated value shown by the property page.
    pub last_value: Option<i128>,
    /// Whether a value has been issued since creation or the last reset; `None` when the engine
    /// does not expose this state.
    pub is_called: Option<bool>,
    /// How editing the start value is applied on this engine.
    pub start_edit: SequenceStartEdit,
    /// The `CREATE SEQUENCE` statement shown by the page's DDL viewer.
    pub ddl: String,
}

impl SequenceInfo {
    /// Whether the editable parameters differ from `original` (run state such as `last_value`
    /// is ignored).
    pub fn parameters_differ(&self, original: &Self) -> bool {
        self.start != original.start
            || self.minimum != original.minimum
            || self.maximum != original.maximum
            || self.increment != original.increment
            || self.cache != original.cache
            || self.cycle != original.cycle
    }
}
