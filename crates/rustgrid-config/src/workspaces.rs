use rustgrid_core::RemoteOptions;
use serde::{Deserialize, Serialize};

/// One independently selectable collection of saved connections and SQL scripts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// Stable identifier used for script directories and saved references.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub connection_ids: Vec<String>,
    #[serde(default)]
    pub scripts: Vec<WorkspaceScript>,
    /// The SSH host its connections can run on. Its secret lives in `secrets.json` under
    /// `<workspace id>#ssh`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<RemoteOptions>,
}

/// Optional connection context remembered for a script in a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceScript {
    pub name: String,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
}

/// Versioned workspace registry. `active_workspace_id = None` means All connections.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacesFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub active_workspace_id: Option<String>,
}
