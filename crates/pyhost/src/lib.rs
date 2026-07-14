#![deny(unsafe_op_in_unsafe_fn)]

//! Batteries-included, in-process CPython embedding backed by uv.
//!
//! `pyhost` deliberately leaves Python object semantics to PyO3. It owns only the
//! composition boundary: prepare an environment from the same CPython used to link
//! PyO3, initialize that environment once, and provide a small ergonomic handle.

mod builder;
mod error;
mod execution;
mod initialize;
mod runtime;

pub use builder::{PreparedPython, PythonBuilder, PythonSource, RuntimeOptions};
pub use error::{Error, Result};
pub use execution::ExecutionOutput;
pub use pyhost_core::{
    EnvironmentManifest, EnvironmentSpec, IndexConfiguration, InstalledPackage, ProgressEvent,
    ProgressKind, ProgressReporter, RequirementSpec, ResolutionPolicy, SecurityPolicy,
};
pub use runtime::EmbeddedPython;

pub use pyo3;
