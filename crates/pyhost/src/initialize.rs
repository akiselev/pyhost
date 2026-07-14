use std::ffi::{CStr, CString};
use std::mem::MaybeUninit;
use std::path::Path;

use pyo3::ffi;

use crate::builder::RuntimeOptions;
use crate::error::{Error, Result};
use pyhost_core::EnvironmentManifest;

pub(crate) unsafe fn initialize_cpython(
    manifest: &EnvironmentManifest,
    options: &RuntimeOptions,
) -> Result<()> {
    let environment_python = &manifest.python_executable;
    debug_assert_eq!(
        // SAFETY: caller serializes initialization and has already checked this state.
        unsafe { ffi::Py_IsInitialized() },
        0
    );

    let mut uninit = MaybeUninit::<ffi::PyConfig>::uninit();
    // SAFETY: CPython initializes every field in the provided PyConfig. Use CPython's
    // isolated defaults rather than trying to reconstruct them field-by-field.
    unsafe {
        if options.isolated {
            ffi::PyConfig_InitIsolatedConfig(uninit.as_mut_ptr());
        } else {
            ffi::PyConfig_InitPythonConfig(uninit.as_mut_ptr());
        }
    };
    // SAFETY: initialized by PyConfig_InitPythonConfig above.
    let mut config = unsafe { uninit.assume_init() };
    config.isolated = options.isolated as i32;
    config.use_environment = options.use_environment_variables as i32;
    config.install_signal_handlers = options.install_signal_handlers as i32;
    config.user_site_directory = options.user_site as i32;
    config.write_bytecode = options.write_bytecode as i32;
    config.site_import = 1;
    config.parse_argv = 0;

    let result = (|| {
        set_path(&mut config, |cfg| &mut cfg.program_name, environment_python)?;
        set_path(&mut config, |cfg| &mut cfg.executable, environment_python)?;
        set_path(
            &mut config,
            |cfg| &mut cfg.base_executable,
            &manifest.base_python.executable,
        )?;
        set_argv(&mut config, environment_python)?;
        // SAFETY: config is initialized, owned by this function, and all pointers were
        // allocated through CPython's PyConfig setters.
        let status = unsafe { ffi::Py_InitializeFromConfig(&config) };
        check_status(status)?;
        // SAFETY: Py_InitializeFromConfig returns with the current thread attached.
        unsafe { ffi::PyEval_SaveThread() };
        Ok(())
    })();

    // SAFETY: config was initialized by CPython and must be cleared exactly once.
    unsafe { ffi::PyConfig_Clear(&mut config) };
    result
}

fn set_argv(config: &mut ffi::PyConfig, executable: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<libc::wchar_t> = executable
            .as_os_str()
            .encode_wide()
            .map(|v| v as libc::wchar_t)
            .chain(std::iter::once(0))
            .collect();
        let mut items = [wide.as_ptr()];
        // SAFETY: pointers remain valid for the call; CPython copies the strings.
        let status = unsafe { ffi::PyConfig_SetArgv(config, 1, items.as_mut_ptr()) };
        check_status(status)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        let value = CString::new(executable.as_os_str().as_bytes())?;
        let mut items = [value.as_ptr()];
        // SAFETY: pointers remain valid for the call; CPython copies the strings.
        let status = unsafe { ffi::PyConfig_SetBytesArgv(config, 1, items.as_mut_ptr()) };
        check_status(status)
    }
}

fn set_path(
    config: &mut ffi::PyConfig,
    field: impl FnOnce(&mut ffi::PyConfig) -> &mut *mut libc::wchar_t,
    path: &Path,
) -> Result<()> {
    let target = field(config) as *mut *mut libc::wchar_t;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<libc::wchar_t> = path
            .as_os_str()
            .encode_wide()
            .map(|v| v as libc::wchar_t)
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: CPython copies the NUL-terminated string into config-owned memory.
        let status = unsafe { ffi::PyConfig_SetString(config, target, wide.as_ptr()) };
        check_status(status)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        let value = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: CPython decodes and copies the NUL-terminated byte string.
        let status = unsafe { ffi::PyConfig_SetBytesString(config, target, value.as_ptr()) };
        check_status(status)
    }
}

fn check_status(status: ffi::PyStatus) -> Result<()> {
    // SAFETY: pure status predicates accept a by-value PyStatus.
    if unsafe { ffi::PyStatus_Exception(status) } == 0 {
        return Ok(());
    }
    let message = if !status.err_msg.is_null() {
        // SAFETY: CPython guarantees err_msg is NUL-terminated while status is live.
        unsafe { CStr::from_ptr(status.err_msg) }
            .to_string_lossy()
            .into_owned()
    } else if unsafe { ffi::PyStatus_IsExit(status) } != 0 {
        format!(
            "CPython requested process exit with code {}",
            status.exitcode
        )
    } else {
        "unknown CPython initialization failure".to_owned()
    };
    Err(Error::Initialization(message))
}
