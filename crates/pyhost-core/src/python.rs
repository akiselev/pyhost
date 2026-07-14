use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PythonProbe {
    pub executable: PathBuf,
    pub version: String,
    pub implementation: String,
    pub prefix: PathBuf,
    pub base_prefix: PathBuf,
    pub stdlib: Option<PathBuf>,
    pub purelib: Option<PathBuf>,
    pub platlib: Option<PathBuf>,
    pub libdir: Option<PathBuf>,
    pub soabi: Option<String>,
    pub gil_disabled: bool,
    pub pointer_width: u32,
}

pub fn probe_python(executable: &Path) -> Result<PythonProbe> {
    if !executable.is_file() {
        return Err(CoreError::PythonNotFound(executable.to_path_buf()));
    }
    const SCRIPT: &str = r#"
import json, platform, struct, sys, sysconfig
paths = sysconfig.get_paths()
print(json.dumps({
  "version": platform.python_version(),
  "implementation": platform.python_implementation(),
  "prefix": sys.prefix,
  "base_prefix": getattr(sys, "base_prefix", sys.prefix),
  "stdlib": paths.get("stdlib"),
  "purelib": paths.get("purelib"),
  "platlib": paths.get("platlib"),
  "libdir": sysconfig.get_config_var("LIBDIR"),
  "soabi": sysconfig.get_config_var("SOABI"),
  "gil_disabled": bool(sysconfig.get_config_var("Py_GIL_DISABLED") or 0),
  "pointer_width": struct.calcsize("P") * 8,
}))
"#;
    let output = Command::new(executable)
        .args(["-I", "-S", "-c", SCRIPT])
        .output()
        .map_err(|err| CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: err.to_string(),
        })?;
    if !output.status.success() {
        return Err(CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }

    #[derive(Deserialize)]
    struct RawProbe {
        version: String,
        implementation: String,
        prefix: PathBuf,
        base_prefix: PathBuf,
        stdlib: Option<PathBuf>,
        purelib: Option<PathBuf>,
        platlib: Option<PathBuf>,
        libdir: Option<PathBuf>,
        soabi: Option<String>,
        gil_disabled: bool,
        pointer_width: u32,
    }
    let raw: RawProbe =
        serde_json::from_slice(&output.stdout).map_err(|err| CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: format!("invalid probe output: {err}"),
        })?;

    Ok(PythonProbe {
        executable: executable.to_path_buf(),
        version: raw.version,
        implementation: raw.implementation,
        prefix: raw.prefix,
        base_prefix: raw.base_prefix,
        stdlib: raw.stdlib,
        purelib: raw.purelib,
        platlib: raw.platlib,
        libdir: raw.libdir,
        soabi: raw.soabi,
        gil_disabled: raw.gil_disabled,
        pointer_width: raw.pointer_width,
    })
}

pub fn discover_managed_python(root: &Path, version: &str) -> Result<PathBuf> {
    let requested = version.trim_start_matches("cpython-");
    let mut candidates = Vec::new();
    for entry in WalkDir::new(root).max_depth(6).follow_links(false) {
        let entry = match entry {
            Ok(entry) if entry.file_type().is_file() => entry,
            _ => continue,
        };
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let looks_like_python = if cfg!(windows) {
            name == "python.exe"
        } else {
            name == "python" || name.starts_with("python3")
        };
        if looks_like_python {
            candidates.push(entry.into_path());
        }
    }
    candidates.sort();
    candidates.dedup();

    let mut matches = Vec::new();
    for candidate in candidates {
        if let Ok(probe) = probe_python(&candidate)
            && probe.implementation == "CPython"
            && version_matches(requested, &probe.version)
        {
            matches.push((version_key(&probe.version), candidate));
        }
    }

    matches.sort_by(|(left_version, left_path), (right_version, right_path)| {
        left_version
            .cmp(right_version)
            .then_with(|| left_path.cmp(right_path))
    });
    if let Some((_, candidate)) = matches.pop() {
        return Ok(candidate);
    }

    Err(CoreError::PythonNotFound(root.to_path_buf()))
}

fn version_matches(requested: &str, candidate: &str) -> bool {
    let Some(requested) = numeric_version(requested) else {
        return false;
    };
    let Some(candidate) = numeric_version(candidate) else {
        return false;
    };
    requested.len() <= candidate.len()
        && requested
            .iter()
            .zip(candidate.iter())
            .all(|(requested, candidate)| requested == candidate)
}

fn version_key(version: &str) -> Vec<u32> {
    numeric_version(version).unwrap_or_default()
}

fn numeric_version(version: &str) -> Option<Vec<u32>> {
    let components = version
        .split('.')
        .map(str::parse::<u32>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    (!components.is_empty()).then_some(components)
}

pub fn environment_python(root: &Path) -> PathBuf {
    if cfg!(windows) {
        root.join("Scripts").join("python.exe")
    } else {
        root.join("bin").join("python")
    }
}

pub fn environment_site_packages(executable: &Path) -> Result<Vec<PathBuf>> {
    const SCRIPT: &str = r#"
import json, sysconfig
paths = sysconfig.get_paths()
print(json.dumps([paths.get('purelib'), paths.get('platlib')]))
"#;
    let output = Command::new(executable)
        .args(["-I", "-c", SCRIPT])
        .output()
        .map_err(|error| CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: error.to_string(),
        })?;
    if !output.status.success() {
        return Err(CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let raw: Vec<Option<PathBuf>> =
        serde_json::from_slice(&output.stdout).map_err(|error| CoreError::PythonProbe {
            path: executable.to_path_buf(),
            message: format!("invalid site-packages probe output: {error}"),
        })?;
    let mut paths = raw
        .into_iter()
        .flatten()
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minor_requests_match_patch_versions() {
        assert!(version_matches("3.13", "3.13.7"));
        assert!(!version_matches("3.13", "3.14.0"));
    }

    #[test]
    fn exact_patch_requests_do_not_float() {
        assert!(version_matches("3.13.7", "3.13.7"));
        assert!(!version_matches("3.13.7", "3.13.8"));
    }

    #[test]
    fn semantic_version_order_beats_lexical_order() {
        assert!(version_key("3.13.10") > version_key("3.13.9"));
    }
}
