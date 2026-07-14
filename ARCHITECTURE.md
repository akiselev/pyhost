# Architecture

## Goal

Provide the smallest practical integration layer that turns uv and PyO3 into one managed, embedded Python runtime:

```text
PythonBuilder
  -> resolve exact build-linked CPython
  -> materialize immutable uv environment
  -> initialize that venv through CPython PyConfig
  -> expose PyO3 through EmbeddedPython
```

There is no Python worker and no RPC layer.

## Workspace

### `pyhost-core`

Contains no PyO3 dependency. It serializes in-process uv operations, translates stable configuration into uv command structures, manages spec-keyed immutable environment generations, probes CPython, scans installed metadata, and persists manifests.

The adapter intentionally uses `uv::run` and `uv_cli::Cli` in-process. This keeps the integration thin and reuses uv's complete orchestration rather than reproducing resolver/build/installer wiring. Calls are serialized. The adapter strips Clap environment bindings, rejects uv variables read outside Clap when they could alter behavior, initializes uv's preview/flag globals itself, and invokes uv in `Reuse` mode so uv does not install or replace the host application's global `tracing` subscriber. It rejects an unverifiable pre-existing uv preview/flag configuration. The pinned `uv::run` entry point still updates several uv-owned process globals (warning/color policy and installer parallelism), so applications embedding another direct uv consumer must coordinate that use.

### `pyhost`

The user-facing crate. Its build script reads the same `pyo3-build-config` selected by PyO3 and records the linked interpreter. At runtime it:

1. Creates a venv from that exact base interpreter.
2. Installs requirements with uv.
3. Verifies the Python minor ABI.
4. Initializes CPython with `PyConfig.program_name` and `PyConfig.executable` pointing at the venv interpreter and `base_executable` pointing at the build-linked CPython.
5. Releases the initial thread state.
6. Delegates all subsequent access to `Python::attach`.

`EmbeddedPython` stores a persistent `__main__` globals dictionary, so separate `exec` and `eval` calls share state. High-level operations which touch that dictionary are serialized with a reentrant mutex, including on free-threaded CPython; `with_python` is the explicit unsynchronized PyO3 escape hatch.

### `cargo-pyhost`

Solves the build-order problem: a normal library cannot change how an already-building PyO3 dependency discovers libpython. The Cargo subcommand first installs a uv-managed CPython, then invokes Cargo with `PYO3_PYTHON` set to that executable. It also supplies the dynamic-library search path for development and can assemble a relocatable directory bundle.

## Environment layout

```text
<application data>/python/
  uv-cache/
  environments/<generation digest>/
  manifests/<generation digest>.json
  states/<spec digest>.json
  locks/<spec digest>.lock
```

The spec digest includes requirements, index/security/resolution policy, Python version, SOABI, pointer width, and GIL mode. A generation digest additionally includes the frozen `exclude-newer` timestamp, exact base executable, and a unique generation nonce. Reuse occurs only through a validated state pointer; reconstruction after deletion creates a new generation rather than reusing an identifier for potentially different artifacts.

New generations are constructed directly at their final immutable path. This is necessary because virtual environments and console-script shebangs may contain absolute paths and are not safely relocatable. An external incomplete marker prevents reuse while construction is in progress; the manifest and state pointer are published only after installation and inspection complete. Active environments are never mutated after commit.

`refresh` and `offline` are operation controls, not stable environment identity. A refresh creates a new immutable generation and advances the same state pointer; a later ordinary build therefore reuses the refreshed result.

## Process-global runtime

A `OnceLock<Arc<RuntimeInner>>` stores the interpreter generation. Initialization is serialized. The synchronous builder provisions off-thread but initializes on its caller thread. `PreparedPython` exposes the phase boundary for GUI and async hosts. A later builder receives the existing handle only when its generation digest and runtime options match; otherwise it receives `RuntimeConflict`.

Finalization is deliberately unsupported. Reinitializing CPython is unsafe for a large fraction of native extension modules.

## Direct PyO3 escape hatch

```rust
python.with_python(|py| {
    let numpy = py.import("numpy")?;
    let version: String = numpy.getattr("__version__")?.extract()?;
    Ok(version)
})?;
```

No shadow value API is introduced.

## Future uv adapter extraction

If uv grows a stable service API, only `UvBackend` changes. Public configuration and manifests contain no uv-owned types. A future direct adapter can replace `uv::run` with request structs and reporter traits without changing callers.
