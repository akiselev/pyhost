use std::time::Duration;

use pyhost::{PythonBuilder, SecurityPolicy};

fn main() -> pyhost::Result<()> {
    let python = PythonBuilder::new()
        .application_id("pyhost-basic-example")
        .with_requirements(["numpy>=1.0"])
        .security_policy(
            SecurityPolicy::default().minimum_release_age(Duration::from_secs(7 * 24 * 60 * 60)),
        )
        .with_progress(|event| eprintln!("{:?}: {}", event.kind, event.message))
        .build()?;

    python.exec("import numpy as np")?;
    let result: i64 = python.eval("int(np.arange(10).sum())")?;
    println!("result={result}");
    Ok(())
}
