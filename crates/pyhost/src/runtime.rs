use std::ffi::CString;
use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, ReentrantMutex};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyString};

use crate::builder::RuntimeOptions;
use crate::error::{Error, Result};
use crate::execution::ExecutionOutput;
use crate::initialize::initialize_cpython;
use pyhost_core::EnvironmentManifest;

static INITIALIZE_LOCK: Mutex<()> = Mutex::new(());
static RUNTIME: OnceLock<Arc<RuntimeInner>> = OnceLock::new();
static INITIALIZATION_FAILURE: OnceLock<String> = OnceLock::new();

struct RuntimeInner {
    manifest: EnvironmentManifest,
    options: RuntimeOptions,
    globals: Py<PyDict>,
    execution_lock: ReentrantMutex<()>,
}

#[derive(Clone)]
pub struct EmbeddedPython {
    inner: Arc<RuntimeInner>,
}

impl std::fmt::Debug for EmbeddedPython {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedPython")
            .field("environment", &self.inner.manifest.environment_root)
            .field("python", &self.inner.manifest.python_executable)
            .finish()
    }
}

pub(crate) fn initialize_runtime(
    manifest: EnvironmentManifest,
    options: RuntimeOptions,
) -> Result<EmbeddedPython> {
    let _guard = INITIALIZE_LOCK.lock();
    if let Some(existing) = RUNTIME.get() {
        if existing.manifest.generation_digest != manifest.generation_digest
            || existing.options != options
        {
            return Err(Error::RuntimeConflict {
                existing: format!(
                    "generation={}, options={:?}",
                    existing.manifest.generation_digest, existing.options
                ),
                requested: format!(
                    "generation={}, options={options:?}",
                    manifest.generation_digest
                ),
            });
        }
        return Ok(EmbeddedPython {
            inner: existing.clone(),
        });
    }

    if let Some(message) = INITIALIZATION_FAILURE.get() {
        return Err(Error::InitializationPoisoned(message.clone()));
    }

    // SAFETY: this is a read-only CPython lifecycle query serialized with this crate's
    // initialization lock. An interpreter initialized by another embedding API cannot be
    // reconfigured to use the prepared environment, so reject it explicitly.
    if unsafe { pyo3::ffi::Py_IsInitialized() } != 0 {
        return Err(Error::InterpreterAlreadyInitialized);
    }

    verify_linked_runtime(&manifest)?;
    // SAFETY: INITIALIZE_LOCK serializes this call, and RUNTIME proves this crate has
    // not initialized an interpreter previously.
    if let Err(error) = unsafe { initialize_cpython(&manifest, &options) } {
        // A failed CPython initialization can leave process-global state behind. Record the
        // failure when CPython reports itself initialized so no later builder attempts to reuse
        // an interpreter whose configuration never reached the verified postconditions.
        if unsafe { pyo3::ffi::Py_IsInitialized() } != 0 {
            let _ = INITIALIZATION_FAILURE.set(error.to_string());
        }
        return Err(error);
    }

    let globals = Python::attach(|py| -> PyResult<Py<PyDict>> {
        let globals = PyDict::new(py);
        globals.set_item("__name__", "__main__")?;
        globals.set_item("__package__", py.None())?;
        globals.set_item("__builtins__", py.import("builtins")?)?;

        let sys = py.import("sys")?;
        let prefix: String = sys.getattr("prefix")?.extract()?;
        let expected = manifest.environment_root.to_string_lossy();
        if normalize(&prefix) != normalize(&expected) {
            return Err(pyo3::exceptions::PyRuntimeError::new_err(format!(
                "CPython initialized with sys.prefix={prefix:?}, expected {expected:?}"
            )));
        }
        Ok(globals.unbind())
    });
    let globals = match globals {
        Ok(globals) => globals,
        Err(error) => {
            let _ = INITIALIZATION_FAILURE.set(error.to_string());
            return Err(Error::Python(error));
        }
    };

    let inner = Arc::new(RuntimeInner {
        manifest,
        options,
        globals,
        execution_lock: ReentrantMutex::new(()),
    });
    let _ = RUNTIME.set(inner.clone());
    Ok(EmbeddedPython { inner })
}

impl EmbeddedPython {
    pub fn exec(&self, source: &str) -> Result<()> {
        let _guard = self.inner.execution_lock.lock();
        let source = CString::new(source)?;
        Python::attach(|py| {
            let globals = self.inner.globals.bind(py);
            py.run(source.as_c_str(), Some(globals), Some(globals))
        })?;
        Ok(())
    }

    pub fn eval<T>(&self, expression: &str) -> Result<T>
    where
        T: for<'py> FromPyObjectOwned<'py>,
    {
        let _guard = self.inner.execution_lock.lock();
        let expression = CString::new(expression)?;
        Ok(Python::attach(|py| -> PyResult<T> {
            let globals = self.inner.globals.bind(py);
            py.eval(expression.as_c_str(), Some(globals), Some(globals))?
                .extract::<T>()
                .map_err(Into::into)
        })?)
    }

    pub fn eval_object(&self, expression: &str) -> Result<Py<PyAny>> {
        let _guard = self.inner.execution_lock.lock();
        let expression = CString::new(expression)?;
        Ok(Python::attach(|py| {
            let globals = self.inner.globals.bind(py);
            Ok::<_, PyErr>(
                py.eval(expression.as_c_str(), Some(globals), Some(globals))?
                    .unbind(),
            )
        })?)
    }

