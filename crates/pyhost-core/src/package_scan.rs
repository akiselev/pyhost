use std::path::Path;

use crate::error::{CoreError, Result};
use crate::manifest::InstalledPackage;

pub fn scan_installed_packages(
    site_packages: &[std::path::PathBuf],
) -> Result<Vec<InstalledPackage>> {
    let mut packages = Vec::new();
    for site in site_packages {
        let entries = std::fs::read_dir(site).map_err(|err| CoreError::io(site, err))?;
        for entry in entries {
            let entry = entry.map_err(|err| CoreError::io(site, err))?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if !path.is_dir() || !name.ends_with(".dist-info") {
                continue;
            }
            let metadata = path.join("METADATA");
            if !metadata.is_file() {
                continue;
            }
            let text =
                std::fs::read_to_string(&metadata).map_err(|err| CoreError::io(&metadata, err))?;
            let package_name = header(&text, "Name").unwrap_or_else(|| {
                name.trim_end_matches(".dist-info")
                    .split('-')
                    .next()
                    .unwrap_or(name)
                    .to_owned()
            });
            let version = header(&text, "Version").unwrap_or_else(|| "unknown".to_owned());
            packages.push(InstalledPackage {
                name: package_name,
                version,
                dist_info: relative_or_original(site, &path),
            });
        }
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));
    Ok(packages)
}

fn header(text: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}:");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn relative_or_original(base: &Path, path: &Path) -> std::path::PathBuf {
    path.strip_prefix(base).unwrap_or(path).to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_distribution_metadata() {
        let root = std::env::temp_dir().join(format!("pyhost-scan-{}", uuid::Uuid::new_v4()));
        let dist = root.join("demo-1.2.3.dist-info");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(
            dist.join("METADATA"),
            "Metadata-Version: 2.3\nName: demo-package\nVersion: 1.2.3\n",
        )
        .unwrap();

        let packages = scan_installed_packages(std::slice::from_ref(&root)).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "demo-package");
        assert_eq!(packages[0].version, "1.2.3");
        assert_eq!(packages[0].dist_info, Path::new("demo-1.2.3.dist-info"));

        let _ = std::fs::remove_dir_all(root);
    }
}
