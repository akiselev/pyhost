use std::process::Command;

fn main() {
    pyo3_build_config::use_pyo3_cfgs();
    pyo3_build_config::add_libpython_rpath_link_args();
    pyo3_build_config::add_python_framework_link_args();

    let config = pyo3_build_config::get();
    println!(
        "cargo:rustc-env=pyhost_LINKED_PYTHON_VERSION={}",
        config.version()
    );
    println!(
        "cargo:rustc-env=pyhost_LINKED_PYTHON_IMPLEMENTATION={:?}",
        config.implementation()
    );
    if let Some(executable) = config.executable() {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_EXECUTABLE={executable}");
        emit_runtime_fingerprint(executable);
    }
    if let Some(lib_dir) = config.lib_dir() {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_LIB_DIR={lib_dir}");
    }
    if let Some(pointer_width) = config.pointer_width() {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_POINTER_WIDTH={pointer_width}");
    }
}

fn emit_runtime_fingerprint(executable: &str) {
    const SCRIPT: &str = r#"
import platform, sysconfig
print(platform.python_version())
print(sysconfig.get_config_var('SOABI') or '')
print(1 if (sysconfig.get_config_var('Py_GIL_DISABLED') or 0) else 0)
"#;
    let output = match Command::new(executable)
        .args(["-I", "-S", "-c", SCRIPT])
        .output()
    {
        Ok(output) if output.status.success() => output,
        Ok(output) => {
            println!(
                "cargo:warning=unable to fingerprint the linked Python: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            return;
        }
        Err(error) => {
            // Cross-compilation configurations may intentionally point at a target interpreter
            // which cannot execute on the build host. Version and pointer-width checks remain.
            println!("cargo:warning=unable to execute linked Python for fingerprinting: {error}");
            return;
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    if let Some(full_version) = lines.next().filter(|value| !value.is_empty()) {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_FULL_VERSION={full_version}");
    }
    if let Some(soabi) = lines.next().filter(|value| !value.is_empty()) {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_SOABI={soabi}");
    }
    if let Some(gil_disabled) = lines.next() {
        println!("cargo:rustc-env=pyhost_LINKED_PYTHON_GIL_DISABLED={gil_disabled}");
    }
}
