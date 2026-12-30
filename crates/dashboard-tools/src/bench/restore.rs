//! Restore archived measurements into a separate Criterion directory without overwriting existing files.
use core::array::from_fn;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use super::{RAW, USAGE, event, files, read, simple, sources};

/// Restore the named measurement set in `args` under `root`, requiring byte equality on repeated restores.
/// Return the completed restore summary for the CLI to publish.
///
/// A second restore accepts identical samples but refuses to replace altered evidence. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return malformed name, missing files, conflict and I/O errors. An interrupted copy can leave partial new files.
pub(super) fn run(
    root: &Path,
    args: &[OsString],
) -> Result<String, String> {
    let mut words = args.iter();
    let [Some(value), None] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    let name = value.to_str().ok_or(USAGE)?;
    simple(name)?;
    let baseline = root.join("host/baselines").join(name);
    let criterion = root.join("host/target/criterion");
    super::directories(root, &baseline)?;
    let inputs = sources::tree_files(&baseline)?;
    let mut pending = Vec::new();
    let mut count = 0_usize;
    for fixture in inputs.iter().filter_map(|path| path.strip_suffix("/estimates.json")) {
        count = count.checked_add(1).ok_or("measurement count overflow")?;
        let target = format!("{fixture}/{name}");
        let directory = criterion.join(&target);
        super::directories(root, &directory)?;
        let exists = directory.try_exists().map_err(|error| error.to_string())?;
        let members = sources::tree_files(&baseline.join(fixture))?;
        if RAW.iter().any(|&file| !members.contains(file)) {
            return Err("incomplete raw files in benchmark baseline".into());
        }
        for file in &members {
            let source = read(&baseline, &format!("{fixture}/{file}"))?;
            if exists && read(&criterion, &format!("{target}/{file}"))? != source {
                return Err("existing Criterion baseline differs".into());
            }
        }
        if !exists {
            pending.push((fixture, directory, members));
        }
    }
    if count == 0 {
        return Err("empty benchmark baseline".into());
    }
    let restored = pending.len();
    event("bench", "restore", format_args!("fixtures={count} new={restored}"))?;
    for (fixture, directory, members) in pending {
        for file in members {
            let target = directory.join(&file);
            let parent = target.parent().ok_or("missing measurement directory")?;
            super::directories(root, parent)?;
            fs::create_dir_all(parent).map_err(|error| format!("create Criterion directory: {error}"))?;
            files::create(&target, &read(&baseline, &format!("{fixture}/{file}"))?)?;
        }
    }
    Ok(format!("Baseline {name}: {restored} measurement directories restored"))
}
