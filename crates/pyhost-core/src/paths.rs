use std::path::{Path, PathBuf};

use directories::ProjectDirs;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone)]
pub struct RootLayout {
    root: PathBuf,
}

impl RootLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn for_application(application_id: &str) -> Result<Self> {
        let dirs = ProjectDirs::from("dev", "pyhost", application_id).ok_or_else(|| {
            CoreError::InvalidConfiguration("cannot determine an application data directory".into())
        })?;
        Ok(Self::new(dirs.data_local_dir().join("python")))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn cache(&self) -> PathBuf {
        self.root.join("uv-cache")
    }

    pub fn environments(&self) -> PathBuf {
        self.root.join("environments")
    }

    pub fn manifests(&self) -> PathBuf {
        self.root.join("manifests")
    }

    pub fn states(&self) -> PathBuf {
        self.root.join("states")
    }

    pub fn locks(&self) -> PathBuf {
        self.root.join("locks")
    }

    pub fn ensure(&self) -> Result<()> {
        for path in [
            self.root.clone(),
            self.cache(),
            self.environments(),
            self.manifests(),
            self.states(),
            self.locks(),
        ] {
            std::fs::create_dir_all(&path).map_err(|err| CoreError::io(path, err))?;
        }
        Ok(())
    }
}
