//! The firmware's profile: what a build records on the R1 or takes of `profiles/`, and its pull from a running R1 into `profiles/`.

use super::process::{checksum, run};
use super::{BUILT, FIRMWARE_TARGET, kernel, lima, write_out};
use crate::link::Transport;
use crate::link::console::{Console, Refusal};
use crate::{Result, make_empty, of, part, read, remote, workspace_root};
use r1_funcore::domain::console::command::Command;
use std::fs;
use std::path::{Path, PathBuf};

/// What a build does with the firmware's profile; told neither, it records none and takes none.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Profiling {
    /// Record the counts of its Rust's branches and calls (PGO), which the debug shell's `profile` writes into /profile
    Instrument,
    /// Optimize init by profiles/init.profdata
    Use,
}

// Where an instrumented build writes its counts on the R1, in the file rustc names: the root file system, which takes writes from process 1's start.
const DEVICE_PROFILE: &str = "/profile";
// The profile a build takes: what the R1s recorded, merged.
const PROFDATA: &str = "profiles/init.profdata";
// Where under the build's directory a build takes it from: a copy named by its SHA-256, as cargo rebuilds by the flags it is given and not by what a flag's file holds, and cc-rs gives AWS-LC's C the profile its flags name, so that the C and the Rust take one profile.
const TAKEN: &str = "profile";
// Where a pull copies what the R1 recorded before it merges it: the workspace, which the VM sees.
const PULLED: &str = "out/profiles";
// The merged profile as text, and without what never ran, beside what a pull copied.
const WHOLE_TEXT: &str = "whole.proftext";
const RAN_TEXT: &str = "ran.proftext";
// The lines of a record in `llvm-profdata`'s text before its hash, its count of counters and its counters' values (LLVM's `TextInstrProfWriter`).
const FUNC_HASH: &str = "# Func Hash:";
const NUM_COUNTERS: &str = "# Num Counters:";
const COUNTER_VALUES: &str = "# Counter Values:";
// LLVM's code generation, which runs in the linker under LTO, moves the blocks the profile finds cold out of each function, and the linker keeps the hot functions and the parts moved out in sections of their own.
const SPLIT: [&str; 2] =
    ["-Clink-arg=--mllvm=-enable-split-machine-functions", "-Clink-arg=-zkeep-text-section-prefix"];

// LLVM's program of the build's release: run here on Linux, in the VM on macOS.
fn llvm(root: &Path, name: &str) -> std::process::Command {
    let tool = kernel::tool(root, name);
    if cfg!(target_os = "macos") { lima::in_vm(root, tool) } else { std::process::Command::new(tool) }
}

// What a build of the workspace records and takes of `profiles/`: only what it is told to.
pub(super) struct Plan {
    is_recording: bool,
    // The copy of the profile the build takes, by its absolute path, as rustc reads it from the directory of each crate.
    taken: Option<PathBuf>,
}

impl Plan {
    pub(super) fn of(root: &Path, profiling: Option<Profiling>) -> Result<Plan> {
        let is_recording = profiling == Some(Profiling::Instrument);
        if profiling != Some(Profiling::Use) {
            return Ok(Plan { is_recording, taken: None });
        }
        let profdata = root.join(PROFDATA);
        if !profdata.is_file() {
            return Err(format!("{PROFDATA}: no profile to take: r1 profile pull merges one").into());
        }
        let taken = root.join(BUILT).join(TAKEN).join(format!("{}.profdata", checksum(&profdata)?));
        Ok(Plan { is_recording, taken: Some(taken) })
    }

    // Writes the copy of the profile the build takes.
    pub(super) fn write(&self, root: &Path) -> Result<()> {
        match &self.taken {
            Some(taken) => write_out(taken, &read(&root.join(PROFDATA))?),
            None => Ok(()),
        }
    }

    // What cargo is told besides the build's words: Rust flags after `.cargo/config.toml`'s; a recording's `--cfg profile` has the debug shell's `profile` write it, where a cargo feature would change the crates' symbol names, by which a build takes the profile.
    pub(super) fn cargo_args(&self) -> Vec<String> {
        let mut flags = Vec::new();
        if self.is_recording {
            flags.extend([format!("-Cprofile-generate={DEVICE_PROFILE}"), "--cfg".into(), "profile".into()]);
        }
        if let Some(taken) = &self.taken {
            flags.push(format!("-Cprofile-use={}", taken.display()));
            flags.extend(SPLIT.map(String::from));
        }
        // Cargo puts an array of --config after the config file's.
        if flags.is_empty() {
            return Vec::new();
        }
        vec!["--config".to_string(), format!("target.{FIRMWARE_TARGET}.rustflags={flags:?}")]
    }

    // The lines that tell what the build took and records.
    pub(super) fn told(&self) -> Vec<String> {
        let mut lines = vec![format!("profile: {}", if self.taken.is_some() { PROFDATA } else { "none" })];
        if self.is_recording {
            lines.push(format!("records: {DEVICE_PROFILE}"));
        }
        lines
    }
}

