use pyhost::{Error, PythonBuilder, RuntimeOptions};

#[test]
fn provisions_and_runs_inside_a_host_with_tracing() -> pyhost::Result<()> {
    tracing_subscriber::fmt()
        .with_test_writer()
        .try_init()
        .expect("test process should not already have a tracing subscriber");

    let root = tempfile::tempdir().map_err(|source| pyhost::Error::Io {
        path: std::path::PathBuf::from("<temporary-environment-root>"),
        source,
    })?;
    let python = PythonBuilder::new()
        .application_id("pyhost-in-process-test")
        .environment_root(root.path())
        .build()?;

    python.exec("value = 40")?;
    let answer: i64 = python.eval("value + 2")?;
    assert_eq!(answer, 42);

    let output = python.exec_capture("print('out'); import sys; print('err', file=sys.stderr)")?;
    assert_eq!(output.stdout, "out\n");
    assert_eq!(output.stderr, "err\n");
    let prefix = normalize(python.eval::<String>("__import__('sys').prefix")?);
    let expected = normalize(python.manifest().environment_root.to_string_lossy());
    assert_eq!(prefix, expected);

    let reused = PythonBuilder::new()
        .application_id("pyhost-in-process-test")
        .environment_root(root.path())
        .build()?;
    assert_eq!(
        reused.manifest().generation_digest,
        python.manifest().generation_digest
    );

    let conflict = PythonBuilder::new()
        .application_id("pyhost-in-process-test")
        .environment_root(root.path())
        .runtime_options(RuntimeOptions {
            write_bytecode: false,
            ..RuntimeOptions::default()
        })
        .build()
        .expect_err("a different runtime configuration must not replace live CPython");
    assert!(matches!(conflict, Error::RuntimeConflict { .. }));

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
