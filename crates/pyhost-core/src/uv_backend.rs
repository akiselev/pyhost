use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use clap::{CommandFactory, FromArgMatches};
use tokio::sync::Mutex;
use uv::commands::ExitStatus;
use uv::{GlobalInitialization, run as uv_run};
use uv_cli::Cli;
use uv_python::managed::ManagedPythonInstallations;

use crate::config::{EnvironmentSpec, SecurityPolicy};
use crate::error::{CoreError, Result};
use crate::progress::{ProgressEvent, ProgressKind, ProgressReporter};

const UV_REVISION: &str = "c430eb874eda3dc54ff2dd84822999e46e305f8f";

static UV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static UV_GLOBALS: OnceLock<std::result::Result<(), String>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct UvBackend {
    cache_dir: PathBuf,
    quiet: bool,
}

impl UvBackend {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            quiet: true,
        }
    }

    pub fn revision(&self) -> &'static str {
        UV_REVISION
    }

    pub fn with_quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    pub async fn install_managed_python(
        &self,
        version: &str,
        offline: bool,
        progress: &dyn ProgressReporter,
    ) -> Result<PathBuf> {
        // Resolve the same location that uv's Python-install command will use without mutating
        // process-wide environment variables. In particular, this honors a host-provided
        // UV_PYTHON_INSTALL_DIR but never sets or restores it from a library thread.
        let installations = ManagedPythonInstallations::from_settings(None)
            .map_err(anyhow::Error::from)?
            .init()
            .map_err(anyhow::Error::from)?;
        let install_root = installations.root().to_path_buf();
        progress.report(
            ProgressEvent::new(
                ProgressKind::InstallingPython,
                format!("Installing managed CPython {version}"),
            )
            .at(&install_root),
        );
        let mut args = self.common_args(offline);
        args.extend(os(["python", "install", version, "--no-bin"]));
        if cfg!(windows) {
            args.push("--no-registry".into());
        }
        self.run("installing Python", args).await?;
        Ok(install_root)
    }

    pub async fn create_venv(
        &self,
        base_python: &Path,
        target: &Path,
        offline: bool,
        progress: &dyn ProgressReporter,
    ) -> Result<()> {
        progress.report(
            ProgressEvent::new(
                ProgressKind::CreatingEnvironment,
                "Creating an isolated virtual environment",
            )
            .at(target),
        );
        let mut args = self.common_args(offline);
        args.push("venv".into());
        args.push(target.as_os_str().to_owned());
        args.push("--python".into());
        args.push(base_python.as_os_str().to_owned());
        args.push("--no-python-downloads".into());
        args.push("--clear".into());
        self.run("creating the virtual environment", args).await
    }

    pub async fn install_requirements(
        &self,
        environment_python: &Path,
        spec: &EnvironmentSpec,
        exclude_newer: Option<chrono::DateTime<chrono::Utc>>,
        progress: &dyn ProgressReporter,
    ) -> Result<()> {
        if spec.requirements.is_empty() {
            return Ok(());
        }
        progress.report(ProgressEvent::new(
            ProgressKind::ResolvingPackages,
            format!("Resolving {} requirement(s)", spec.requirements.len()),
        ));
        let mut args = self.common_args(spec.resolution.offline);
        args.extend(os(["pip", "install"]));
        args.push("--python".into());
        args.push(environment_python.as_os_str().to_owned());
        args.push("--index-strategy".into());
        args.push("first-index".into());

        append_security_args(&mut args, &spec.security, exclude_newer);
        if spec.resolution.allow_prereleases {
            args.extend(os(["--prerelease", "allow"]));
        }
        if spec.resolution.compile_bytecode {
            args.push("--compile-bytecode".into());
        }
        if spec.indexes.no_index {
            args.push("--no-index".into());
        } else {
            if let Some(index) = &spec.indexes.default_index {
                args.extend(os(["--index-url", index.as_str()]));
            }
            for index in &spec.indexes.extra_indexes {
                args.extend(os(["--extra-index-url", index.as_str()]));
            }
        }
        if spec.security.require_hashes {
            let requirements_file = environment_python
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| {
                    CoreError::InvalidConfiguration(format!(
                        "cannot determine environment root from {}",
                        environment_python.display()
                    ))
                })?
                .join(".pyhost-requirements.txt");
            write_hashed_requirements(&requirements_file, spec)?;
            args.push("--require-hashes".into());
            args.push("--requirement".into());
            args.push(requirements_file.into_os_string());
        } else {
            for requirement in &spec.requirements {
                args.push(requirement.requirement.as_str().into());
            }
        }

        progress.report(ProgressEvent::new(
            ProgressKind::InstallingPackages,
            "Installing resolved distributions",
        ));
        self.run("installing requirements", args).await
    }

    fn common_args(&self, offline: bool) -> Vec<OsString> {
        let mut args = vec![
            "uv".into(),
            "--no-config".into(),
            "--cache-dir".into(),
            self.cache_dir.as_os_str().to_owned(),
            "--no-progress".into(),
        ];
        if self.quiet {
            args.push("--quiet".into());
        }
        if offline {
            args.push("--offline".into());
        }
        args
    }

    async fn run(&self, phase: &'static str, args: Vec<OsString>) -> Result<()> {
        reject_ambient_uv_overrides()?;
        let lock = UV_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = lock.lock().await;

        let cli = parse_cli_without_environment(args)?;
        initialize_uv_globals()?;
        // The CLI entry point's `Initialize` mode installs its own global tracing subscriber,
        // which is not acceptable inside a host application. We initialize the small uv globals
        // it requires and always use `Reuse`, preserving the application's tracing setup.
        // Box the large uv future, as uv's own entry point does, to keep stack use bounded.
        let status = Box::pin(uv_run(cli, GlobalInitialization::Reuse))
            .await
            .map_err(|err| CoreError::UvCommand {
                phase,
                message: format!("{err:#}"),
            })?;
        match status {
            ExitStatus::Success => Ok(()),
            ExitStatus::Failure => Err(CoreError::UvCommand {
                phase,
                message: "uv rejected the requested operation".into(),
            }),
            ExitStatus::Error => Err(CoreError::UvCommand {
                phase,
                message: "uv reported an internal or environmental error".into(),
            }),
            ExitStatus::External(code) => Err(CoreError::UvCommand {
                phase,
                message: format!("an external build command exited with status {code}"),
            }),
        }
    }
}

