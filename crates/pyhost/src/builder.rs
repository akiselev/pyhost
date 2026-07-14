use std::path::{Path, PathBuf};
use std::sync::Arc;

use pyhost_core::{
    EnvironmentManager, EnvironmentManifest, EnvironmentSpec, IndexConfiguration, NoProgress,
    ProgressEvent, ProgressReporter, PythonEnvironmentRequest, RequirementSpec, ResolutionPolicy,
    RootLayout, SecurityPolicy,
};
use serde::Deserialize;

use crate::error::{Error, Result};
use crate::runtime::{EmbeddedPython, initialize_runtime};

#[derive(Debug, Clone)]
pub enum PythonSource {
    /// Use the exact Python executable selected by PyO3's build script.
    BuildInterpreter,
    /// Use an explicit CPython executable. It must be ABI-compatible with linked PyO3.
    Executable(PathBuf),
    /// Discover a runtime copied beside the application by `cargo pyhost bundle`.
    Bundled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeOptions {
    pub isolated: bool,
    pub use_environment_variables: bool,
    pub install_signal_handlers: bool,
    pub user_site: bool,
    pub write_bytecode: bool,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            isolated: true,
            use_environment_variables: false,
            install_signal_handlers: false,
            user_site: false,
            write_bytecode: true,
        }
    }
}

#[derive(Clone)]
pub struct PythonBuilder {
    spec: EnvironmentSpec,
    source: PythonSource,
    root: Option<PathBuf>,
    runtime: RuntimeOptions,
    progress: Arc<dyn ProgressReporter>,
}

/// A fully provisioned environment which has not initialized CPython yet.
///
/// This type is useful for GUI and asynchronous applications that need downloads and package
/// installation off the main thread but want CPython's process-global initialization to happen on
/// a specific thread. Calling [`PreparedPython::initialize`] performs no package resolution.
pub struct PreparedPython {
    manifest: EnvironmentManifest,
    runtime: RuntimeOptions,
    progress: Arc<dyn ProgressReporter>,
}

impl std::fmt::Debug for PreparedPython {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPython")
            .field("environment", &self.manifest.environment_root)
            .field("python", &self.manifest.python_executable)
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

impl PreparedPython {
    /// Initialize CPython on the calling thread and return the process-global runtime handle.
    pub fn initialize(self) -> Result<EmbeddedPython> {
        self.progress.report(
            ProgressEvent::new(
                pyhost_core::ProgressKind::InitializingPython,
                "Initializing in-process CPython",
            )
            .at(&self.manifest.python_executable),
        );
        let runtime = initialize_runtime(self.manifest, self.runtime)?;
        self.progress.report(ProgressEvent::new(
            pyhost_core::ProgressKind::Ready,
            "Embedded Python is ready",
        ));
        Ok(runtime)
    }

    pub fn manifest(&self) -> &EnvironmentManifest {
        &self.manifest
    }
}

impl std::fmt::Debug for PythonBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PythonBuilder")
            .field("spec", &self.spec)
            .field("source", &self.source)
            .field("root", &self.root)
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

impl Default for PythonBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl PythonBuilder {
    pub fn new() -> Self {
        Self {
            spec: EnvironmentSpec {
                application_id: default_application_id(),
                requirements: Vec::new(),
                indexes: IndexConfiguration::default(),
                resolution: ResolutionPolicy::default(),
                security: SecurityPolicy::default(),
            },
            source: PythonSource::BuildInterpreter,
            root: None,
            runtime: RuntimeOptions::default(),
            progress: Arc::new(NoProgress),
        }
    }

    pub fn from_spec(spec: EnvironmentSpec) -> Self {
        Self {
            spec,
            ..Self::new()
        }
    }

    pub fn environment_spec(mut self, spec: EnvironmentSpec) -> Self {
        self.spec = spec;
        self
    }

    pub fn application_id(mut self, application_id: impl Into<String>) -> Self {
        self.spec.application_id = application_id.into();
        self
    }

    pub fn with_requirement_spec(mut self, requirement: RequirementSpec) -> Self {
        self.spec.requirements.push(requirement);
        self
    }