// Where a pull copies the R1's profile directory.
fn copied(pulled: &Path) -> PathBuf {
    pulled.join(DEVICE_PROFILE.trim_start_matches('/'))
}

// Has the R1 write the profile it counts and copies what it recorded into `pulled`, in place of what was there; a build that records nothing refuses the write and holds no /profile.
fn fetch(console: &mut Console<impl Transport>, pulled: &Path) -> Result<()> {
    match console.run(&Command::Profile, remote::show) {
        Err(e) if e.is::<Refusal>() => eprintln!("profile: {e}"),
        written => written?,
    }
    make_empty(pulled)?;
    match remote::pull(console, DEVICE_PROFILE, &copied(pulled)) {
        Err(e) if e.is::<Refusal>() => Ok(()),
        copied => copied,
    }
}

// A profile in `llvm-profdata`'s text without the functions whose counters are all zero, and how many it keeps and leaves out. LLVM marks such a function cold, which is then optimized for size, while one without a record is compiled as without a profile (`annotateAllFunctions` in LLVM's `PGOInstrumentation.cpp`): so what the R1 did not run costs nothing where it runs after all.
fn ran_only(text: &str) -> (String, usize, usize) {
    let (mut kept, mut ran, mut unrun, mut is_dropping) = (String::with_capacity(text.len()), 0, 0, false);
    for block in text.split("\n\n").map(|block| block.trim_matches('\n')) {
        let lines: Vec<&str> = block.lines().collect();
        let at = |mark: &str| lines.iter().position(|line| *line == mark);
        let Some(hash) = at(FUNC_HASH) else {
            // A record's bitmap ends in a blank line, and what follows it is still the record's.
            if !is_dropping && !block.is_empty() {
                kept.push_str(block);
                kept.push_str("\n\n");
            }
            continue;
        };
        let counters = at(NUM_COUNTERS).and_then(|line| lines.get(line + 1)?.parse::<usize>().ok());
        let values = at(COUNTER_VALUES).map_or(&[][..], |line| &lines[line + 1..]);
        let has_run = counters.is_none_or(|count| values.iter().take(count).any(|value| *value != "0"));
        if has_run {
            ran += 1
        } else {
            unrun += 1
        }
        is_dropping = !has_run;
        // A record begins with the function's name, on the line before its hash; what stands before it is the profile's head.
        let block = if has_run { block.to_string() } else { lines[..hash.saturating_sub(1)].join("\n") };
        if !block.is_empty() {
            kept.push_str(&block);
            kept.push_str("\n\n");
        }
    }
    (kept, ran, unrun)
}

// Merges the profile and what a pull copied into the profile's place, without the functions that never ran.
fn merge(root: &Path, pulled: &Path, raw: &[PathBuf]) -> Result<()> {
    let (merged, partial) = (root.join(PROFDATA), part(&root.join(PROFDATA)));
    if let Some(parent) = merged.parent() {
        fs::create_dir_all(parent).map_err(|e| of(parent, e))?;
    }
    let profdata = || llvm(root, "llvm-profdata");
    let (whole, ran) = (pulled.join(WHOLE_TEXT), pulled.join(RAN_TEXT));
    run(profdata().args(["merge", "-o"]).arg(&partial).args(merged.is_file().then_some(&merged)).args(raw))?;
    run(profdata().args(["merge", "--text", "-o"]).arg(&whole).arg(&partial))?;
    let (text, kept, dropped) = ran_only(&fs::read_to_string(&whole).map_err(|e| of(&whole, e))?);
    fs::write(&ran, text).map_err(|e| of(&ran, e))?;
    run(profdata().args(["merge", "-o"]).arg(&partial).arg(&ran))?;
    fs::rename(&partial, &merged).map_err(|e| of(&merged, e))?;
    let bytes = fs::metadata(&merged).map_err(|e| of(&merged, e))?.len();
    eprintln!("{PROFDATA}: {bytes} bytes, {kept} functions that ran, {dropped} that did not left out");
    Ok(())
}

