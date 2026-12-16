//! The programs the build runs: each has to succeed, and says which it was if it does not.

use crate::{Result, of, part, to_hex};
use aws_lc_rs::digest;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;

// Runs a command to its end; an error if it cannot start or does not succeed.
pub(super) fn run(command: &mut Command) -> Result<()> {
    let status = command.status().map_err(|e| format!("{command:?}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{command:?} failed: {status}").into()) }
}

// The SHA-256 of a file, as `sha256sum` prints it.
pub(super) fn checksum(file: &Path) -> Result<String> {
    let mut input = BufReader::new(File::open(file).map_err(|e| of(file, e))?);
    let mut sum = digest::Context::new(&digest::SHA256);
    loop {
        let read = input.fill_buf().map_err(|e| of(file, e))?;
        if read.is_empty() {
            return Ok(to_hex(sum));
        }
        sum.update(read);
        let taken = read.len();
        input.consume(taken);
    }
}

// Makes sure a file is the one whose SHA-256 is `sha256`.
fn hold_to(file: &Path, sha256: &str) -> Result<()> {
    let found = checksum(file)?;
    if found == sha256 { Ok(()) } else { Err(of(file, format!("its SHA-256 is {found}, not {sha256}"))) }
}

// Fetches an archive unless it is there, held to its SHA-256 before it is put in place, as one that is there is too.
pub(super) fn fetch_archive(url: &str, sha256: &str, archive: &Path) -> Result<()> {
    if archive.exists() {
        return hold_to(archive, sha256);
    }
    eprintln!("fetching {url}");
    if let Some(parent) = archive.parent() {
        fs::create_dir_all(parent).map_err(|e| of(parent, e))?;
    }
    let partial = part(archive);
    run(Command::new("curl").args(["-sSfL", "-o"]).arg(&partial).arg(url))?;
    hold_to(&partial, sha256)?;
    fs::rename(&partial, archive).map_err(|e| of(archive, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetched_archive_held_to_its_sum() {
        let root = std::env::temp_dir().join(format!("r1-fetch-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let (served, archive) = (root.join("served"), root.join("archives/made.tar.gz"));
        fs::write(&served, b"abc").unwrap();
        let (url, sum) = (format!("file://{}", served.display()), checksum(&served).unwrap());
        assert!(fetch_archive(&url, &"0".repeat(64), &archive).is_err() && !archive.exists(), "not put in place");
        fetch_archive(&url, &sum, &archive).unwrap();
        assert_eq!(fs::read(&archive).unwrap(), b"abc", "fetched anew over what was refused");
        fs::write(&archive, b"another").unwrap();
        let refused = fetch_archive(&url, &sum, &archive).unwrap_err().to_string();
        assert!(refused.ends_with(&format!(", not {sum}")), "one that is there is held to it too: {refused}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn checksum_vectors() {
        let file = std::env::temp_dir().join(format!("r1-checksum-{}", std::process::id()));
        // The vectors of FIPS 180-2 for SHA-256: "abc", and a million times "a", which no one read brings.
        let vectors: [(&[u8], &str); 2] = [
            (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (&[b'a'; 1_000_000], "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"),
        ];
        for (bytes, sum) in vectors {
            fs::write(&file, bytes).unwrap();
            assert_eq!(checksum(&file).unwrap(), sum, "{} bytes", bytes.len());
        }
        fs::remove_file(&file).unwrap();
        let missing = checksum(&file).unwrap_err().to_string();
        assert!(missing.starts_with(&format!("{}: ", file.display())), "{missing}");
    }
}
