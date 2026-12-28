//! The build on macOS: the same build, run in the Linux of the Lima VM that `scripts/setupcodebase.sh` makes from `lima/r1metal.yaml`, which sees the workspace at its path on the Mac.

use super::process::run;
use super::profile::Profiling;
use crate::{Result, workspace_root};
use clap::ValueEnum;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

// The VM's name.
pub(super) const VM: &str = "r1metal";
// The script that, in the VM, puts its own disk back at the workspace's places a removal on the Mac took it off, before it runs a command.
const DISK: &str = "scripts/vmdisk.sh";

// The command that runs `program` in the VM, started if it is not running, from the workspace, which the VM sees at its path on the Mac, its own disk put back first.
pub(super) fn in_vm(root: &Path, program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new("limactl");
    command.args(["shell", "--start", "--workdir"]).arg(root).arg(VM).arg(DISK).arg(program);
    command
}

// The command that runs `r1` in the VM.
fn r1_in_vm(root: &Path) -> Command {
    let mut command = in_vm(root, "cargo");
    command.arg("r1");
    command
}

// Runs `r1` with these words in the VM.
pub(crate) fn r1(words: &[&str]) -> Result<()> {
    run(r1_in_vm(&workspace_root()).args(words))
}

// A path as the VM has it, each `..` taken with the directory before it; an error for one outside the workspace, the one directory of the Mac the VM sees.
fn seen(root: &Path, path: &Path) -> Result<PathBuf> {
    let mut seen = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        if part == Component::ParentDir {
            seen.pop();
        } else {
            seen.push(part);
        }
    }
    if seen.starts_with(root) {
        Ok(seen)
    } else {
        Err(format!("{}: the VM sees only the workspace, {}", seen.display(), root.display()).into())
    }
}

// Builds in the VM into the paths given.
pub(super) fn build(
    stock: &Path,
    out: &Path,
    overlay_out: &Path,
    extras: bool,
    profiling: Option<Profiling>,
) -> Result<()> {
    let root = &workspace_root();
    let mut command = r1_in_vm(root);
    command.arg("build");
    for (flag, path) in [("--stock", stock), ("--out", out), ("--overlay", overlay_out)] {
        command.arg(flag).arg(seen(root, path)?);
    }
    if extras {
        command.arg("--enable-extras");
    }
    if let Some(value) = profiling.and_then(|profiling| profiling.to_possible_value()) {
        command.arg("--profile").arg(value.get_name());
    }
    run(&mut command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_the_vm_sees() {
        let seen = |path: &str| seen(Path::new("/work/r1metal"), Path::new(path)).ok();
        let image = Some(PathBuf::from("/work/r1metal/out/boot.img"));
        assert_eq!(seen("/work/r1metal/out/boot.img"), image);
        assert_eq!(seen("/work/r1metal/crates/flasher/../../out/boot.img"), image, "a way up that stays inside");
        assert_eq!(seen("/work/r1metal/../boot.img"), None, "one that leads out");
        assert_eq!(seen("/work/r1metal-2/out/boot.img"), None, "a directory beside it");
    }
}
