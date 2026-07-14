use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Provisioning(#[from] pyhost_core::CoreError),

    #[error("Python error: {0}")]
    Python(#[from] pyo3::PyErr),

    #[error("source contains an interior NUL byte")]
    InteriorNul(#[from] std::ffi::NulError),

    #[error(
        "the linked Python interpreter cannot be located; build with `cargo pyhost build` or configure PythonBuilder::python_executable"
    )]
    LinkedPythonUnavailable,

    #[error(
        "runtime configuration conflicts with the Python interpreter already initialized in this process: existing={existing}, requested={requested}"
    )]
    RuntimeConflict { existing: String, requested: String },

    #[error(
        "CPython was initialized before pyhost; initialize it through PythonBuilder before using any other embedding API"
    )]
    InterpreterAlreadyInitialized,

    #[error("linked Python mismatch: {message}")]
    AbiMismatch { message: String },

    #[error("CPython initialization failed: {0}")]
    Initialization(String),

    #[error(
        "CPython initialization previously failed after changing process-global interpreter state: {0}"
    )]
    InitializationPoisoned(String),

    #[error("failed to read runtime bundle metadata at {path}: {message}")]
    BundleMetadata { path: PathBuf, message: String },

    #[error("synchronous build thread panicked")]
    BuildThreadPanicked,

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
