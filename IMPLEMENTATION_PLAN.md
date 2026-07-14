# Implementation plan

This document is both the original implementation plan and the release checklist for the repository. The checked-in code implements the end-to-end vertical slice; remaining work is validation, compatibility expansion, and release hardening rather than missing architectural layers.

## 1. Product contract

The primary contract is deliberately small:

```rust
let python = PythonBuilder::new()
    .with_requirements(["numpy>=1", "pydantic>=2"])
    .build()?;

python.exec("import numpy as np")?;
let value: i64 = python.eval("int(np.arange(10).sum())")?;
```

Required properties:

1. Python code executes in the Rust process, not through RPC or a worker process.
2. PyO3 remains the Python object and lifetime API.
3. uv is linked as Rust code; no external `uv` executable is required.
4. The Python used at runtime is ABI-compatible with the Python against which PyO3 was compiled.
5. Dependency environments are private, spec-keyed, immutable after commit, and reusable.
6. CPython initializes at most once per process and is never finalized.
7. Host applications retain control of their global tracing subscriber.
8. Configuration exposed publicly contains no uv-owned types.

Non-goals:

- Sandboxing untrusted Python.
- Multiple incompatible CPython runtimes in one process.
- Hot-swapping native extension versions after Python initialization.
- Reimplementing PyO3 values, conversions, modules, or exceptions.
- Maintaining source compatibility with uv's internal Rust APIs outside the private adapter.

## 2. Workspace decomposition

### `pyhost`

Public crate. Responsibilities:

- `PythonBuilder` and stable configuration composition.
- Selection of build-linked, explicit, or bundled CPython.
- One-time CPython `PyConfig` initialization.
- ABI validation against `pyo3-build-config` data.
- `EmbeddedPython` execution and PyO3 escape hatches.
- Process-global runtime conflict detection.

Acceptance criteria:

- `exec`, `eval`, `eval_object`, `exec_capture`, `with_python`, and `with_globals` operate against the same persistent `__main__` globals dictionary.
- A second matching builder returns the existing runtime.
- A second conflicting builder returns `RuntimeConflict`.
- PyO3 is re-exported rather than wrapped.

### `pyhost-core`

Private provisioning crate with no PyO3 dependency. Responsibilities:

- Stable environment/security/index/resolution model.
- In-process uv adapter.
- Python probing before interpreter initialization.
- Environment layout, locks, incomplete markers, atomic state publication, manifests, and package inventory.
- Frozen time-relative security policy.

Acceptance criteria:

- uv invocations are serialized.
- uv cannot replace the application's tracing subscriber.
- local/user uv configuration discovery is disabled.
- the same stable spec and exact base interpreter reuse an existing valid generation.
- incomplete state pointers or manifests trigger rebuilding rather than undefined behavior.

### `cargo-pyhost`

Build-order and bundling tool. Responsibilities:

- Install a managed CPython through linked uv before Cargo compiles PyO3.
- Invoke Cargo with `PYO3_PYTHON` set to the uv-managed interpreter before PyO3 is compiled.
- Supply development dynamic-library search paths.
- Copy the executable and CPython distribution into a directory bundle.
- Emit runtime metadata used by `PythonSource::Bundled`.

Acceptance criteria:

- `prepare`, `build`, `check`, `clippy`, `doc`, `run`, and `test` share one toolchain preparation path.
- `bundle` emits launchers and loader support for Linux/macOS and Windows.

## 3. Build-time interpreter selection

PyO3 selects its ABI before `pyhost` runtime code can execute. Therefore:

1. `cargo pyhost` installs/discovers managed CPython.
2. It launches Cargo with `PYO3_PYTHON=<managed executable>`.
3. PyO3 and `pyhost` compile against that interpreter.
4. `pyhost/build.rs` records implementation, major/minor version, pointer width, executable, library directory, SOABI, and GIL mode when the build interpreter is executable on the host.
5. Runtime provisioning creates a venv from the exact selected executable.
6. Runtime initialization rejects a mismatched implementation, minor version, pointer width, SOABI, or GIL mode.

Normal `cargo build` remains supported and uses PyO3's ordinary interpreter discovery, but only the wrapper provides a fully managed build toolchain.

Cross-compilation is a separate deliverable because it requires target-side PyO3 configuration and target CPython artifacts rather than invoking a host Python.

## 4. Provisioning pipeline

For each `PythonBuilder::build`, `prepare`, `build_async`, or `prepare_async` call:

1. Resolve and absolutize the selected base Python path and environment root.
2. Probe Python in a setup-time helper invocation using isolated, no-site mode.
3. Reject non-CPython implementations.
4. Validate requirements, indexes, and security policy.
5. Normalize operation-only `refresh` and `offline` flags out of the persistent spec, then hash the stable spec plus exact interpreter identity.
6. Acquire a cross-process lock for the spec.
7. Reuse a valid immutable generation unless refresh was requested.
8. Calculate and freeze any relative `minimum_release_age` cutoff.
9. Place an external incomplete marker and create the venv at its final immutable generation path. Building at the final path avoids breaking absolute console-script shebangs through later relocation.
10. Resolve and install requirements with uv.
11. Inventory installed `.dist-info` metadata.
12. Atomically write the immutable manifest, remove the incomplete marker, and replace the spec state pointer.
13. Initialize CPython against that venv. The synchronous API performs this step on its caller thread; `PreparedPython` lets GUI/async hosts choose the initialization thread explicitly.

Failure rules:

- Incomplete generation directories, markers, and manifests are removed after failed preparation when possible.
- Existing committed generations are never mutated.
- A failed state pointer write does not corrupt a committed generation.
- A missing/corrupt state pointer is recoverable from a subsequent prepare.

## 5. Embedded uv adapter

The adapter intentionally uses uv's hidden public `run` entry point and `uv_cli::Cli` parser. This avoids copying the large resolver/build/installer orchestration graph.

Integration constraints:

- Every invocation is serialized by a Tokio mutex.
- `--no-config`, a private cache directory, and no progress UI are always applied.
- The adapter strips uv CLI environment bindings, rejects known behavior-changing uv variables that uv reads outside Clap, initializes default uv preview/environment-flag globals itself, and rejects a conflicting pre-existing global configuration.
- uv is invoked with `GlobalInitialization::Reuse`; this prevents uv from calling `tracing_subscriber::init()` and taking ownership of host logging.
- The adapter never mutates process-wide environment variables. It resolves uv's managed-Python location through `uv-python`; a host-provided `UV_PYTHON_INSTALL_DIR` is honored but never set or restored by the crate.
- uv's revision is persisted in every environment manifest.

Upgrade procedure:

1. Change every uv git dependency to the same commit.
2. Update the recorded revision constant.
3. Compile all platforms.
4. Run CLI parsing tests for every generated argument vector.
5. Run resolver fixtures and native-extension smoke tests.
6. Compare manifests and expected resolutions.
7. Review uv's `run` initialization path for new process-global requirements.

## 6. Environment identity and persistence

Stable spec digest inputs:

- Application ID.
- Requirement strings in caller-supplied order.
- Index configuration.
- Stable resolution policy (`allow_prereleases` and bytecode compilation; `refresh` and `offline` are operation controls).
- Security policy.
- Exact base executable path.
- Full Python version.
- SOABI.
- GIL mode.
- Pointer width.

Generation digest additionally includes:

- Frozen `exclude-newer` timestamp.
- Stable spec digest.
- Exact base executable and version.
- A fresh random generation nonce, so a deleted or corrupt generation identifier is never repopulated with a potentially different resolution.

Reuse is controlled by the validated `states/<spec digest>.json` pointer, not by recomputing a generation identifier.

Manifest contents:

- Schema version and both digests.
- Creation and resolution timestamps.
- Frozen security cutoff.
- Full stable spec.
- Base Python probe.
- Environment paths.
- Installed package names and versions.
- Pinned uv revision.

Schema evolution rule: bump `schema_version` when interpretation changes. Old manifests may be read only when their semantics remain exact; otherwise treat them as cache misses.

## 7. CPython initialization

Initialization is serialized by a process-global mutex and recorded in `OnceLock<Arc<RuntimeInner>>`.

`PyConfig` setup:

- Use CPython's isolated defaults when requested.
- Set `program_name` and `executable` to the venv Python without canonicalizing away venv semantics.
- Set `base_executable` to the exact CPython selected at build time.
- Set argv without enabling argument parsing.
- Configure environment use, user site, signal handlers, site import, and bytecode writes.
- Call `Py_InitializeFromConfig`.
- Release the initial thread state with `PyEval_SaveThread`.
- Attach through public PyO3 APIs thereafter.

Postconditions:

- `sys.prefix` must equal the prepared environment root.
- A persistent globals dictionary contains `__name__`, `__package__`, and `__builtins__`.
- The interpreter is intentionally leaked for process lifetime; `Py_Finalize` is never called.

Native Rust modules should be registered with `pyo3::append_to_inittab!` before invoking the builder.