/// Environment variables which uv reads outside Clap and which can alter provisioning semantics.
///
/// Clap-bound `UV_*` and `PIP_*` variables are removed from the generated command before parsing.
/// These remaining variables are read directly by `uv::run`, so accepting them would make the
/// persisted environment specification incomplete. `UV_PYTHON_INSTALL_DIR` is intentionally not
/// listed: it selects the managed interpreter store and is resolved explicitly by this adapter.
const DISALLOWED_AMBIENT_UV_OVERRIDES: &[&str] = &[
    "UV_WORKING_DIRECTORY",
    "UV_SKIP_WHEEL_FILENAME_CHECK",
    "UV_HIDE_BUILD_OUTPUT",
    "UV_PYTHON_INSTALL_BIN",
    "UV_PYTHON_INSTALL_REGISTRY",
    "UV_PYTHON_NO_REGISTRY",
    "UV_PYTHON_INSTALL_MIRROR",
    "UV_PYPY_INSTALL_MIRROR",
    "UV_PYTHON_DOWNLOADS_JSON_URL",
    "UV_LOG_CONTEXT",
    "UV_GIT_LFS",
    "UV_CUDA_DRIVER_VERSION",
    "UV_AMD_GPU_ARCHITECTURE",
    "UV_HTTP_TIMEOUT",
    "UV_REQUEST_TIMEOUT",
    "HTTP_TIMEOUT",
    "UV_UPLOAD_HTTP_TIMEOUT",
    "UV_HTTP_CONNECT_TIMEOUT",
    "UV_HTTP_RETRIES",
    "UV_CONCURRENT_DOWNLOADS",
    "UV_CONCURRENT_BUILDS",
    "UV_CONCURRENT_INSTALLS",
    "UV_FROZEN",
    "UV_LOCKED",
    "UV_OFFLINE",
    "UV_NO_SYNC",
    "UV_MANAGED_PYTHON",
    "UV_NO_MANAGED_PYTHON",
    "UV_NATIVE_TLS",
    "UV_SYSTEM_CERTS",
    "UV_PREVIEW",
    "UV_ISOLATED",
    "UV_NO_PROGRESS",
    "UV_NO_INSTALLER_METADATA",
    "UV_DEV",
    "UV_NO_DEV",
    "UV_SHOW_RESOLUTION",
    "UV_NO_EDITABLE",
    "UV_NO_INSTALL_PROJECT",
    "UV_NO_INSTALL_WORKSPACE",
    "UV_NO_INSTALL_LOCAL",
    "UV_ONLY_INSTALL_PROJECT",
    "UV_ONLY_INSTALL_WORKSPACE",
    "UV_ONLY_INSTALL_LOCAL",
    "UV_NO_ENV_FILE",
    "UV_NO_GROUP",
    "UV_NO_BINARY_PACKAGE",
    "UV_NO_BUILD_PACKAGE",
    "UV_NO_SOURCES_PACKAGE",
    "UV_VENV_SEED",
    "UV_VENV_CLEAR",
    "UV_VENV_RELOCATABLE",
    "UV_INIT_BARE",
    "UV_MALWARE_CHECK",
    "UV_MALWARE_CHECK_URL",
];

