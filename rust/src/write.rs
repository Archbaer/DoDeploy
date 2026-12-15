use std::fs;
use std::path::Path;

use indexmap::IndexMap;

pub fn write_tf_fileset(
    dir: &str,
    files: &IndexMap<String, String>,
) -> Result<Vec<String>, String> {
    fs::create_dir_all(dir).map_err(|error| format!("cannot create output directory: {error}"))?;

    let mut written = Vec::new();
    let mut failures = Vec::new();
    for (name, content) in files {
        match fs::write(Path::new(dir).join(name), content) {
            Ok(()) => written.push(name.clone()),
            Err(error) => failures.push((name.clone(), error.to_string())),
        }
    }

    if !failures.is_empty() {
        let names = failures
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "failed to write {} file(s): {names}",
            failures.len()
        ));
    }
    Ok(written)
}