## 8. Public API evolution

Implemented baseline:

- Requirement strings and structured hashed requirements.
- Custom index model.
- Offline/refresh/prerelease/bytecode policies.
- Package release-age delay and fixed cutoff.
- Wheel-only mode.
- VCS/direct URL/HTTPS/hash policy gates.
- Progress callback.
- Explicit environment root and Python source.
- Low-level PyO3 access.

Deferred compatible additions outside the implemented v0.1 scope:

- Requirements/constraints/lock file import helpers.
- Credentials provider that avoids embedding secrets in manifests.
- Structured resolution report including wheel hashes and source index.
- Cancellation token for pre-initialization provisioning.
- Application policy callback over candidate/package metadata.
- Prewarmed wheel-cache import/export.
- Framework-specific progress adapters in separate crates.

These additions must not change the simple builder path or introduce a parallel Python value API.

## 9. Security plan

Default controls:

- VCS requirements denied.
- Direct URL requirements denied.
- Custom indexes require HTTPS.
- uv first-index strategy reduces dependency-confusion exposure.
- Relative package-age delays become immutable absolute cutoffs.

Recommended production profile:

- Wheels only.
- Seven-day or longer minimum release age.
- Controlled index/mirror.
- Locked hashes or an approved wheel repository.
- No runtime dependency mutation after initialization.
- Signed application bundle and updater metadata.

Security limitations:

- Imported Python has host-process privileges.
- A malicious wheel can execute native code during build or import.
- Release-age delays reduce exposure to newly published attacks but do not establish trust.
- A virtual environment is dependency isolation, not an OS sandbox.

## 10. Testing matrix

### Static checks

- `cargo fmt --check`.
- `cargo clippy --workspace --all-targets -- -D warnings` through the managed wrapper.
- Cargo metadata resolution with the pinned uv commit.
- Documentation examples.

### Unit tests

- Configuration validation and security-policy serialization.
- Argument generation for indexes, offline mode, prereleases, wheels-only, hashes, and cutoff.
- Digest stability.
- Manifest read/write and replacement behavior.
- Python discovery/probe matching.
- Package metadata inventory.
- Runtime identity conflict behavior where process isolation permits.

### Integration tests

- Empty environment.
- Pure Python package.
- NumPy.
- Pillow.
- cryptography.
- pydantic-core.
- Offline reuse after warming cache.
- Concurrent builders in one process.
- Concurrent builders in separate processes.
- Crash after incomplete-marker creation, venv creation, install, manifest write, marker removal, and state write.
- Existing host tracing subscriber before provisioning.

### Platform matrix

- Ubuntu x86_64 and a glibc compatibility baseline.
- macOS x86_64 and arm64.
- Windows x86_64.
- Python 3.11, 3.12, 3.13, and 3.14 as supported by the pinned PyO3/uv pair.

Free-threaded Python receives a separate opt-in lane because extension compatibility differs.

## 11. Packaging and release

Release artifacts:

- Source-pinned `pyhost` crate.
- Source-pinned `cargo-pyhost` binary crate.
- A crates.io release only after uv internals are vendored or replaced by published dependencies; this implementation intentionally uses `publish = false`.
- Source archive.
- Generated API documentation.
- License files.
- SBOM and dependency license report.

Release gates:

1. All platform CI passes.
2. Native extension smoke tests pass.
3. Bundle launches without a system Python or external uv executable.
4. Host tracing test passes.
5. Offline warmed-cache test passes.
6. Security documentation matches actual defaults.
7. uv and PyO3 pins are recorded in release notes.

Versioning:

- The public crates use semantic versioning for their own API.
- The crate version does not mirror uv's version.
- uv upgrades may occur in patch releases when public behavior is unchanged, but resolution changes must be documented.

## 12. Current implementation status

Implemented:

- Complete workspace decomposition.
- Simple and advanced public APIs.
- In-process uv orchestration.
- Host-tracing-preserving uv initialization.
- Immutable final-path environment construction with crash markers and atomic manifest/state publication.
- Package-age and other baseline security controls.
- Custom CPython initialization and PyO3 attachment.
- Managed Cargo wrapper and directory bundler.
- Documentation, examples, licenses, and cross-platform CI definition.

Not executed in the artifact-generation environment:

- Rust compilation, because no Rust toolchain is installed and outbound DNS is unavailable.
- Network-dependent managed Python/package downloads.
- Platform bundle execution.

Those limitations are recorded in `VALIDATION.md`; the included CI is the authoritative execution gate.
