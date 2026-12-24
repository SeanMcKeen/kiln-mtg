//! Generate committed workbench artifacts, or verify them with --check.

use std::{error::Error, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let check = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [arg] if arg == "--check" => true,
        _ => return Err("usage: export_workspace [--check]".into()),
    };
    let crate_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut artifacts = Vec::new();
    for (name, value) in kiln_protocol::workspace::schemas() {
        artifacts.push((
            crate_root.join("schemas/workspace").join(name),
            serde_json::to_string_pretty(&value)? + "\n",
        ));
    }
    artifacts.push((
        crate_root.join("../../ui/src/lib/protocol/workspace.ts"),
        kiln_protocol::workspace::typescript()?,
    ));
    for (path, text) in artifacts {
        if check {
            if std::fs::read_to_string(&path)? != text {
                return Err(format!("{} is stale; run export_workspace", path.display()).into());
            }
        } else {
            std::fs::create_dir_all(path.parent().ok_or("artifact has no parent")?)?;
            std::fs::write(path, text)?;
        }
    }
    Ok(())
}
