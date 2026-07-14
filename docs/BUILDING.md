# Building and packaging

## Development

```console
cargo install --path crates/cargo-pyhost
cargo pyhost run --python 3.13 -- --example basic -p pyhost
```

The subcommand downloads CPython through the linked uv library, sets `PYO3_PYTHON`, and invokes Cargo. No external uv binary is required.

## Ordinary Cargo

`cargo build` uses the interpreter found by PyO3. The `pyhost` build script records its executable and adds libpython rpath arguments where PyO3 supports them. This mode is useful for system packages and development, but it is not a fully managed toolchain.

## Bundling

```console
cargo pyhost build --python 3.13 -- --release -p your-app
cargo pyhost bundle --python 3.13 \
  --binary target/release/your-app \
  --output dist/your-app
```

The bundle contains the application, CPython, `pyhost-runtime.json`, and on Unix a launcher that sets the local library path before replacing itself with the application process.

Production installers should additionally handle code signing, macOS hardened runtime/notarization, Windows DLL search hardening, Linux glibc compatibility, and pruning unused stdlib/test files.