// Has a running R1 write the profile it counts, copies what it recorded, merges it into `profiles/` with what is there, and has the R1 delete what was merged, which its next write counts anew from nothing, so that no pull counts a stretch of use twice.
pub(crate) fn pull(console: &mut Console) -> Result<()> {
    let root = workspace_root();
    let pulled = root.join(PULLED);
    fetch(console, &pulled)?;
    // A directory the R1 did not hold is not copied.
    let raw: Vec<PathBuf> = match fs::read_dir(copied(&pulled)) {
        Ok(entries) => entries.map(|entry| entry.map(|entry| entry.path())).collect::<std::io::Result<_>>()?,
        Err(_) => Vec::new(),
    };
    if raw.is_empty() {
        return Err("the R1 recorded no profile: r1 build --profile instrument builds one that does".into());
    }
    merge(&root, &pulled, &raw)?;
    for name in raw.iter().filter_map(|path| path.file_name()) {
        console.run(&Command::Remove(format!("{DEVICE_PROFILE}/{}", name.to_string_lossy())), remote::show)?;
    }
    fs::remove_dir_all(&pulled).map_err(|e| of(&pulled, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::console::samples::{self, console};
    use crate::remote::samples::Device;

    #[test]
    fn plans_take_and_record() {
        let root = std::env::temp_dir().join(format!("r1-profile-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let args = |profiling| Plan::of(&root, profiling).unwrap().cargo_args();
        assert!(args(None).is_empty(), "told nothing, the build stays as it is");
        assert!(
            Plan::of(&root, Some(Profiling::Use)).is_err(),
            "and told to take a profile there is none of, it stops"
        );
        let rustflags = |flags: &str| format!("target.{FIRMWARE_TARGET}.rustflags=[{flags}]");
        let instrument = ["--config".to_string(), rustflags("\"-Cprofile-generate=/profile\", \"--cfg\", \"profile\"")];
        assert_eq!(args(Some(Profiling::Instrument)), instrument, "no feature, which would rename the crate's symbols");
        fs::create_dir_all(root.join("profiles")).unwrap();
        let used = |counts: &[u8]| {
            fs::write(root.join(PROFDATA), counts).unwrap();
            let taken =
                root.join(BUILT).join(TAKEN).join(format!("{}.profdata", checksum(&root.join(PROFDATA)).unwrap()));
            format!(
                "\"-Cprofile-use={}\", \"-Clink-arg=--mllvm=-enable-split-machine-functions\", \"-Clink-arg=-zkeep-text-section-prefix\"",
                taken.display()
            )
        };
        let first = used(b"counts");
        assert_eq!(args(Some(Profiling::Instrument)), instrument, "what it counts is taken of no profile");
        assert!(args(None).is_empty(), "a profile that lies there is taken only where the build is told to");
        assert_eq!(
            args(Some(Profiling::Use)),
            ["--config".to_string(), rustflags(&first)],
            "the profile by its content, and the cold blocks split off by it"
        );
        let second = used(b"more counts");
        assert_ne!(first, second, "another profile is another flag, which has cargo build the C anew");
        assert_eq!(args(Some(Profiling::Use)), ["--config".to_string(), rustflags(&second)]);
        let using = Plan::of(&root, Some(Profiling::Use)).unwrap();
        assert_eq!(using.told(), ["profile: profiles/init.profdata"]);
        assert!(!root.join(BUILT).exists(), "a plan alone writes nothing");
        using.write(&root).unwrap();
        assert_eq!(fs::read(using.taken.unwrap()).unwrap(), b"more counts", "the copy the flags name");
        assert_eq!(Plan::of(&root, None).unwrap().told(), ["profile: none"]);
        let recording = Plan::of(&root, Some(Profiling::Instrument)).unwrap();
        assert_eq!(recording.told(), ["profile: none", "records: /profile"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unrun_functions_left_out() {
        let record = |name: &str, counts: &[u64], tail: &str| {
            let values: String = counts.iter().map(|count| format!("{count}\n")).collect();
            format!("{name}\n{FUNC_HASH}\n7\n{NUM_COUNTERS}\n{}\n{COUNTER_VALUES}\n{values}{tail}\n", counts.len())
        };
        let head = "# IR level Instrumentation Flag\n:ir\n";
        let calls = "# Num Value Kinds:\n1\n# ValueKind = IPVK_IndirectCallTarget:\n0\n# NumValueSites:\n1\n0\n";
        let bitmap = "# Num Bitmap Bytes:\n$1\n# Bitmap Byte Values:\n0x0\n\n";
        let text = format!(
            "{head}{}{}{}{}",
            record("cold", &[0, 0], ""),
            record("hot", &[3, 0], calls),
            record("measured", &[0], bitmap),
            record("last", &[0, 1], "")
        );
        let (kept, ran, unrun) = ran_only(&text);
        assert_eq!(
            (ran, unrun),
            (2, 2),
            "the first record stands behind the head, a bitmap's record holds a blank line"
        );
        assert_eq!(
            kept,
            format!("{}\n\n{}{}", head.trim_end(), record("hot", &[3, 0], calls), record("last", &[0, 1], "")),
            "the head and what ran, as written"
        );
    }

    #[test]
    fn fetch_copies_what_is_there() {
        let pulled = std::env::temp_dir().join(format!("r1-profile-pull-{}", std::process::id()));
        fs::create_dir_all(pulled.join("profile")).unwrap();
        fs::write(pulled.join("profile/stale.profraw"), b"an earlier pull's").unwrap();
        let mut r1 = console(Device::keeping(&[("/profile/default_1.profraw", b"raw counts")]), None);
        fetch(&mut r1, &pulled).unwrap();
        assert_eq!(samples::device(&mut r1).taken[0], "profile", "the R1 writes its counts first");
        assert_eq!(fs::read(pulled.join("profile/default_1.profraw")).unwrap(), b"raw counts");
        assert!(!pulled.join("profile/stale.profraw").exists(), "what an earlier pull left is gone");
        fetch(&mut console(Device::default(), None), &pulled).unwrap();
        assert!(
            !pulled.join("profile/default_1.profraw").exists(),
            "an R1 that holds no profile leaves no counts here"
        );
        fs::remove_dir_all(pulled).unwrap();
    }
}
