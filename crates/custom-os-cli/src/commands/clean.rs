use std::fs;
use std::path::Path;

use crate::project::{GENERATED_DIR, canonical_directory};

pub fn execute(root: &Path) -> Result<(), String> {
    let root = canonical_directory(root, "project")?;
    let generated = root.join(GENERATED_DIR);
    let Ok(metadata) = fs::symlink_metadata(&generated) else {
        println!("nothing to clean: {} does not exist", generated.display());
        return Ok(());
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "refusing to clean non-directory or symlink {}",
            generated.display()
        ));
    }
    fs::remove_dir_all(&generated)
        .map_err(|error| format!("cannot remove {}: {error}", generated.display()))?;
    println!("removed generated artifacts: {}", generated.display());
    Ok(())
}
