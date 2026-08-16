# pyhost

> **Experimental.** The environment and lifecycle APIs may change while the crate is still being validated across Python and platform combinations.

`pyhost` embeds CPython directly in a Rust process and uses uv to resolve and install a private Python dependency environment.

```rust
use pyhost::PythonBuilder;

fn main() -> pyhost::Result<()> {
    let py = PythonBuilder::new()
        .with_requirements(["numpy>=1.0"])
        .build()?;

    py.exec("import numpy as np")?;
    let result: i64 = py.eval("int(np.arange(10).sum())")?;
    assert_eq!(result, 45);
    Ok(())
}
```

Python execution is not delegated to a worker process. `exec`, `eval`, and `with_python` attach directly to the single CPython interpreter loaded into the Rust process. PyO3 remains the object model and safety layer. High-level calls sharing the default globals dictionary are serialized; `with_python` exposes ordinary PyO3 concurrency semantics directly.

## Build with a uv-managed CPython

PyO3 selects and links libpython while Cargo compiles dependencies. The included Cargo subcommand provisions CPython through uv before that build begins:

```console
cargo install --path crates/cargo-pyhost
cargo pyhost run --python 3.13 -- --example basic -p pyhost
```

The extra `--` passes remaining arguments to Cargo. Ordinary `cargo build` also works, but uses whichever Python PyO3 discovers on the build machine. The wrapper uses uv's managed-Python store and does not mutate process-wide environment variables from library code.

## Responsibility boundary

- PyO3 owns Python values, attachment, conversions, native modules, exceptions, and interpreter-safe lifetimes.
- uv owns interpreter installation, package resolution, wheel selection, builds, installation, and cache behavior.
- `pyhost` owns composition: immutable environments, policy translation, one-time `PyConfig` initialization, and the ergonomic builder.

## Important lifecycle rule

CPython is initialized once per process and is intentionally never finalized. A second builder may reuse the existing generation, but cannot replace it with another environment. Native extension modules such as NumPy are loaded into the process and cannot be safely swapped underneath a running interpreter.

The synchronous `build()` path provisions on a worker thread and initializes CPython on the caller thread. CPython must not already have been initialized by another library; `pyhost` rejects that state because it cannot retroactively select the managed environment. GUI and asynchronous applications can separate those phases explicitly:

```rust
let prepared = PythonBuilder::new()
    .with_requirements(["numpy>=1"])
    .prepare_async()
    .await?;

// Move `prepared` to the application's chosen main thread if necessary.
let python = prepared.initialize()?;
# Ok::<(), pyhost::Error>(())
```

## Security controls

```rust
use std::time::Duration;
use pyhost::{PythonBuilder, SecurityPolicy};

let py = PythonBuilder::new()
    .with_requirements(["numpy>=1"])
    .security_policy(
        SecurityPolicy::default()
            .minimum_release_age(Duration::from_secs(7 * 24 * 60 * 60))
            .wheels_only(),
    )
    .build()?;
# Ok::<(), pyhost::Error>(())
```

The calculated upload cutoff is frozen in the environment manifest. Existing immutable generations do not drift merely because another day passed.

For hash-checking mode, supply the complete pinned transitive requirement set with structured hashes:

```rust
let policy = SecurityPolicy {
    require_hashes: true,
    ..SecurityPolicy::default()
};
let python = PythonBuilder::new()
    .with_hashed_requirement(
        "example==1.2.3",
        ["sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"],
    )
    .security_policy(policy)
    .build()?;
# Ok::<(), pyhost::Error>(())
```

## Provisioning subprocesses

The embedded application does not execute user Python in a child process. During provisioning, uv and Python packaging build backends may invoke helper processes, and `pyhost` probes the selected interpreter before initialization. This is required by normal Python packaging and is separate from the runtime execution model.

See `ARCHITECTURE.md`, `IMPLEMENTATION_PLAN.md`, and `SECURITY.md`.
