# uv upgrade procedure

uv's Rust API is private and unstable. Upgrades are intentional rather than automatic. The current pinned revision is `c430eb874eda3dc54ff2dd84822999e46e305f8f`.

1. Select an upstream commit and update all uv git dependencies together.
2. Update `UV_REVISION` in `uv_backend.rs`.
3. Compile all targets with Rust's pinned toolchain.
4. Run CLI parser tests for every generated uv invocation.
5. Run resolver fixtures for PyPI, a private index, wheels-only, hashes, offline cache, and `exclude-newer`.
6. Run NumPy/cryptography/Pillow native-extension smoke tests on all supported platforms.
7. Compare generated manifests and investigate every resolution change.
8. Review upstream security advisories and changes to managed Python distributions.

No uv type may cross a public API boundary. This is enforced by crate layout and code review.
