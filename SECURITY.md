# Security model

An embedded Python plugin has the same operating-system authority as the host process. CPython subinterpreters, virtual environments, import hooks, and dependency policies are not security sandboxes.

## Dependency controls

`SecurityPolicy` supports:

- A fixed `exclude-newer` timestamp.
- A minimum release age converted into a frozen timestamp on fresh resolution.
- Wheels-only installation.
- VCS requirement denial by default.
- Direct URL requirement denial by default.
- HTTPS-only custom indexes by default.
- Hash-required installations.

uv also applies first-index behavior to reduce dependency-confusion exposure when multiple indexes are configured.

## Recommended release policy

For distributed desktop software:

1. Resolve dependencies in controlled CI.
2. Use a nonzero package release-age delay.
3. Review and retain the generated manifest.
4. Mirror approved wheels or require hashes.
5. Disable source distributions unless build isolation and compilers are intentional.
6. Ship an immutable prewarmed environment or wheel cache when startup networking is unacceptable.
7. Sign the application bundle and all update metadata.

## Untrusted plugins

Do not run untrusted Python plugins in this embedded interpreter. Use a separately sandboxed process, OS account, container, or platform sandbox. This repository intentionally does not imply otherwise.

## Reporting

Do not publish exploitable reports before coordinating a fix. Include affected revision, platform, Python version, uv revision, and a minimal reproduction.

## Configuration and manifest hygiene

Custom index URLs must be absolute network URLs and cannot contain embedded credentials, query strings, or fragments. This keeps secrets out of persisted specifications and persisted manifests. Use an external credential provider or index-level authentication mechanism in a future integration layer rather than encoding credentials in the URL.

Hash-checking mode requires a complete pinned transitive requirement closure. A hash on only the top-level package does not authenticate its dependencies. Source distributions remain enabled by default for compatibility; production applications that do not control their build inputs should prefer `SecurityPolicy::wheels_only()`.