    pub fn with_requirement(mut self, requirement: impl Into<String>) -> Self {
        self.spec
            .requirements
            .push(RequirementSpec::new(requirement));
        self
    }

    pub fn with_requirements<I, S>(mut self, requirements: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.spec.requirements.extend(
            requirements
                .into_iter()
                .map(|requirement| RequirementSpec::new(requirement)),
        );
        self
    }

    /// Add a pinned requirement with one or more package hashes.
    ///
    /// Enable [`SecurityPolicy::require_hashes`] for the environment when using this method.
    pub fn with_hashed_requirement<I, S>(
        mut self,
        requirement: impl Into<String>,
        hashes: I,
    ) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.spec
            .requirements
            .push(RequirementSpec::with_hashes(requirement, hashes));
        self
    }

    pub fn indexes(mut self, indexes: IndexConfiguration) -> Self {
        self.spec.indexes = indexes;
        self
    }

    pub fn resolution_policy(mut self, policy: ResolutionPolicy) -> Self {
        self.spec.resolution = policy;
        self
    }

    pub fn security_policy(mut self, policy: SecurityPolicy) -> Self {
        self.spec.security = policy;
        self
    }

    pub fn environment_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = Some(root.into());
        self
    }

    pub fn python_source(mut self, source: PythonSource) -> Self {
        self.source = source;
        self
    }

    pub fn python_executable(mut self, executable: impl Into<PathBuf>) -> Self {
        self.source = PythonSource::Executable(executable.into());
        self
    }

    pub fn runtime_options(mut self, options: RuntimeOptions) -> Self {
        self.runtime = options;
        self
    }

    pub fn progress_reporter(mut self, reporter: Arc<dyn ProgressReporter>) -> Self {
        self.progress = reporter;
        self
    }

    pub fn with_progress<F>(mut self, reporter: F) -> Self
    where
        F: Fn(ProgressEvent) + Send + Sync + 'static,
    {
        self.progress = Arc::new(reporter);
        self
    }

    pub fn build(self) -> Result<EmbeddedPython> {
        self.prepare()?.initialize()
    }

    /// Provision the environment on a dedicated worker thread without initializing CPython.
    ///
    /// Keeping initialization after the worker joins ensures the common synchronous API records
    /// the caller as CPython's main thread rather than a short-lived provisioning thread.
    pub fn prepare(self) -> Result<PreparedPython> {
        self.prepare_blocking()
    }

    /// Provision and initialize after the asynchronous preparation task completes.
    ///
    /// Applications that require CPython initialization on a particular GUI/main thread should
    /// await [`PythonBuilder::prepare_async`] and move the resulting [`PreparedPython`] to that
    /// thread before calling [`PreparedPython::initialize`].
    pub async fn build_async(self) -> Result<EmbeddedPython> {
        self.prepare_async().await?.initialize()
    }

    /// Provision dependencies on Tokio's blocking pool without initializing CPython.
    pub async fn prepare_async(self) -> Result<PreparedPython> {
        tokio::task::spawn_blocking(move || self.prepare_blocking())
            .await
            .map_err(|_| Error::BuildThreadPanicked)?
    }

    fn prepare_blocking(self) -> Result<PreparedPython> {
        // uv requires a larger stack than Rust's spawned-thread default and a runtime whose
        // worker stacks match; the shared provisioning worker replicates uv's own entry point.
        pyhost_core::block_on_provisioning(move || self.prepare_inner())?
    }

    async fn prepare_inner(self) -> Result<PreparedPython> {
        // Validate before using application_id to derive any filesystem path.
        self.spec.validate()?;
        let base_python = absolute_path(resolve_python_source(&self.source)?)?;
        let root = match self.root {
            Some(root) => root,
            None => RootLayout::for_application(&self.spec.application_id)?
                .root()
                .to_path_buf(),
        };
        let root = absolute_path(root)?;
        let manager = EnvironmentManager::new(self.progress.clone());
        let prepared = manager
            .prepare(PythonEnvironmentRequest {
                spec: self.spec,
                base_python,
                root,
            })
            .await?;
        Ok(PreparedPython {
            manifest: prepared.manifest,
            runtime: self.runtime,
            progress: self.progress,
        })
    }
}

