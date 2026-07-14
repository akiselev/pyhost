use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use pyhost_core::{NoProgress, RootLayout, UvBackend, discover_managed_python, probe_python};
use serde::Serialize;
use walkdir::WalkDir;

#[derive(Parser)]
#[command(name = "cargo pyhost", version, about)]
struct Cli {
    #[command(subcommand)]
    command: CommandKind,
}

#[derive(Subcommand)]
enum CommandKind {
    Prepare(ToolchainArgs),
    Build(CargoArgs),
    Check(CargoArgs),
    Clippy(CargoArgs),
    Doc(CargoArgs),
    Run(CargoArgs),
    Test(CargoArgs),
    Bundle(BundleArgs),
}

#[derive(Args, Clone)]
struct ToolchainArgs {
    #[arg(long, default_value = "3.13")]
    python: String,
    #[arg(
        long,
        help = "Root for uv's package cache and cargo-pyhost build metadata"
    )]
    toolchain_root: Option<PathBuf>,
    #[arg(long)]
    offline: bool,
}

#[derive(Args, Clone)]
struct CargoArgs {
    #[command(flatten)]
    toolchain: ToolchainArgs,
    #[arg(last = true, allow_hyphen_values = true)]
    cargo_args: Vec<OsString>,
}

#[derive(Args)]
struct BundleArgs {
    #[command(flatten)]
    toolchain: ToolchainArgs,
    #[arg(long)]
    binary: PathBuf,
    #[arg(long)]
    output: PathBuf,
}

fn main() -> ExitCode {
    // uv needs a larger stack than platform main threads guarantee (Windows main threads get
    // 1 MiB); run everything on pyhost-core's dedicated provisioning worker, as uv itself does.
    let result = pyhost_core::block_on_provisioning(run)
        .map_err(anyhow::Error::from)
        .and_then(|inner| inner);
    match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<u8> {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    // Cargo invokes subcommands as `cargo-pyhost pyhost ...`.
    if args
        .get(1)
        .is_some_and(|arg| arg.as_os_str() == std::ffi::OsStr::new("pyhost"))
    {
        args.remove(1);
    }
    let cli = Cli::parse_from(args);
    match cli.command {
        CommandKind::Prepare(args) => {
            let toolchain = prepare_toolchain(&args).await?;
            println!("{}", toolchain.executable.display());
            Ok(0)
        }
        CommandKind::Build(args) => run_cargo("build", args).await,
        CommandKind::Check(args) => run_cargo("check", args).await,
        CommandKind::Clippy(args) => run_cargo("clippy", args).await,
        CommandKind::Doc(args) => run_cargo("doc", args).await,
        CommandKind::Run(args) => run_cargo("run", args).await,
        CommandKind::Test(args) => run_cargo("test", args).await,
        CommandKind::Bundle(args) => {
            bundle(args).await?;
            Ok(0)
        }
    }
}

struct Toolchain {
    executable: PathBuf,
    libdir: Option<PathBuf>,
    bundled_libdir: PathBuf,
}

async fn prepare_toolchain(args: &ToolchainArgs) -> Result<Toolchain> {
    validate_python_request(&args.python)?;
    let root = match &args.toolchain_root {
        Some(root) => root.clone(),
        None => {
            let dirs = directories::ProjectDirs::from("dev", "pyhost", "toolchains")
                .context("cannot determine toolchain cache directory")?;
            dirs.cache_dir().to_path_buf()
        }
    };
    let root = std::path::absolute(&root)
        .with_context(|| format!("failed to absolutize toolchain root {}", root.display()))?;
    let layout = RootLayout::new(&root);
    layout.ensure()?;
    let backend = UvBackend::new(layout.cache());
    let managed_python_root = backend
        .install_managed_python(&args.python, args.offline, &NoProgress)
        .await?;
    let executable = discover_managed_python(&managed_python_root, &args.python)?;
    let probe = probe_python(&executable)?;
    let runtime_library_dir = probe
        .libdir
        .clone()
        .or_else(|| cfg!(windows).then(|| probe.base_prefix.clone()));
    let bundled_libdir = probe
        .libdir
        .as_deref()
        .and_then(|path| path.strip_prefix(&probe.base_prefix).ok())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("lib"));
    Ok(Toolchain {
        executable,
        libdir: runtime_library_dir,
        bundled_libdir,
    })
}

