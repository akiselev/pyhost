use std::fs::OpenOptions;
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use fs2::FileExt;
use serde::Serialize;

use crate::config::PythonEnvironmentRequest;
use crate::error::{CoreError, Result};
use crate::manifest::{EnvironmentManifest, PreparedEnvironment, SpecState};
use crate::package_scan::scan_installed_packages;
use crate::paths::RootLayout;
use crate::progress::{NoProgress, ProgressEvent, ProgressKind, ProgressReporter};
use crate::python::{environment_python, environment_site_packages, probe_python};
use crate::util::{digest_json, read_json, write_json_atomic};
use crate::uv_backend::UvBackend;

#[derive(Clone)]
pub struct EnvironmentManager {
    progress: Arc<dyn ProgressReporter>,
}

impl std::fmt::Debug for EnvironmentManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvironmentManager").finish_non_exhaustive()
    }
}

impl Default for EnvironmentManager {
    fn default() -> Self {
        Self {
            progress: Arc::new(NoProgress),
        }
    }
}

impl EnvironmentManager {
    pub fn new(progress: Arc<dyn ProgressReporter>) -> Self {
        Self { progress }
    }

    pub async fn prepare(&self, request: PythonEnvironmentRequest) -> Result<PreparedEnvironment> {
        self.progress.report(ProgressEvent::new(
            ProgressKind::Validating,
            "Validating embedded Python configuration",
        ));
        request.spec.validate()?;
        if !request.base_python.is_file() {
            return Err(CoreError::PythonNotFound(request.base_python));
        }

        let layout = RootLayout::new(&request.root);
        layout.ensure()?;
        let base_probe = probe_python(&request.base_python)?;
        if base_probe.implementation != "CPython" {
            return Err(CoreError::InvalidConfiguration(format!(
                "only CPython can be embedded through PyO3; got {}",
                base_probe.implementation
            )));
        }

        // `refresh` and `offline` control this provisioning attempt; they do not describe the
        // resulting Python environment. Excluding them from the stable spec means an explicit
        // refresh advances the same state pointer, and a later ordinary build reuses that newly
        // resolved generation instead of falling back to a pre-refresh environment.
        let mut persistent_spec = request.spec.clone();
        persistent_spec.resolution.refresh = false;
        persistent_spec.resolution.offline = false;

        #[derive(Serialize)]
        struct StableSpec<'a> {
            spec: &'a crate::config::EnvironmentSpec,
            python_executable: &'a Path,
            python_version: &'a str,
            python_soabi: &'a Option<String>,
            gil_disabled: bool,
            pointer_width: u32,
        }
        let spec_digest = digest_json(&StableSpec {
            spec: &persistent_spec,
            python_executable: &base_probe.executable,
            python_version: &base_probe.version,
            python_soabi: &base_probe.soabi,
            gil_disabled: base_probe.gil_disabled,
            pointer_width: base_probe.pointer_width,
        })?;
        let state_path = layout.states().join(format!("{spec_digest}.json"));
        let lock_path = layout.locks().join(format!("{spec_digest}.lock"));
        self.progress.report(
            ProgressEvent::new(ProgressKind::AcquiringLock, "Acquiring environment lock")
                .at(&lock_path),
        );
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|err| CoreError::io(&lock_path, err))?;
        FileExt::lock_exclusive(&lock).map_err(|err| CoreError::io(&lock_path, err))?;

        if !request.spec.resolution.refresh
            && let Some(existing) = load_existing(
                &state_path,
                &layout,
                &spec_digest,
                &persistent_spec,
                &base_probe,
            )?
        {
            self.progress.report(
                ProgressEvent::new(
                    ProgressKind::ReusingEnvironment,
                    "Reusing the immutable resolved environment",
                )
                .at(&existing.manifest.environment_root),
            );
            return Ok(existing);
        }

        let resolved_at = Utc::now();
        let exclude_newer = request.spec.security.effective_exclude_newer(resolved_at)?;
        #[derive(Serialize)]
        struct Generation<'a> {
            spec_digest: &'a str,
            exclude_newer: &'a Option<chrono::DateTime<Utc>>,
            base_executable: &'a Path,
            base_version: &'a str,
            /// Every newly materialized environment receives a unique immutable generation ID.
            /// Reuse happens through the validated spec-state pointer above. If files are deleted
            /// or state is corrupt, a subsequent resolution must not silently repopulate the same
            /// generation path with potentially different package artifacts.
            generation_nonce: uuid::Uuid,
        }
        let generation_digest = digest_json(&Generation {
            spec_digest: &spec_digest,
            exclude_newer: &exclude_newer,
            base_executable: &base_probe.executable,
            base_version: &base_probe.version,
            generation_nonce: uuid::Uuid::new_v4(),
        })?;
        let environment_root = layout.environments().join(&generation_digest);
        let manifest_path = layout.manifests().join(format!("{generation_digest}.json"));

        if environment_root.exists() {
            std::fs::remove_dir_all(&environment_root)
                .map_err(|err| CoreError::io(&environment_root, err))?;
        }
        if manifest_path.exists() {
            std::fs::remove_file(&manifest_path)
                .map_err(|err| CoreError::io(&manifest_path, err))?;
        }
        let backend = UvBackend::new(layout.cache());
        let incomplete_marker = layout
            .environments()
            .join(format!(".{generation_digest}.incomplete"));
        std::fs::write(&incomplete_marker, b"environment is not committed\n")
            .map_err(|error| CoreError::io(&incomplete_marker, error))?;
        let result = async {
            backend
                .create_venv(
                    &request.base_python,
                    &environment_root,
                    request.spec.resolution.offline,
                    self.progress.as_ref(),
                )
                .await?;
            let python_executable = environment_python(&environment_root);
            backend
                .install_requirements(
                    &python_executable,
                    &request.spec,
                    exclude_newer,
                    self.progress.as_ref(),
                )
                .await?;

            self.progress.report(
                ProgressEvent::new(
                    ProgressKind::InspectingEnvironment,
                    "Inspecting installed distributions",
                )
                .at(&environment_root),
            );
            let site_packages = environment_site_packages(&python_executable)?;
            let installed_packages = scan_installed_packages(&site_packages)?;

            self.progress.report(
                ProgressEvent::new(
                    ProgressKind::CommittingEnvironment,
                    "Publishing immutable environment generation",
                )
                .at(&environment_root),
            );
            let python_executable = environment_python(&environment_root);
            let site_packages = environment_site_packages(&python_executable)?;
            let manifest = EnvironmentManifest {
                schema_version: 1,
                spec_digest: spec_digest.clone(),
                generation_digest: generation_digest.clone(),
                created_at: Utc::now(),
                resolved_at,
                exclude_newer,
                spec: persistent_spec,
                base_python: base_probe.clone(),
                environment_root: environment_root.clone(),
                python_executable,
                site_packages,
                installed_packages,
                uv_revision: backend.revision().to_owned(),
            };
            write_json_atomic(&manifest_path, &manifest)?;
            std::fs::remove_file(&incomplete_marker)
                .map_err(|error| CoreError::io(&incomplete_marker, error))?;
            let state = SpecState {
                schema_version: 1,
                spec_digest,
                generation_digest,
                manifest_path: manifest_path.clone(),
                updated_at: Utc::now(),
            };
            write_json_atomic(&state_path, &state)?;
            Ok(PreparedEnvironment { manifest })
        }
        .await;

        if result.is_err() && environment_root.exists() {
            let _ = std::fs::remove_dir_all(&environment_root);
            let _ = std::fs::remove_file(&manifest_path);
        }
        if result.is_err() {
            let _ = std::fs::remove_file(&incomplete_marker);
        }
        result
    }
}

