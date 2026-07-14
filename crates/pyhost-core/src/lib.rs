#![deny(unsafe_op_in_unsafe_fn)]

//! uv-backed environment provisioning without any dependency on PyO3.

mod config;
mod environment;
mod error;
mod manifest;
mod package_scan;
mod paths;
mod progress;
mod python;
mod util;
mod uv_backend;
mod worker;

pub use config::{
    EnvironmentSpec, IndexConfiguration, PythonEnvironmentRequest, RequirementSpec,
    ResolutionPolicy, SecurityPolicy,
};
pub use environment::EnvironmentManager;
pub use error::{CoreError, Result};
pub use manifest::{EnvironmentManifest, InstalledPackage, PreparedEnvironment, SpecState};
pub use paths::RootLayout;
pub use progress::{NoProgress, ProgressEvent, ProgressKind, ProgressReporter};
pub use python::{PythonProbe, discover_managed_python, environment_site_packages, probe_python};
pub use uv_backend::UvBackend;
pub use worker::block_on_provisioning;