fn reject_ambient_uv_overrides() -> Result<()> {
    let present = DISALLOWED_AMBIENT_UV_OVERRIDES
        .iter()
        .copied()
        .filter(|name| std::env::var_os(name).is_some())
        .collect::<Vec<_>>();
    if present.is_empty() {
        return Ok(());
    }
    Err(CoreError::InvalidConfiguration(format!(
        "embedded uv refuses behavior-changing ambient environment variables: {}; express provisioning policy through PythonBuilder or remove them before startup",
        present.join(", ")
    )))
}

fn parse_cli_without_environment(args: Vec<OsString>) -> Result<Cli> {
    // uv's CLI derives many settings from UV_* and PIP_* variables. A library cannot safely
    // clear and restore process-wide environment variables while other host threads are running,
    // and allowing those values to participate would make the persisted spec incomplete. Strip
    // every clap environment binding from the generated command tree before parsing.
    let command = strip_environment_bindings(Cli::command());
    let matches = command
        .try_get_matches_from(args)
        .map_err(|error| CoreError::UvArguments(error.to_string()))?;
    Cli::from_arg_matches(&matches).map_err(|error| CoreError::UvArguments(error.to_string()))
}

fn strip_environment_bindings(command: clap::Command) -> clap::Command {
    command
        .mut_args(|argument| argument.env(None::<&'static str>))
        .mut_subcommands(strip_environment_bindings)
}

fn initialize_uv_globals() -> Result<()> {
    let state = UV_GLOBALS.get_or_init(|| {
        use uv_preview::{Preview, PreviewError};

        match uv_preview::set(Preview::default()) {
            Ok(()) => uv_preview::finalize().map_err(|error| error.to_string())?,
            Err(PreviewError::AlreadyFinalized) => {
                return Err(
                    "uv preview state was finalized before pyhost initialized; its effective configuration cannot be verified"
                        .to_owned(),
                );
            }
            Err(error) => return Err(error.to_string()),
        }

        let default_flags = uv_flags::EnvironmentFlags::default();
        if uv_flags::init(default_flags).is_err()
            && (uv_flags::contains(uv_flags::EnvironmentFlags::SKIP_WHEEL_FILENAME_CHECK)
                || uv_flags::contains(uv_flags::EnvironmentFlags::HIDE_BUILD_OUTPUT))
        {
            return Err(
                "uv environment flags were initialized with non-default behavior before pyhost"
                    .to_owned(),
            );
        }
        Ok(())
    });
    state.clone().map_err(|message| CoreError::UvCommand {
        phase: "initializing embedded uv",
        message,
    })
}

fn append_security_args(
    args: &mut Vec<OsString>,
    policy: &SecurityPolicy,
    exclude_newer: Option<chrono::DateTime<chrono::Utc>>,
) {
    if let Some(cutoff) = exclude_newer {
        args.push("--exclude-newer".into());
        args.push(cutoff.to_rfc3339().into());
    }
    if !policy.allow_source_distributions {
        args.extend(os(["--only-binary", ":all:"]));
    }
}

fn write_hashed_requirements(path: &Path, spec: &EnvironmentSpec) -> Result<()> {
    let mut contents = String::new();
    for requirement in &spec.requirements {
        contents.push_str(&requirement.requirement);
        for hash in &requirement.hashes {
            contents.push_str(" \\\n    --hash=");
            contents.push_str(hash);
        }
        contents.push('\n');
    }
    std::fs::write(path, contents).map_err(|error| CoreError::io(path, error))
}

fn os<const N: usize>(values: [&str; N]) -> impl Iterator<Item = OsString> {
    values.into_iter().map(OsString::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_override_list_is_unique_and_keeps_managed_store_configurable() {
        let mut names = DISALLOWED_AMBIENT_UV_OVERRIDES.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), DISALLOWED_AMBIENT_UV_OVERRIDES.len());
        assert!(!names.contains(&"UV_PYTHON_INSTALL_DIR"));
        assert!(names.contains(&"UV_WORKING_DIRECTORY"));
        assert!(names.contains(&"UV_NO_BINARY_PACKAGE"));
    }

    #[test]
    fn generated_uv_parser_ignores_environment_bindings() {
        fn assert_clean(command: &clap::Command) {
            assert!(
                command
                    .get_arguments()
                    .all(|argument| argument.get_env().is_none())
            );
            for subcommand in command.get_subcommands() {
                assert_clean(subcommand);
            }
        }

        let command = strip_environment_bindings(Cli::command());
        assert_clean(&command);
    }

    #[test]
    fn generated_uv_command_shapes_parse() {
        let cache = std::env::temp_dir().join("pyhost-parser-cache");
        let venv = std::env::temp_dir().join("pyhost-parser-venv");
        let python = if cfg!(windows) {
            "C:\\Python313\\python.exe"
        } else {
            "/opt/python/bin/python3"
        };

        for args in [
            vec![
                OsString::from("uv"),
                OsString::from("--no-config"),
                OsString::from("--cache-dir"),
                cache.as_os_str().to_owned(),
                OsString::from("--no-progress"),
                OsString::from("--quiet"),
                OsString::from("python"),
                OsString::from("install"),
                OsString::from("3.13"),
                OsString::from("--no-bin"),
            ],
            vec![
                OsString::from("uv"),
                OsString::from("--no-config"),
                OsString::from("--cache-dir"),
                cache.as_os_str().to_owned(),
                OsString::from("--no-progress"),
                OsString::from("--quiet"),
                OsString::from("venv"),
                venv.as_os_str().to_owned(),
                OsString::from("--python"),
                OsString::from(python),
                OsString::from("--no-python-downloads"),
                OsString::from("--clear"),
            ],
            vec![
                OsString::from("uv"),
                OsString::from("--no-config"),
                OsString::from("--cache-dir"),
                cache.as_os_str().to_owned(),
                OsString::from("--no-progress"),
                OsString::from("--quiet"),
                OsString::from("pip"),
                OsString::from("install"),
                OsString::from("--python"),
                OsString::from(python),
                OsString::from("--index-strategy"),
                OsString::from("first-index"),
                OsString::from("demo>=1"),
            ],
        ] {
            parse_cli_without_environment(args).expect("generated uv arguments must parse");
        }
    }

    #[test]
    fn security_flags_are_stable() {
        let mut args = Vec::new();
        let policy = SecurityPolicy {
            allow_source_distributions: false,
            ..SecurityPolicy::default()
        };
        append_security_args(&mut args, &policy, None);
        assert_eq!(
            args,
            vec![OsString::from("--only-binary"), OsString::from(":all:")]
        );
    }

    #[test]
    fn writes_structured_hashed_requirements() {
        let root = std::env::temp_dir().join(format!("pyhost-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("requirements.txt");
        let spec = EnvironmentSpec {
            application_id: "test".into(),
            requirements: vec![crate::config::RequirementSpec::with_hashes(
                "demo==1.0",
                [format!("sha256:{}", "ab".repeat(32))],
            )],
            indexes: crate::config::IndexConfiguration::default(),
            resolution: crate::config::ResolutionPolicy::default(),
            security: SecurityPolicy {
                require_hashes: true,
                ..SecurityPolicy::default()
            },
        };
        write_hashed_requirements(&path, &spec).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("demo==1.0 \\\n    --hash=sha256:"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pinned_uv_cli_accepts_generated_install_shape() {
        let args = [
            "uv",
            "--no-config",
            "--cache-dir",
            "cache",
            "--no-progress",
            "--quiet",
            "pip",
            "install",
            "--python",
            "environment-python",
            "--index-strategy",
            "first-index",
            "--exclude-newer",
            "2026-07-01T00:00:00Z",
            "--only-binary",
            ":all:",
            "--require-hashes",
            "--requirement",
            "requirements.txt",
        ];
        parse_cli_without_environment(args.into_iter().map(OsString::from).collect()).unwrap();
    }

    #[test]
    fn pinned_uv_cli_accepts_generated_venv_shape() {
        let args = [
            "uv",
            "--no-config",
            "--cache-dir",
            "cache",
            "--no-progress",
            "venv",
            "environment",
            "--python",
            "base-python",
            "--no-python-downloads",
            "--clear",
        ];
        parse_cli_without_environment(args.into_iter().map(OsString::from).collect()).unwrap();
    }
}
