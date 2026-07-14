use std::io::Write;
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{CoreError, Result};

pub fn digest_json<T: Serialize>(value: &T) -> Result<String> {
    let bytes = serde_json::to_vec(value)?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    Ok(hex::encode(hash.finalize()))
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        CoreError::InvalidConfiguration(format!("path has no parent: {}", path.display()))
    })?;
    std::fs::create_dir_all(parent).map_err(|err| CoreError::io(parent, err))?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|v| v.to_str()).unwrap_or("state"),
        uuid::Uuid::new_v4()
    ));
    let data = serde_json::to_vec_pretty(value)?;
    let mut file = std::fs::File::create(&temp).map_err(|err| CoreError::io(&temp, err))?;
    file.write_all(&data)
        .map_err(|err| CoreError::io(&temp, err))?;
    file.sync_all().map_err(|err| CoreError::io(&temp, err))?;
    drop(file);
    replace_file(&temp, path)?;
    sync_directory(parent)?;
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let data = std::fs::read(path).map_err(|err| CoreError::io(path, err))?;
    Ok(serde_json::from_slice(&data)?)
}

#[cfg(not(windows))]
fn replace_file(source: &Path, target: &Path) -> Result<()> {
    std::fs::rename(source, target).map_err(|error| CoreError::io(target, error))
}

#[cfg(windows)]
fn replace_file(source: &Path, target: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let target_wide = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: both paths are NUL-terminated UTF-16 buffers which remain live for the call.
    let replaced = unsafe {
        MoveFileExW(
            source.as_ptr(),
            target_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        Err(CoreError::io(target, std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<()> {
    let directory = std::fs::File::open(path).map_err(|error| CoreError::io(path, error))?;
    directory
        .sync_all()
        .map_err(|error| CoreError::io(path, error))
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> Result<()> {
    // MoveFileExW uses WRITE_THROUGH for replacement. Flushing a directory handle itself requires
    // additional platform-specific access flags; state indexes remain reconstructable.
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
    struct Value {
        revision: u32,
    }

    #[test]
    fn atomic_json_replaces_existing_state() {
        let root = std::env::temp_dir().join(format!("pyhost-json-{}", uuid::Uuid::new_v4()));
        let path = root.join("state.json");
        write_json_atomic(&path, &Value { revision: 1 }).unwrap();
        write_json_atomic(&path, &Value { revision: 2 }).unwrap();
        assert_eq!(read_json::<Value>(&path).unwrap(), Value { revision: 2 });
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn digest_is_stable_for_the_same_serialized_value() {
        let value = Value { revision: 7 };
        assert_eq!(digest_json(&value).unwrap(), digest_json(&value).unwrap());
    }
}