fn load_existing(
    state_path: &Path,
    layout: &RootLayout,
    expected_spec_digest: &str,
    expected_spec: &crate::config::EnvironmentSpec,
    expected_base_python: &crate::python::PythonProbe,
) -> Result<Option<PreparedEnvironment>> {
    if !state_path.is_file() {
        return Ok(None);
    }
    let state: SpecState = match read_json(state_path) {
        Ok(state) => state,
        Err(_) => return Ok(None),
    };
    if state.schema_version != 1
        || state.spec_digest != expected_spec_digest
        || state.manifest_path
            != layout
                .manifests()
                .join(format!("{}.json", state.generation_digest))
    {
        return Ok(None);
    }
    if !state.manifest_path.is_file() {
        return Ok(None);
    }
    let manifest: EnvironmentManifest = match read_json(&state.manifest_path) {
        Ok(manifest) => manifest,
        Err(_) => return Ok(None),
    };
    Ok(manifest_valid(
        &manifest,
        layout,
        expected_spec_digest,
        &state.generation_digest,
        expected_spec,
        expected_base_python,
    )
    .then_some(PreparedEnvironment { manifest }))
}

fn manifest_valid(
    manifest: &EnvironmentManifest,
    layout: &RootLayout,
    expected_spec_digest: &str,
    expected_generation_digest: &str,
    expected_spec: &crate::config::EnvironmentSpec,
    expected_base_python: &crate::python::PythonProbe,
) -> bool {
    let expected_root = layout.environments().join(expected_generation_digest);
    let incomplete_marker = layout
        .environments()
        .join(format!(".{expected_generation_digest}.incomplete"));
    manifest.schema_version == 1
        && manifest.spec_digest == expected_spec_digest
        && manifest.generation_digest == expected_generation_digest
        && &manifest.spec == expected_spec
        && &manifest.base_python == expected_base_python
        && manifest.base_python.executable.is_file()
        && manifest.environment_root == expected_root
        && manifest.environment_root.is_dir()
        && !incomplete_marker.exists()
        && manifest.python_executable.is_file()
        && manifest
            .python_executable
            .starts_with(&manifest.environment_root)
        && manifest.site_packages.iter().all(|site_packages| {
            site_packages.is_dir() && site_packages.starts_with(&manifest.environment_root)
        })
}