    pub fn exec_capture(&self, source: &str) -> Result<ExecutionOutput> {
        let _guard = self.inner.execution_lock.lock();
        Python::attach(|py| -> Result<ExecutionOutput> {
            let io = py.import("io")?;
            let contextlib = py.import("contextlib")?;
            let stdout = io.call_method0("StringIO")?;
            let stderr = io.call_method0("StringIO")?;
            let redirect_stdout = contextlib.call_method1("redirect_stdout", (&stdout,))?;
            let redirect_stderr = contextlib.call_method1("redirect_stderr", (&stderr,))?;
            let globals = self.inner.globals.bind(py);
            let source_obj = PyString::new(py, source);
            let locals = PyDict::new(py);
            locals.set_item("_pyhost_source", source_obj)?;
            locals.set_item("_pyhost_globals", globals)?;
            let wrapper = CString::new(
                "with _pyhost_stdout, _pyhost_stderr:\n    exec(compile(_pyhost_source, '<pyhost>', 'exec'), _pyhost_globals, _pyhost_globals)",
            )?;
            locals.set_item("_pyhost_stdout", redirect_stdout)?;
            locals.set_item("_pyhost_stderr", redirect_stderr)?;
            py.run(wrapper.as_c_str(), Some(&locals), Some(&locals))?;
            Ok(ExecutionOutput {
                stdout: stdout.call_method0("getvalue")?.extract()?,
                stderr: stderr.call_method0("getvalue")?.extract()?,
            })
        })
    }

    pub fn with_python<R>(&self, f: impl for<'py> FnOnce(Python<'py>) -> PyResult<R>) -> Result<R> {
        Ok(Python::attach(f)?)
    }

    pub fn with_globals<R>(
        &self,
        f: impl for<'py> FnOnce(Python<'py>, &Bound<'py, PyDict>) -> PyResult<R>,
    ) -> Result<R> {
        let _guard = self.inner.execution_lock.lock();
        Ok(Python::attach(|py| f(py, self.inner.globals.bind(py)))?)
    }

    pub fn manifest(&self) -> &EnvironmentManifest {
        &self.inner.manifest
    }

    pub fn interrupt(&self) {
        // SAFETY: CPython documents PyErr_SetInterrupt as callable without holding the GIL.
        unsafe { pyo3::ffi::PyErr_SetInterrupt() };
    }
}

fn verify_linked_runtime(manifest: &EnvironmentManifest) -> Result<()> {
    let linked_implementation = env!("pyhost_LINKED_PYTHON_IMPLEMENTATION");
    if !linked_implementation.contains("CPython") {
        return Err(Error::AbiMismatch {
            message: format!("PyO3 was linked for {linked_implementation}, not CPython"),
        });
    }
    let linked = env!("pyhost_LINKED_PYTHON_VERSION");
    let actual_minor = manifest
        .base_python
        .version
        .split('.')
        .take(2)
        .collect::<Vec<_>>()
        .join(".");
    if linked != actual_minor {
        return Err(Error::AbiMismatch {
            message: format!(
                "PyO3 was compiled for Python {linked}, but the environment uses {}",
                manifest.base_python.version
            ),
        });
    }
    if let Some(linked_full_version) = option_env!("pyhost_LINKED_PYTHON_FULL_VERSION")
        && linked_full_version != manifest.base_python.version
    {
        return Err(Error::AbiMismatch {
            message: format!(
                "PyO3 was linked to CPython {linked_full_version}, but the environment base is {}",
                manifest.base_python.version
            ),
        });
    }
    if let Some(linked_pointer_width) = option_env!("pyhost_LINKED_PYTHON_POINTER_WIDTH") {
        let linked_pointer_width: u32 =
            linked_pointer_width
                .parse()
                .map_err(|_| Error::AbiMismatch {
                    message: format!(
                        "invalid build-time Python pointer width {linked_pointer_width:?}"
                    ),
                })?;
        if linked_pointer_width != manifest.base_python.pointer_width {
            return Err(Error::AbiMismatch {
                message: format!(
                    "PyO3 was compiled for a {linked_pointer_width}-bit Python, but the environment is {}-bit",
                    manifest.base_python.pointer_width
                ),
            });
        }
    }
    if let Some(linked_soabi) = option_env!("pyhost_LINKED_PYTHON_SOABI")
        && manifest.base_python.soabi.as_deref() != Some(linked_soabi)
    {
        return Err(Error::AbiMismatch {
            message: format!(
                "PyO3 was compiled for SOABI {linked_soabi:?}, but the environment uses {:?}",
                manifest.base_python.soabi
            ),
        });
    }
    if let Some(linked_gil_disabled) = option_env!("pyhost_LINKED_PYTHON_GIL_DISABLED") {
        let linked_gil_disabled = match linked_gil_disabled {
            "0" => false,
            "1" => true,
            value => {
                return Err(Error::AbiMismatch {
                    message: format!("invalid build-time GIL mode {value:?}"),
                });
            }
        };
        if linked_gil_disabled != manifest.base_python.gil_disabled {
            return Err(Error::AbiMismatch {
                message: format!(
                    "PyO3 build GIL mode ({linked_gil_disabled}) differs from runtime GIL mode ({})",
                    manifest.base_python.gil_disabled
                ),
            });
        }
    }
    Ok(())
}

fn normalize(value: impl AsRef<str>) -> String {
    let value = value
        .as_ref()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned();
    if cfg!(windows) {
        value.to_ascii_lowercase()
    } else {
        value
    }
}
