use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::EnvironmentSpec;
use crate::python::PythonProbe;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledPackage {
    pub name: String,
    pub version: String,
    pub dist_info: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentManifest {
    pub schema_version: u32,
    pub spec_digest: String,
    pub generation_digest: String,
    pub created_at: DateTime<Utc>,
    pub resolved_at: DateTime<Utc>,
    pub exclude_newer: Option<DateTime<Utc>>,
    pub spec: EnvironmentSpec,
    pub base_python: PythonProbe,
    pub environment_root: PathBuf,
    pub python_executable: PathBuf,
    pub site_packages: Vec<PathBuf>,
    pub installed_packages: Vec<InstalledPackage>,
    pub uv_revision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecState {
    pub schema_version: u32,
    pub spec_digest: String,
    pub generation_digest: String,
    pub manifest_path: PathBuf,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct PreparedEnvironment {
    pub manifest: EnvironmentManifest,
}

impl PreparedEnvironment {
    pub fn root(&self) -> &std::path::Path {
        &self.manifest.environment_root
    }

    pub fn python_executable(&self) -> &std::path::Path {
        &self.manifest.python_executable
    }
}
