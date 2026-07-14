use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{CoreError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequirementSpec {
    pub requirement: String,
    pub hashes: Vec<String>,
}

impl RequirementSpec {
    pub fn new(requirement: impl Into<String>) -> Self {
        Self {
            requirement: requirement.into(),
            hashes: Vec::new(),
        }
    }

    pub fn with_hashes<I, S>(requirement: impl Into<String>, hashes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            requirement: requirement.into(),
            hashes: hashes.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexConfiguration {
    pub default_index: Option<Url>,
    pub extra_indexes: Vec<Url>,
    pub no_index: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolutionPolicy {
    pub allow_prereleases: bool,
    pub refresh: bool,
    pub offline: bool,
    pub compile_bytecode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SecurityPolicy {
    /// Ignore distributions uploaded after this fixed timestamp.
    pub exclude_newer: Option<DateTime<Utc>>,
    /// Compute a fixed `exclude-newer` timestamp when a fresh environment is resolved.
    #[serde(with = "duration_option")]
    pub minimum_release_age: Option<Duration>,
    pub allow_source_distributions: bool,
    pub allow_vcs_requirements: bool,
    pub allow_direct_url_requirements: bool,
    pub require_https_indexes: bool,
    pub require_hashes: bool,
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self {
            exclude_newer: None,
            minimum_release_age: None,
            allow_source_distributions: true,
            allow_vcs_requirements: false,
            allow_direct_url_requirements: false,
            require_https_indexes: true,
            require_hashes: false,
        }
    }
}

impl SecurityPolicy {
    pub fn minimum_release_age(mut self, age: Duration) -> Self {
        self.minimum_release_age = Some(age);
        self
    }

    pub fn wheels_only(mut self) -> Self {
        self.allow_source_distributions = false;
        self
    }

    pub fn effective_exclude_newer(&self, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>> {
        if let Some(cutoff) = self.exclude_newer {
            return Ok(Some(cutoff));
        }
        let Some(age) = self.minimum_release_age else {
            return Ok(None);
        };
        let age = chrono::Duration::from_std(age).map_err(|_| {
            CoreError::InvalidConfiguration(
                "minimum_release_age is outside chrono's supported range".into(),
            )
        })?;
        now.checked_sub_signed(age).map(Some).ok_or_else(|| {
            CoreError::InvalidConfiguration(
                "minimum_release_age would place the package cutoff outside the supported timestamp range"
                    .into(),
            )
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvironmentSpec {
    pub application_id: String,
    pub requirements: Vec<RequirementSpec>,
    pub indexes: IndexConfiguration,
    pub resolution: ResolutionPolicy,
    pub security: SecurityPolicy,
}

impl EnvironmentSpec {
    pub fn validate(&self) -> Result<()> {
        if self.application_id.trim().is_empty() {
            return Err(CoreError::InvalidConfiguration(
                "application_id must not be empty".into(),
            ));
        }
        let application_id = self.application_id.trim();
        if application_id.len() > 128
            || matches!(application_id, "." | "..")
            || application_id.ends_with('.')
            || is_windows_device_name(application_id)
            || !application_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(CoreError::InvalidConfiguration(
                "application_id must be 1-128 ASCII letters, digits, dots, dashes, or underscores"
                    .into(),
            ));
        }
        if self.security.exclude_newer.is_some() && self.security.minimum_release_age.is_some() {
            return Err(CoreError::InvalidConfiguration(
                "exclude_newer and minimum_release_age are mutually exclusive".into(),
            ));
        }
        if self
            .security
            .minimum_release_age
            .is_some_and(|age| chrono::Duration::from_std(age).is_err())
        {
            return Err(CoreError::InvalidConfiguration(
                "minimum_release_age is outside chrono's supported range".into(),
            ));
        }

        for requirement in &self.requirements {
            let value = requirement.requirement.trim();
            if value.is_empty()
                || value.chars().any(|ch| matches!(ch, '\0' | '\n' | '\r'))
                || value.starts_with('-')
            {
                return Err(CoreError::InvalidConfiguration(format!(
                    "invalid requirement {:?}",
                    requirement.requirement
                )));
            }
            let lower = value.to_ascii_lowercase();
            let is_vcs = is_vcs_requirement(&lower);
            if !self.security.allow_vcs_requirements && is_vcs {
                return Err(CoreError::InvalidConfiguration(format!(
                    "VCS requirements are disabled: {}",
                    requirement.requirement
                )));
            }
            if !self.security.allow_direct_url_requirements
                && !is_vcs
                && is_direct_requirement(value)
            {
                return Err(CoreError::InvalidConfiguration(format!(
                    "direct URL requirements are disabled: {}",
                    requirement.requirement
                )));
            }
            for hash in &requirement.hashes {
                validate_hash(hash)?;
            }
        }

        if self.security.require_hashes {
            if self
                .requirements
                .iter()
                .any(|requirement| requirement.hashes.is_empty())
            {
                return Err(CoreError::InvalidConfiguration(
                    "require_hashes requires at least one hash for every requirement".into(),
                ));
            }
        } else if self
            .requirements
            .iter()
            .any(|requirement| !requirement.hashes.is_empty())
        {
            return Err(CoreError::InvalidConfiguration(
                "requirement hashes were supplied but SecurityPolicy::require_hashes is disabled"
                    .into(),
            ));
        }

        if self.indexes.no_index
            && (self.indexes.default_index.is_some() || !self.indexes.extra_indexes.is_empty())
        {
            return Err(CoreError::InvalidConfiguration(
                "no_index conflicts with configured indexes".into(),
            ));
        }

        if self.security.require_https_indexes {
            for index in self
                .indexes
                .default_index
                .iter()
                .chain(self.indexes.extra_indexes.iter())
            {
                if index.scheme() != "https" {
                    return Err(CoreError::InvalidConfiguration(format!(
                        "index must use HTTPS: {index}"
                    )));
                }
            }
        }
        for index in self
            .indexes
            .default_index
            .iter()
            .chain(self.indexes.extra_indexes.iter())
        {
            if index.cannot_be_a_base()
                || index.host_str().is_none()
                || !index.username().is_empty()
                || index.password().is_some()
                || index.query().is_some()
                || index.fragment().is_some()
            {
                return Err(CoreError::InvalidConfiguration(format!(
                    "index must be an absolute network URL without credentials, query strings, or fragments: {index}"
                )));
            }
        }

        Ok(())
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

fn validate_hash(hash: &str) -> Result<()> {
    let Some((algorithm, digest)) = hash.split_once(':') else {
        return Err(CoreError::InvalidConfiguration(format!(
            "invalid requirement hash {hash:?}; expected ALGORITHM:HEX"
        )));
    };
    let expected_hex_len = match algorithm.to_ascii_lowercase().as_str() {
        "sha256" => 64,
        "sha384" => 96,
        "sha512" => 128,
        _ => {
            return Err(CoreError::InvalidConfiguration(format!(
                "unsupported requirement hash algorithm {algorithm:?}; expected sha256, sha384, or sha512"
            )));
        }
    };
    if digest.len() != expected_hex_len || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CoreError::InvalidConfiguration(format!(
            "invalid requirement hash {hash:?}; expected {expected_hex_len} hexadecimal characters"
        )));
    }
    Ok(())
}

fn is_vcs_requirement(value: &str) -> bool {
    let lower = requirement_head(value).trim().to_ascii_lowercase();
    ["git+", "hg+", "svn+", "bzr+"].iter().any(|scheme| {
        lower.starts_with(scheme)
            || lower.contains(&format!("@ {scheme}"))
            || lower.contains(&format!("@{scheme}"))
    })
}

fn is_direct_requirement(value: &str) -> bool {
    let lower = requirement_head(value).trim().to_ascii_lowercase();
    if is_url_like(&lower) || is_path_like(&lower) {
        return true;
    }
    if let Some((_, target)) = lower.split_once('@') {
        let target = target.trim();
        if is_url_like(target) || is_path_like(target) {
            return true;
        }
    }

    lower.ends_with(".whl")
        || lower.ends_with(".zip")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tar.bz2")
}

fn is_url_like(value: &str) -> bool {
    ["http://", "https://", "file:"]
        .iter()
        .any(|prefix| value.starts_with(prefix))
        || Url::parse(value).is_ok()
}

fn is_path_like(value: &str) -> bool {
    value.starts_with("./")
        || value.starts_with("../")
        || value.starts_with('/')
        || value.starts_with("\\\\")
        || value.as_bytes().get(1) == Some(&b':')
        || value.contains('/')
        || value.contains('\\')
}

fn requirement_head(value: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' && quote.is_some() {
            escaped = true;
            continue;
        }
        if matches!(character, '\'' | '"') {
            if quote == Some(character) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(character);
            }
            continue;
        }
        if character == ';' && quote.is_none() {
            return &value[..index];
        }
    }
    value
}

#[derive(Debug, Clone)]
pub struct PythonEnvironmentRequest {
    pub spec: EnvironmentSpec,
    pub base_python: PathBuf,
    pub root: PathBuf,
}

mod duration_option {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct DurationRepr {
        secs: u64,
        nanos: u32,
    }

    pub fn serialize<S>(value: &Option<Duration>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        value
            .map(|duration| DurationRepr {
                secs: duration.as_secs(),
                nanos: duration.subsec_nanos(),
            })
            .serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Option::<DurationRepr>::deserialize(deserializer)?;
        value
            .map(|value| {
                if value.nanos >= 1_000_000_000 {
                    return Err(<D::Error as serde::de::Error>::custom(
                        "duration nanoseconds must be below one billion",
                    ));
                }
                Ok(Duration::new(value.secs, value.nanos))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(requirement: &str) -> EnvironmentSpec {
        EnvironmentSpec {
            application_id: "test-app".into(),
            requirements: vec![RequirementSpec::new(requirement)],
            indexes: IndexConfiguration::default(),
            resolution: ResolutionPolicy::default(),
            security: SecurityPolicy::default(),
        }
    }

    #[test]
    fn rejects_pep508_direct_urls_with_or_without_spaces() {
        assert!(
            spec("demo @ https://example.invalid/demo.whl")
                .validate()
                .is_err()
        );
        assert!(
            spec("demo@https://example.invalid/demo.whl")
                .validate()
                .is_err()
        );
    }

    #[test]
    fn rejects_bare_paths() {
        assert!(spec("../demo").validate().is_err());
        assert!(spec("/tmp/demo").validate().is_err());
        assert!(spec("C:\\demo").validate().is_err());
    }

    #[test]
    fn vcs_and_direct_url_policies_are_independent() {
        let mut value = spec("demo @ git+https://example.invalid/demo.git@v1");
        value.security.allow_vcs_requirements = true;
        assert!(value.validate().is_ok());

        value = spec("demo @ https://example.invalid/demo.whl");
        value.security.allow_direct_url_requirements = true;
        assert!(value.validate().is_ok());
    }

    #[test]
    fn permits_normal_markers_containing_at_sign_in_quoted_text() {
        // `@` is not meaningful inside this ordinary marker value and must not by itself turn a
        // registry requirement into a direct requirement.
        assert!(spec("demo>=1; platform_release == '@'").validate().is_ok());
        assert!(
            spec("demo>=1; platform_release == 'https://example.invalid/path'")
                .validate()
                .is_ok()
        );
    }

    #[test]
    fn rejects_bare_distribution_files() {
        assert!(spec("demo-1.0-py3-none-any.whl").validate().is_err());
        assert!(spec("packages/demo.tar.gz").validate().is_err());
    }

    #[test]
    fn minimum_age_becomes_a_fixed_cutoff() {
        let now = DateTime::parse_from_rfc3339("2026-07-13T19:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let policy = SecurityPolicy::default().minimum_release_age(Duration::from_secs(86_400));
        assert_eq!(
            policy.effective_exclude_newer(now).unwrap().unwrap(),
            now - chrono::Duration::days(1)
        );
    }

    #[test]
    fn rejects_conflicting_release_cutoff_modes() {
        let mut value = spec("demo");
        value.security.exclude_newer = Some(Utc::now());
        value.security.minimum_release_age = Some(Duration::from_secs(60));
        assert!(value.validate().is_err());
    }

    #[test]
    fn minimum_age_overflow_is_an_error() {
        let policy = SecurityPolicy::default().minimum_release_age(Duration::MAX);
        assert!(policy.effective_exclude_newer(Utc::now()).is_err());
    }

    #[test]
    fn duration_serialization_preserves_sub_millisecond_precision() {
        let mut value = spec("demo");
        value.security.minimum_release_age = Some(Duration::new(1, 123));
        let encoded = serde_json::to_vec(&value).unwrap();
        let decoded: EnvironmentSpec = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            decoded.security.minimum_release_age,
            Some(Duration::new(1, 123))
        );
    }

    #[test]
    fn hash_policy_requires_structured_hashes_for_every_requirement() {
        let mut value = spec("demo==1.0");
        value.security.require_hashes = true;
        assert!(value.validate().is_err());

        value.requirements[0].hashes = vec![format!("sha256:{}", "ab".repeat(32))];
        assert!(value.validate().is_ok());
    }

    #[test]
    fn rejects_index_credentials_that_would_leak_into_manifests() {
        let mut value = spec("demo");
        value.indexes.default_index =
            Some(Url::parse("https://user:secret@example.invalid/simple").unwrap());
        assert!(value.validate().is_err());
    }

    #[test]
    fn rejects_unsafe_application_ids() {
        let mut value = spec("demo");
        for invalid in [
            "..",
            "contains space",
            "name:stream",
            "a/b",
            "emoji-🐍",
            "CON",
            "com1.log",
            "trailing.",
        ] {
            value.application_id = invalid.into();
            assert!(value.validate().is_err(), "{invalid:?} should be rejected");
        }
    }

    #[test]
    fn rejects_weak_or_malformed_hashes() {
        let mut value = spec("demo==1.0");
        value.security.require_hashes = true;
        value.requirements[0].hashes = vec![format!("md5:{}", "ab".repeat(16))];
        assert!(value.validate().is_err());
        value.requirements[0].hashes = vec![format!("sha256:{}", "ab".repeat(31))];
        assert!(value.validate().is_err());
    }
}
