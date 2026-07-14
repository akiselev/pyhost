use pyhost::PythonBuilder;
use pyo3::prelude::*;
use pyo3::types::PyModule;

fn main() -> pyhost::Result<()> {
    let python = PythonBuilder::new()
        .application_id("desktop-plugin-host")
        .with_requirements(["pydantic>=2"])
        .build()?;

    python.with_python(|py| {
        let module = PyModule::from_code(
            py,
            c"\ndef activate(host):\n    return {'plugin': 'example', 'host': host}\n",
            c"plugin.py",
            c"desktop_plugin",
        )?;
        let result = module.getattr("activate")?.call1(("pyhost",))?;
        let rendered: String = result.str()?.extract()?;
        println!("{rendered}");
        Ok(())
    })?;
    Ok(())
}