fn validate_python_request(request: &str) -> Result<()> {
    if request.trim().is_empty()
        || request.trim() != request
        || request.starts_with('-')
        || request
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        bail!("invalid managed Python request {request:?}");
    }
    Ok(())
}

async fn run_cargo(subcommand: &str, args: CargoArgs) -> Result<u8> {
    let toolchain = prepare_toolchain(&args.toolchain).await?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.arg(subcommand).args(&args.cargo_args);
    command.env("PYO3_PYTHON", &toolchain.executable);
    if let Some(libdir) = &toolchain.libdir {
        prepend_dynamic_library_path(&mut command, libdir);
    }
    append_bundle_rpath(&mut command, &toolchain.bundled_libdir);
    let status = command.status().context("failed to launch Cargo")?;
    Ok(status.code().unwrap_or(1).clamp(0, 255) as u8)
}

async fn bundle(args: BundleArgs) -> Result<()> {
    if !args.binary.is_file() {
        bail!("binary does not exist: {}", args.binary.display());
    }
    let toolchain = prepare_toolchain(&args.toolchain).await?;
    let probe = probe_python(&toolchain.executable)?;
    let output = std::path::absolute(&args.output)
        .with_context(|| format!("failed to absolutize {}", args.output.display()))?;
    validate_bundle_paths(&args.binary, &output, &probe.base_prefix)?;
    if output.exists() {
        if !output.is_dir() {
            bail!(
                "bundle output exists but is not a directory: {}",
                output.display()
            );
        }
        std::fs::remove_dir_all(&output)
            .with_context(|| format!("failed to clear {}", output.display()))?;
    }
    std::fs::create_dir_all(&output)?;
    let binary_name = args.binary.file_name().context("binary has no filename")?;
    let output_binary = output.join(binary_name);
    std::fs::copy(&args.binary, &output_binary)?;

    let python_target = output.join("python");
    copy_tree(&probe.base_prefix, &python_target)?;
    let relative_python = relative_to_base(&toolchain.executable, &probe.base_prefix)?;
    #[derive(Serialize)]
    struct RuntimeMetadata<'a> {
        schema_version: u32,
        python_executable: &'a Path,
        python_version: &'a str,
    }
    let bundled_python = Path::new("python").join(&relative_python);
    let metadata = RuntimeMetadata {
        schema_version: 1,
        python_executable: &bundled_python,
        python_version: &probe.version,
    };
    std::fs::write(
        output.join("pyhost-runtime.json"),
        serde_json::to_vec_pretty(&metadata)?,
    )?;

    if !cfg!(windows) {
        let launcher = output.join("run.sh");
        let bundled_libdir = probe
            .libdir
            .as_deref()
            .and_then(|path| path.strip_prefix(&probe.base_prefix).ok())
            .map(|path| Path::new("python").join(path))
            .unwrap_or_else(|| PathBuf::from("python/lib"));
        let script = format!(
            "#!/bin/sh\nset -eu\nHERE=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)\nLIBDIR=\"$HERE/{}\"\nexport LD_LIBRARY_PATH=\"$LIBDIR${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}}\"\nexport DYLD_LIBRARY_PATH=\"$LIBDIR${{DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}}\"\nexport DYLD_FRAMEWORK_PATH=\"$HERE/python${{DYLD_FRAMEWORK_PATH:+:$DYLD_FRAMEWORK_PATH}}\"\nexec \"$HERE/{}\" \"$@\"\n",
            bundled_libdir.to_string_lossy(),
            binary_name.to_string_lossy(),
        );
        std::fs::write(&launcher, script)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755))?;
        }
    } else {
        // Windows searches the application directory for dependent DLLs. Copy the CPython
        // runtime DLLs there even though the complete distribution also lives under `python/`.
        for entry in WalkDir::new(&probe.base_prefix)
            .max_depth(4)
            .follow_links(false)
        {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("python") && name.ends_with(".dll") {
                std::fs::copy(entry.path(), output.join(entry.file_name()))?;
            }
        }
        let launcher = output.join("run.cmd");
        let script = format!(
            "@echo off\r\nsetlocal\r\nset \"PATH=%~dp0;%~dp0python;%~dp0python\\DLLs;%~dp0python\\Library\\bin;%PATH%\"\r\n\"%~dp0{}\" %*\r\nexit /b %ERRORLEVEL%\r\n",
            binary_name.to_string_lossy()
        );
        std::fs::write(launcher, script)?;
    }

    println!("bundle written to {}", output.display());
    Ok(())
}

