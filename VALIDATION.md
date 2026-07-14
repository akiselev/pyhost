# Validation report

Generated: 2026-07-13

## Completed locally

- Parsed every `Cargo.toml` with Python's TOML parser.
- Parsed `.github/workflows/ci.yml` as YAML.
- Performed a lexical Rust source scan for balanced delimiters, strings, character literals, raw strings, and comments.
- Verified every text file is valid UTF-8 and ends with a newline.
- Verified Markdown code fences are balanced and the source tree contains no symbolic links.
- Verified every declared Cargo workspace member exists and the pinned uv revision is consistent across workspace and upgrade documentation.
- Checked the repository for `todo!`, `unimplemented!`, stub panics, and unfinished markers.
- Audited unsafe blocks in the CPython initialization path for matching initialization/clear and pointer lifetimes.
- Audited final-path environment construction, incomplete markers, manifest/state replacement, lock scope, and cleanup paths.
- Audited Linux/macOS and Windows bundle loader setup, bundle-destination overlap guards, path traversal checks, and symlink containment/materialization behavior.
- Cross-checked the code statically against PyO3 0.29 source and uv commit `c430eb874eda3dc54ff2dd84822999e46e305f8f`.

## Not completed locally

This execution environment has no `cargo` or `rustc`, cannot resolve external DNS, and could not install a toolchain. Therefore the following claims are intentionally not made:

- That the workspace was compiled here.
- That tests passed here.
- That managed CPython or package downloads ran here.
- That generated bundles launched here.
- That a complete `Cargo.lock` was generated; dependency resolution requires Cargo and network access. The first successful CI run should commit the lockfile before release.

## Required first CI run

The included GitHub Actions matrix must be run before treating this as a released crate. Its first purpose is to expose any source-level API drift or platform linker assumptions that static review cannot prove.

Minimum release gate:

```console
cargo fmt --all -- --check
cargo run -p cargo-pyhost -- pyhost build --python 3.13 -- --workspace --all-targets
cargo run -p cargo-pyhost -- pyhost test --python 3.13 -- --workspace
cargo run -p cargo-pyhost -- pyhost clippy --python 3.13 -- --workspace --all-targets -- -D warnings
```

Then run the `basic` example and native-extension smoke tests on all three operating systems.
