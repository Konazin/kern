//! `kern update`: puts the latest version in place of this one. Kern never looks for versions by itself.

use std::ffi::OsStr;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::{env, fs, io};

use sha2::{Digest, Sha256};

use crate::language::t;

const LATEST: &str = "https://github.com/Konazin/kern/releases/latest/download";

/// Name of the file made for this system, as `release.yml` calls it.
fn asset() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => Some("kern-linux-x86_64"),
        ("linux", "aarch64") => Some("kern-linux-aarch64"),
        ("macos", "aarch64") => Some("kern-macos-aarch64"),
        ("macos", "x86_64") => Some("kern-macos-x86_64"),
        ("windows", "x86_64") => Some("kern-windows-x86_64.exe"),
        _ => None,
    }
}

pub fn run() -> Result<ExitCode, String> {
    let texts = t();
    let asset = asset().ok_or(texts.no_build)?;
    // The name that was called may be a link; what changes is the file.
    let program = env::current_exe().and_then(fs::canonicalize).map_err(|error| error.to_string())?;
    clean(&program);
    let current = env!("CARGO_PKG_VERSION");
    let latest = text("VERSION")?;
    if numbers(&latest) <= numbers(current) {
        println!("{}", (texts.already_latest)(current));
        return Ok(ExitCode::SUCCESS);
    }
    println!("{}", (texts.updating)(current, &latest));
    let hash = listed(&text("SHA256SUMS")?, asset).ok_or(texts.wrong_version)?;

    // Next to the program, because a file only takes the place of another at once on the same disk.
    let folder = program.parent().ok_or(texts.no_home)?;
    let new = tempfile::Builder::new().prefix(".kern-").tempfile_in(folder);
    let new = new.map_err(|error| format!("{}: {error}", folder.display()))?.into_temp_path();
    curl(&[OsStr::new("--output"), new.as_os_str()], asset)?;
    if sha256(&new).map_err(|error| error.to_string())? != hash {
        return Err(texts.wrong_version.into());
    }
    replace(&new, &program).map_err(|error| format!("{}: {error}", program.display()))?;
    println!("{}", (texts.updated)(&latest));
    Ok(ExitCode::SUCCESS)
}

fn text(name: &str) -> Result<String, String> {
    let output = curl(&[], name)?;
    Ok(String::from_utf8_lossy(&output).trim().to_string())
}

fn curl(options: &[&OsStr], name: &str) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--connect-timeout", "20"])
        .args(options)
        .arg(format!("{LATEST}/{name}"))
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => Ok(output.stdout),
        Ok(output) => Err((t().no_version)(String::from_utf8_lossy(&output.stderr).trim())),
        Err(error) => Err((t().no_version)(&format!("curl: {error}"))),
    }
}

/// A version as numbers. Whatever is not one counts as the oldest, so it is never installed.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.trim_start_matches('v').split('.').map(|part| part.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// The hash of a file in the format of `sha256sum`.
fn listed(sums: &str, name: &str) -> Option<String> {
    let line =
        sums.lines().find(|line| line.split_whitespace().nth(1).map(|n| n.trim_start_matches('*')) == Some(name));
    line?.split_whitespace().next().map(str::to_lowercase)
}

fn sha256(file: &Path) -> io::Result<String> {
    let hash = Sha256::digest(fs::read(file)?);
    Ok(hash.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    }))
}

/// Windows does not let a running program be replaced, but lets it change its name.
fn old(program: &Path) -> PathBuf {
    program.with_extension("old")
}

fn replace(new: &Path, program: &Path) -> io::Result<()> {
    fs::set_permissions(new, fs::metadata(program)?.permissions())?;
    if cfg!(windows) {
        fs::rename(program, old(program))?;
    }
    fs::rename(new, program).inspect_err(|_| {
        if cfg!(windows) {
            let _ = fs::rename(old(program), program);
        }
    })
}

/// What the update before this one left behind.
fn clean(program: &Path) {
    if cfg!(windows) {
        let _ = fs::remove_file(old(program));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_version_counts() {
        assert!(numbers("1.10.0") > numbers("1.9.3"));
        assert!(numbers("v2.0.0") > numbers("1.9.3"));
        for bad in ["", "<html>", "1.0", "1.0.0.0", "1.0.0-beta"] {
            assert!(numbers(bad) < numbers("0.0.0"), "{bad}");
        }
        assert!(numbers(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn each_file_has_its_hash() {
        let sums = "AA11  kern-linux-x86_64\nbb22 *kern-windows-x86_64.exe\n";
        assert_eq!(listed(sums, "kern-linux-x86_64").as_deref(), Some("aa11"));
        assert_eq!(listed(sums, "kern-windows-x86_64.exe").as_deref(), Some("bb22"));
        assert_eq!(listed(sums, "kern"), None);
    }

    #[test]
    fn the_new_program_takes_the_place_of_the_old_one() {
        let folder = tempfile::tempdir().unwrap();
        let (program, new) = (folder.path().join("kern"), folder.path().join("new"));
        fs::write(&program, "old").unwrap();
        fs::write(&new, "new").unwrap();
        replace(&new, &program).unwrap();
        assert_eq!(fs::read_to_string(&program).unwrap(), "new");
        clean(&program);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
