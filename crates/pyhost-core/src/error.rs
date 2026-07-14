use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("invalid configuration: {0}")]
    InvalidConfiguration(String),

    #[error("uv argument parsing failed: {0}")]
    UvArguments(String),

    #[error("uv command failed during {phase}: {message}")]
    UvCommand {
        phase: &'static str,
        message: String,
    },

    #[error("Python executable does not exist: {0}")]
    PythonNotFound(PathBuf),

    #[error("failed to probe Python at {path}: {message}")]
    PythonProbe { path: PathBuf, message: String },

    #[error("environment at {0} is incomplete or corrupt")]
    InvalidEnvironment(PathBuf),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

impl CoreError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

pub type Result<T, E = CoreError> = std::result::Result<T, E>;
