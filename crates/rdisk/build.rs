//! Validates Rake bundle metadata and embeds the installed-resource policy.
use std::{fs, io, path::Path};

fn main() {
    let assets = Path::new("../../assets");
    println!(
        "cargo:rerun-if-changed={}",
        assets.join("icon.svg").display()
    );
    println!("cargo:rerun-if-changed={}", assets.join("agents").display());
    // Rake admits only crate-local resources; source assets stay at the workspace root.
    fs::create_dir_all(".bundle-assets").expect("create bundle staging directory");
    fs::copy(assets.join("icon.svg"), ".bundle-assets/icon.svg")
        .expect("stage the workspace app icon");
    copy_tree(&assets.join("agents"), Path::new(".bundle-assets/agents"))
        .expect("stage workspace agents");
    rake_build::build().expect("rdisk bundle metadata must be valid");
}

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    if destination.exists() {
        fs::remove_dir_all(destination)?;
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}