fn resolve_python_source(source: &PythonSource) -> Result<PathBuf> {
    match source {
        PythonSource::Executable(path) => Ok(path.clone()),
        PythonSource::BuildInterpreter => {
            if let Some(path) = bundled_python()? {
                return Ok(path);
            }
            if let Some(path) = option_env!("pyhost_LINKED_PYTHON_EXECUTABLE") {
                let path = PathBuf::from(path);
                if path.is_file() {
                    return Ok(path);
                }
            }
            Err(Error::LinkedPythonUnavailable)
        }
        PythonSource::Bundled => bundled_python()?.ok_or(Error::LinkedPythonUnavailable),
    }
}

#[derive(Deserialize)]
struct BundleMetadata {
    schema_version: u32,
    python_executable: PathBuf,
}

fn bundled_python() -> Result<Option<PathBuf>> {
    let executable = std::env::current_exe().map_err(|source| Error::Io {
        path: PathBuf::from("<current-executable>"),
        source,
    })?;
    let root = executable.parent().ok_or_else(|| Error::BundleMetadata {
        path: executable.clone(),
        message: "current executable has no parent directory".into(),
    })?;
    let metadata_path = root.join("pyhost-runtime.json");
    if metadata_path.is_file() {
        let bytes = std::fs::read(&metadata_path).map_err(|error| Error::BundleMetadata {
            path: metadata_path.clone(),
            message: error.to_string(),
        })?;
        let metadata: BundleMetadata =
            serde_json::from_slice(&bytes).map_err(|error| Error::BundleMetadata {
                path: metadata_path.clone(),
                message: error.to_string(),
            })?;
        if metadata.schema_version != 1 || !safe_relative_path(&metadata.python_executable) {
            return Err(Error::BundleMetadata {
                path: metadata_path,
                message: "unsupported schema or unsafe Python path".into(),
            });
        }
        let path = root.join(metadata.python_executable);
        if path.is_file() {
            let canonical_root =
                std::fs::canonicalize(root).map_err(|error| Error::BundleMetadata {
                    path: root.to_path_buf(),
                    message: error.to_string(),
                })?;
            let canonical_path =
                std::fs::canonicalize(&path).map_err(|error| Error::BundleMetadata {
                    path: path.clone(),
                    message: error.to_string(),
                })?;
            if canonical_path.starts_with(canonical_root) {
                return Ok(Some(path));
            }
            return Err(Error::BundleMetadata {
                path,
                message: "bundled Python executable resolves outside the application bundle".into(),
            });
        }
        return Err(Error::BundleMetadata {
            path,
            message: "bundled Python executable does not exist".into(),
        });
    }
    let candidates = if cfg!(windows) {
        vec![root.join("python").join("python.exe")]
    } else {
        vec![
            root.join("python").join("bin").join("python3"),
            root.join("python").join("bin").join("python"),
        ]
    };
    Ok(candidates.into_iter().find(|path| path.is_file()))
}

fn safe_relative_path(path: &Path) -> bool {
    use std::path::Component;

    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn default_application_id() -> String {
    let executable = std::env::current_exe().ok();
    let raw = executable
        .as_deref()
        .and_then(Path::file_stem)
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("pyhost-app");
    let sanitized = raw
        .chars()
        .take(128)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if sanitized.is_empty()
        || matches!(sanitized.as_str(), "." | "..")
        || is_windows_device_name(&sanitized)
        || sanitized.ends_with('.')
    {
        "pyhost-app".to_owned()
    } else {
        sanitized
    }
}

fn is_windows_device_name(value: &str) -> bool {
    let stem = value
        .split('.')
        .next()
        .unwrap_or(value)
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
}

fn absolute_path(path: PathBuf) -> Result<PathBuf> {
    std::path::absolute(&path).map_err(|source| Error::Io { path, source })
}