fn validate_bundle_paths(binary: &Path, output: &Path, base_prefix: &Path) -> Result<()> {
    let binary = std::fs::canonicalize(binary)
        .with_context(|| format!("failed to canonicalize binary {}", binary.display()))?;
    let base_prefix = std::fs::canonicalize(base_prefix).with_context(|| {
        format!(
            "failed to canonicalize Python base prefix {}",
            base_prefix.display()
        )
    })?;
    let output = resolve_destination(output)?;

    if binary.starts_with(&output) {
        bail!(
            "bundle output {} contains the input binary {}; clearing it would destroy the input",
            output.display(),
            binary.display()
        );
    }
    if base_prefix.starts_with(&output) || output.starts_with(&base_prefix) {
        bail!(
            "bundle output {} overlaps the managed Python distribution {}",
            output.display(),
            base_prefix.display()
        );
    }
    Ok(())
}

fn resolve_destination(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)
        .with_context(|| format!("failed to absolutize destination {}", path.display()))?;
    let mut ancestor = absolute.as_path();
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        let name = ancestor
            .file_name()
            .context("bundle destination has no existing ancestor")?;
        suffix.push(name.to_os_string());
        ancestor = ancestor
            .parent()
            .context("bundle destination has no existing ancestor")?;
    }
    let mut resolved = std::fs::canonicalize(ancestor)
        .with_context(|| format!("failed to canonicalize {}", ancestor.display()))?;
    for component in suffix.into_iter().rev() {
        resolved.push(component);
    }
    Ok(resolved)
}

fn relative_to_base(executable: &Path, base_prefix: &Path) -> Result<PathBuf> {
    if let Ok(relative) = executable.strip_prefix(base_prefix) {
        return Ok(relative.to_path_buf());
    }
    let canonical_executable = std::fs::canonicalize(executable)
        .with_context(|| format!("failed to canonicalize {}", executable.display()))?;
    let canonical_base = std::fs::canonicalize(base_prefix)
        .with_context(|| format!("failed to canonicalize {}", base_prefix.display()))?;
    canonical_executable
        .strip_prefix(&canonical_base)
        .map(Path::to_path_buf)
        .context("managed Python executable is outside base_prefix")
}

fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    let tree_root = std::fs::canonicalize(source)
        .with_context(|| format!("failed to canonicalize tree root {}", source.display()))?;
    let mut active_directories = std::collections::HashSet::new();
    copy_tree_inner(source, target, &tree_root, &mut active_directories)
}

fn copy_tree_inner(
    source: &Path,
    target: &Path,
    tree_root: &Path,
    active_directories: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    let canonical_source = std::fs::canonicalize(source)
        .with_context(|| format!("failed to canonicalize copy source {}", source.display()))?;
    if !canonical_source.starts_with(tree_root) {
        bail!(
            "refusing to copy {} because it escapes {}",
            source.display(),
            tree_root.display()
        );
    }
    if !active_directories.insert(canonical_source.clone()) {
        bail!(
            "refusing to materialize a cyclic directory symlink at {}",
            source.display()
        );
    }

    let result = (|| {
        for entry in WalkDir::new(source).follow_links(false) {
            let entry = entry?;
            let relative = entry.path().strip_prefix(source)?;
            let destination = target.join(relative);
            if entry.file_type().is_dir() {
                std::fs::create_dir_all(&destination)?;
            } else if entry.file_type().is_file() {
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::copy(entry.path(), destination)?;
            } else if entry.file_type().is_symlink() {
                copy_symlink(entry.path(), &destination, tree_root, active_directories)?;
            }
        }
        Ok(())
    })();

    active_directories.remove(&canonical_source);
    result
}

