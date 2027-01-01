pub mod capability;
pub mod descriptor;
pub mod dialect;
pub mod driver;
pub mod er;
pub mod er_infer;
pub mod error;
pub mod extension;
pub mod model;
pub mod options;
pub mod portable;
pub mod read_only;
pub mod registry;
pub mod routine;
pub mod script;
pub mod sequence;
pub mod spatial;
pub mod split;
pub mod sync;
pub mod user;
pub mod view;

pub use capability::{DriverCapabilities, DriverCapability};
pub use descriptor::{
    AdvancedFields, AutoIncrementRule, ColumnLengthDefault, ColumnOnUpdateRule,
    ConnectionFieldChoice, ConnectionFieldKind, ConnectionFieldLabel, ConnectionFieldPlacement,
    ConnectionFieldSpec, ConnectionFormSpec, ConnectionHomePage, ConnectionPage,
    ConnectionStandardField, DefaultSuggestion, DesignerColumnOption, DesignerFieldColumn,
    DesignerIndexColumn, DesignerIndexKind, DesignerOptionField, DesignerTab, DriverDescriptor,
    DriverIconStyle, TableDesignerSpec, TriggerDefinition,
};
pub use descriptor::{
    format_member_list, is_member_list_type, is_numeric_literal, is_numeric_type, parse_member_list,
};
pub use dialect::DriverDialect;
pub use driver::{
    Connection, DatabaseEditorSpec, Driver, ScriptSession, UserEditorSpec, Watch, WatchEvent,
    WatchSpec,
};
pub use er::{
    Cardinality, CatalogColumn, CatalogKeyColumn, CatalogKeyKind, ErColumn, ErForeignKey, ErGraph,
    ErModel, ErRelation, ErTable, Multiplicity,
};
pub use er_infer::infer_relations;
pub use error::{Error, Result};
pub use extension::{ExtensionChange, ExtensionInfo, ExtensionVersionInfo};
pub use model::{
    BackupObjectKind, CellValue, CheckDef, CollectionDefinition, ColumnDef, ColumnInfo,
    ConnectionConfig, ConnectionProfile, DatabaseInfo, DatabaseOptions, DriverId, FilterCondition,
    FilterConjunction, FilterGroup, FilterNode, FilterOperator, ForeignKeyDef, IndexColumnDef,
    IndexDef, ObjectCreate, ObjectDump, ObjectKind, ObjectNamespace, PageRequest, QueryResult,
    RowInsert, RowUpdate, SavedBackup, SavedBackupSelection, SavedQuery, SavedTransfer, SortColumn,
    TableInfo, TableOptions, TablePage, TableSchema, TableStatus, TransferMode, TriggerDef,
    UniqueKeyDef, reference_order,
};
pub use options::{ConnectionOptions, TlsMode, TlsOptions, TunnelAuth, TunnelKind, TunnelLayer};
pub use portable::{LogicalType, map_schema, map_table_name};
pub use registry::{BuiltinDriverSource, DriverRegistry, DriverSource};
pub use routine::{RoutineDetails, RoutineEdit, RoutineInfo, RoutineKind};
pub use script::{TableScript, table_script};
pub use sequence::{SequenceInfo, SequenceStartEdit};
pub use sync::{
    CellChange, DataDiff, RowChange, RowChangeKind, SchemaChange, SchemaChangeKind,
    column_type_text, delete_row_change, diff_columns, diff_rows, diff_schema, insert_row_change,
    render_change_sql, render_literal, update_row_change, usable_key_columns,
};
pub use user::{
    AccountKind, DefaultObjectType, DefaultPrivilege, DefaultPrivilegeInfo, ObjectGrant,
    ObjectPrivilegeRow, PrivilegeCatalog, PrivilegeGroup, PrivilegeId, PrivilegeInfo,
    PrivilegePreset, PrivilegeScope, RoleMembership, SecurableClass, ServerSecurableGrant,
    UserAccount, UserDetails, UserEdit, UserEditSection, UserMapping,
};
pub use view::{ViewDetails, ViewEdit, ViewInfo};
