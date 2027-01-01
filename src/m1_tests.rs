use super::*;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::process::Command;

#[test]
#[ignore = "isolated Blood M1 rehearsal"]
fn rehearsal() -> Result<()> {
    if let Some(mode) = std::env::var_os("FORGE_M1_STORE") {
        let root = fs::canonicalize(std::env::current_dir()?)?;
        let meta = fs::symlink_metadata(&root)?;
        ensure!(
            root.parent() == Some(fs::canonicalize("/tmp")?.as_path())
                && root
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("forge-m1-")
                && meta.mode() & 0o777 == 0o700
                && fs::read_to_string(root.join("guard"))?
                    == format!("{}:{}", meta.dev(), meta.ino()),
            "not a rehearsal"
        );
        let write = mode == "recover";
        ensure!(write || mode == "v1", "unknown rehearsal mode");
        let dir = root.join(if write { "copy/store" } else { "source/store" });
        ensure!(fs::canonicalize(&dir)? == dir, "indirect store");
        let s = state::Store::access(&dir, write)?;
        let mut views = std::collections::BTreeMap::new();
        for (shelf, catalog) in [
            ("drafts", &s.index.drafts),
            ("active", &s.index.active),
            ("retired", &s.index.retired),
            ("replaced", &s.index.replaced),
        ] {
            for (key, item) in catalog {
                views.insert(
                    format!("{shelf}/{key}"),
                    item.markdown(key.split('~').next().unwrap()),
                );
            }
        }
        let out = serde_json::json!({"index": s.index, "views": views});
        fs::write(root.join("oracle.json"), serde_json::to_vec(&out)?)?;
        return Ok(());
    }
    let dir = tempfile_root()?;
    let result = Command::new("python3")
        .args(["-IB", "scripts/test-m1.py"])
        .arg(&dir)
        .arg(std::env::current_exe()?)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status();
    fs::remove_dir_all(dir)?;
    ensure!(result?.success(), "M1 rehearsal failed");
    Ok(())
}

fn tempfile_root() -> Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let dir = fs::canonicalize("/tmp")?.join(format!("forge-m1-{}-{stamp}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}