#[cfg(unix)]
fn copy_symlink(
    source: &Path,
    destination: &Path,
    tree_root: &Path,
    active_directories: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    use std::os::unix::fs::symlink;

    let target = std::fs::read_link(source)
        .with_context(|| format!("failed to read symlink {}", source.display()))?;
    let canonical = checked_symlink_target(source, tree_root)?;
    if target.is_absolute() {
        // Absolute links into the original installation are not relocatable. Materialize them in
        // the bundle instead; relative links retain their original layout-preserving target.
        return materialize_symlink_target(&canonical, destination, tree_root, active_directories);
    }
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    symlink(&target, destination).with_context(|| {
        format!(
            "failed to recreate symlink {} -> {}",
            destination.display(),
            target.display()
        )
    })?;
    Ok(())
}

#[cfg(windows)]
fn copy_symlink(
    source: &Path,
    destination: &Path,
    tree_root: &Path,
    active_directories: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    // Creating symlinks can require privileges on Windows, so materialize links while refusing
    // any target which escapes the managed Python distribution.
    let canonical = checked_symlink_target(source, tree_root)?;
    materialize_symlink_target(&canonical, destination, tree_root, active_directories)
}

fn checked_symlink_target(source: &Path, tree_root: &Path) -> Result<PathBuf> {
    let canonical = std::fs::canonicalize(source)
        .with_context(|| format!("failed to resolve symlink {}", source.display()))?;
    if !canonical.starts_with(tree_root) {
        bail!(
            "refusing to bundle symlink {} because it escapes {}",
            source.display(),
            tree_root.display()
        );
    }
    Ok(canonical)
}

fn materialize_symlink_target(
    source: &Path,
    destination: &Path,
    tree_root: &Path,
    active_directories: &mut std::collections::HashSet<PathBuf>,
) -> Result<()> {
    if source.is_dir() {
        copy_tree_inner(source, destination, tree_root, active_directories)
    } else {
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, destination)?;
        Ok(())
    }
}

fn prepend_dynamic_library_path(command: &mut Command, libdir: &Path) {
    let key = if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else if cfg!(windows) {
        "PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut paths = vec![libdir.to_path_buf()];
    if let Some(existing) = std::env::var_os(key) {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(value) = std::env::join_paths(paths) {
        command.env(key, value);
    }
}

fn append_bundle_rpath(command: &mut Command, bundled_libdir: &Path) {
    let bundled_libdir = bundled_libdir.to_string_lossy().replace('\\', "/");
    let flag = if cfg!(target_os = "macos") {
        Some(format!(
            "-Clink-arg=-Wl,-rpath,@loader_path/python/{bundled_libdir}"
        ))
    } else if cfg!(unix) {
        Some(format!(
            "-Clink-arg=-Wl,-rpath,$ORIGIN/python/{bundled_libdir}"
        ))
    } else {
        None
    };
    let Some(flag) = flag else {
        return;
    };

    if let Some(encoded) = std::env::var_os("CARGO_ENCODED_RUSTFLAGS") {
        let mut value = encoded;
        if !value.is_empty() {
            value.push("\u{1f}");
        }
        value.push(flag.as_str());
        command.env("CARGO_ENCODED_RUSTFLAGS", value);
    } else if let Some(rustflags) = std::env::var_os("RUSTFLAGS") {
        let mut value = rustflags;
        if !value.is_empty() {
            value.push(" ");
        }
        value.push(flag.as_str());
        command.env("RUSTFLAGS", value);
    } else {
        command.env("CARGO_ENCODED_RUSTFLAGS", flag.as_str());
    }
}
