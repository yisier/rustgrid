//! Engine-agnostic models for database-scoped extensions (PostgreSQL's `CREATE EXTENSION`).
//!
//! An extension belongs to one database, not a schema: its objects are installed into a schema,
//! but the extension itself is recorded in the database catalog and may be non-relocatable.

use serde::{Deserialize, Serialize};

/// One extension that is installed in a database or available for installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionInfo {
    pub name: String,
    /// The installed version, or `None` when the extension is available but not installed.
    pub installed_version: Option<String>,
    /// The version installed by `CREATE EXTENSION` when no explicit version is requested.
    pub default_version: String,
    /// The schema the installed extension's objects live in; `None` when it is not installed.
    pub schema: Option<String>,
    /// The extension's comment (the control-file comment, or `COMMENT ON EXTENSION` when set).
    pub comment: String,
    /// The owner role of an installed extension; empty when it is not installed.
    pub owner: String,
    /// Whether the extension can be moved to another schema.
    pub relocatable: bool,
    /// Extensions required by the installed (or default) version.
    pub requires: Vec<String>,
    /// Every version the server can install for this extension.
    pub versions: Vec<ExtensionVersionInfo>,
    /// Versions the installed version can be updated to directly (`ALTER EXTENSION ... UPDATE`).
    pub update_versions: Vec<String>,
}

impl ExtensionInfo {
    /// Whether the extension is currently installed in the database.
    pub fn is_installed(&self) -> bool {
        self.installed_version.is_some()
    }

    /// The metadata of one installable version, when the server reported it.
    pub fn version_info(&self, version: &str) -> Option<&ExtensionVersionInfo> {
        self.versions.iter().find(|info| info.version == version)
    }

    /// The metadata that applies to the installed version, else the default version.
    pub fn active_version_info(&self) -> Option<&ExtensionVersionInfo> {
        let version = self
            .installed_version
            .as_deref()
            .unwrap_or(self.default_version.as_str());
        self.version_info(version).or_else(|| self.versions.first())
    }
}

/// One version of an installable extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionVersionInfo {
    pub version: String,
    pub relocatable: bool,
    /// The schema fixed by the extension's control file, when it names one.
    pub schema: Option<String>,
    pub requires: Vec<String>,
    /// Whether installing this version requires superuser privileges.
    pub superuser: bool,
}

/// One extension-management statement group, for preview and execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExtensionChange {
    Install {
        name: String,
        schema: Option<String>,
        version: Option<String>,
        cascade: bool,
        comment: Option<String>,
    },
    Update {
        name: String,
        version: Option<String>,
    },
    SetSchema {
        name: String,
        schema: String,
    },
    Comment {
        name: String,
        comment: Option<String>,
    },
    Drop {
        name: String,
        cascade: bool,
    },
}

impl ExtensionChange {
    /// The extension this change targets.
    pub fn name(&self) -> &str {
        match self {
            Self::Install { name, .. }
            | Self::Update { name, .. }
            | Self::SetSchema { name, .. }
            | Self::Comment { name, .. }
            | Self::Drop { name, .. } => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(version: &str, relocatable: bool) -> ExtensionVersionInfo {
        ExtensionVersionInfo {
            version: version.to_string(),
            relocatable,
            schema: None,
            requires: Vec::new(),
            superuser: true,
        }
    }

    #[test]
    fn active_version_prefers_the_installed_version() {
        let mut extension = ExtensionInfo {
            name: "hstore".to_string(),
            installed_version: Some("1.7".to_string()),
            default_version: "1.8".to_string(),
            schema: Some("public".to_string()),
            comment: String::new(),
            owner: "postgres".to_string(),
            relocatable: true,
            requires: Vec::new(),
            versions: vec![version("1.7", true), version("1.8", true)],
            update_versions: vec!["1.8".to_string()],
        };
        assert_eq!(
            extension
                .active_version_info()
                .map(|info| info.version.as_str()),
            Some("1.7")
        );
        extension.installed_version = None;
        assert_eq!(
            extension
                .active_version_info()
                .map(|info| info.version.as_str()),
            Some("1.8")
        );
    }
}
