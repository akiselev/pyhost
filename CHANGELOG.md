# Changelog

## 0.1.0 - unreleased

- Added `PythonBuilder`, `PreparedPython`, and `EmbeddedPython` APIs.
- Added fully in-process uv-backed managed environment provisioning; no external uv executable is required.
- Added spec-keyed immutable virtual-environment generations with cross-process locks, incomplete-generation markers, durable manifests, and recoverable state pointers.
- Added custom CPython `PyConfig` initialization followed by ordinary PyO3 attachment.
- Added asynchronous off-thread provisioning and Python ABI checks for implementation, minor/full version, pointer width, SOABI, and GIL mode.
- Added package release-age, index, source-distribution, VCS, direct URL, HTTPS, credential-leak, and structured hash policies.
- Added managed CPython Cargo wrapper, relative runtime rpaths, guarded bundle destinations, and cross-platform directory bundling.
- Added Linux, macOS, and Windows CI with an in-process lifecycle test and NumPy native-extension smoke test.
