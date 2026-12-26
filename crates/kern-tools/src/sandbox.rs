//! Runs an approved command where it can only change the project. On Linux this is bubblewrap, the same small program
//! that Flatpak uses. Other systems have nothing yet, and the interfaces say so.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use tempfile::TempDir;

use crate::process::find_program;

/// What programs need from the home folder. The rest of it, passwords and keys included, does not exist inside.
const TOOLS: &[&str] = &[
    ".local/bin",
    ".local/lib",
    ".local/share/uv",
    ".local/share/pnpm",
    ".local/share/mise",
    ".cache/ms-playwright",
    ".rustup",
    ".nvm",
    ".pyenv",
    ".bun",
    ".deno",
    ".sdkman",
    ".gitconfig",
    ".config/git/config",
    ".config/git/ignore",
];
/// The parts of `~/.cargo` without the login of crates.io.
const CARGO: &[&str] = &["bin", "config.toml", "env"];
/// What was already downloaded. Only a command with internet may add to it.
const DOWNLOADS: &[&str] = &["go/pkg/mod", ".m2/repository"];
/// Kept out even when the project is the whole home folder.
const SECRETS: &[&str] =
    &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gh", ".local/share/keyrings"];
/// Without these there are no names on the internet, since `/etc/resolv.conf` is often a link to one of them.
const RESOLVERS: &[&str] = &["/run/systemd/resolve", "/run/resolvconf", "/run/NetworkManager"];

static BUBBLEWRAP: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let program = find_program("bwrap", Path::new("/"))?;
    // Some systems have the program and still forbid what it does.
    try_out(&program, &[]).then_some(program)
});

/// Whether a folder can seem writable while what is written goes to the memory. It needs bubblewrap 0.11.
static LAYERS: LazyLock<bool> = LazyLock::new(|| {
    let Some((program, home)) = BUBBLEWRAP.as_deref().zip(std::env::home_dir()) else { return false };
    try_out(program, &["--overlay-src".as_ref(), home.as_os_str(), "--tmp-overlay".as_ref(), home.as_os_str()])
});

fn try_out(program: &Path, options: &[&OsStr]) -> bool {
    Command::new(program)
        .args(["--unshare-all", "--die-with-parent", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"])
        .args(options)
        .args(["--", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether this system can hold commands inside the project.
pub fn available() -> bool {
    BUBBLEWRAP.is_some()
}

pub struct Sandbox {
    /// Stands in for the home folder and stays between sessions, so caches are not filled again each time.
    home: PathBuf,
    /// Seen as `/tmp`. On the disk, because memory is what a weak computer lacks.
    temporary: TempDir,
    /// Other folders that commands may read.
    folders: Vec<PathBuf>,
}

impl Sandbox {
    /// `None` where the system has no way to do it.
    pub fn open(data: &Path, folders: &[PathBuf]) -> io::Result<Option<Self>> {
        if !available() {
            return Ok(None);
        }
        let home = data.join("sandbox");
        std::fs::create_dir_all(&home)?;
        Ok(Some(Self { home, temporary: tempfile::Builder::new().prefix("kern-").tempdir()?, folders: folders.into() }))
    }

    /// The command that runs `program` inside.
    pub fn wrap(
        &self,
        program: &Path,
        args: &[String],
        project: &Path,
        folders: &[PathBuf],
        internet: bool,
    ) -> Command {
        let mut command = Command::new(BUBBLEWRAP.as_deref().unwrap_or(Path::new("bwrap")));
        command.args(self.options(program, project, folders, internet)).arg("--").arg(program).args(args);
        command
    }

    fn options(&self, program: &Path, project: &Path, folders: &[PathBuf], internet: bool) -> Vec<OsString> {
        let mut options = Options::default();
        options.flags(&["--unshare-all", "--die-with-parent", "--new-session", "--ro-bind", "/", "/"]);
        if internet {
            options.flags(&["--share-net"]);
        }
        // `/run` has the doors to the rest of the session: D-Bus, Docker, the screen.
        options.flags(&["--dev", "/dev", "--proc", "/proc"]);
        // Where one of these is a link, what matters is the folder that it leads to.
        for hidden in ["/run", "/home", "/root"] {
            if Path::new(hidden).symlink_metadata().is_ok_and(|kind| kind.is_dir()) {
                options.flags(&["--tmpfs", hidden]);
            }
        }
        options.mount("--bind", self.temporary.path(), Path::new("/tmp"));
        options.mount("--bind", self.temporary.path(), Path::new("/var/tmp"));
        if internet {
            RESOLVERS.iter().for_each(|path| options.mount("--ro-bind-try", Path::new(path), Path::new(path)));
        }

        let home = std::env::home_dir().and_then(|home| dunce::canonicalize(home).ok());
        let home = home.filter(|home| home.is_absolute() && home.parent().is_some());
        if let Some(home) = &home {
            options.mount("--bind", &self.home, home);
            let show = |options: &mut Options, how, path: PathBuf| {
                if path.exists() {
                    options.mount(how, &path, &path);
                }
            };
            TOOLS.iter().for_each(|tool| show(&mut options, "--ro-bind", home.join(tool)));
            for folder in program_folders(program, home) {
                show(&mut options, "--ro-bind", folder);
            }
            let cargo = std::env::var_os("CARGO_HOME").map_or_else(|| home.join(".cargo"), PathBuf::from);
            CARGO.iter().for_each(|part| show(&mut options, "--ro-bind", cargo.join(part)));
            // Maven writes there even to read what is there, so without internet its changes last as long as it runs.
            let downloads = match internet {
                true => "--bind",
                false if *LAYERS => "--tmp-overlay",
                false => "--ro-bind",
            };
            for path in DOWNLOADS.iter().map(|path| home.join(path)).chain([cargo.join("registry"), cargo.join("git")])
            {
                show(&mut options, downloads, path);
            }
        }
        for folder in self.folders.iter().chain(folders) {
            options.mount("--ro-bind-try", folder, folder);
        }

        options.mount("--bind", project, project);
        // A changed hook or config would run code later, outside.
        let git = project.join(".git");
        if git.is_dir() {
            let hooks = git.join("hooks");
            // Only what exists can be protected.
            let _ = std::fs::create_dir(&hooks);
            // A mount of its own cannot be renamed, so nobody puts another folder in its place.
            options.mount("--bind", &git, &git);
            [hooks, git.join("config")].iter().for_each(|path| options.mount("--ro-bind-try", path, path));
        } else {
            // In a worktree it is a file that says where the repository is.
            options.mount("--ro-bind-try", &git, &git);
        }
        for secret in home.iter().flat_map(|home| SECRETS.iter().map(|secret| home.join(secret))) {
            if secret.starts_with(project) && secret.is_dir() {
                options.0.extend(["--tmpfs".into(), secret.into()]);
            }
        }
        options.0.extend(["--chdir".into(), project.into()]);
        options.0
    }
}

#[derive(Default)]
struct Options(Vec<OsString>);

impl Options {
    fn flags(&mut self, flags: &[&str]) {
        self.0.extend(flags.iter().map(OsString::from));
    }

    fn mount(&mut self, how: &str, from: &Path, to: &Path) {
        match how {
            "--tmp-overlay" => self.0.extend(["--overlay-src".into(), from.into(), how.into(), to.into()]),
            _ => self.0.extend([how.into(), from.into(), to.into()]),
        }
    }
}

/// Folders of the home that hold programs: the ones of `PATH`, of the languages, and the real one of this program.
fn program_folders(program: &Path, home: &Path) -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
    folders.extend(dunce::canonicalize(program).ok().and_then(|real| Some(real.parent()?.to_path_buf())));
    // An installation is `bin` with its neighbours `lib` and `share`.
    let mut folders: Vec<PathBuf> = folders
        .into_iter()
        .map(|folder| match folder.parent() {
            Some(parent) if folder.ends_with("bin") && depth(parent, home) > 1 => parent.to_path_buf(),
            _ => folder,
        })
        .collect();
    let named = ["VIRTUAL_ENV", "RUSTUP_HOME", "JAVA_HOME"].iter().filter_map(std::env::var_os).map(PathBuf::from);
    folders.extend(named);
    folders.retain(|folder| depth(folder, home) > 0);
    folders.sort();
    folders.dedup();
    folders
}

/// How many folders below the home, or 0 when it is the home itself or somewhere else.
fn depth(folder: &Path, home: &Path) -> usize {
    folder.strip_prefix(home).map_or(0, |rest| rest.components().count())
}

/// Whether a failure looks like a missing connection, in the words of the usual tools.
pub fn wanted_internet(output: &str) -> bool {
    const SIGNS: &[&str] = &[
        "could not resolve host",
        "couldn't resolve host",
        "temporary failure in name resolution",
        "name or service not known",
        "nodename nor servname provided",
        "network is unreachable",
        "failed to lookup address",
        "getaddrinfo",
        "eai_again",
        "enotfound",
        "dial tcp",
        "unknownhostexception",
        "unknown host",
        "could not transfer artifact",
        "dns error",
        "error sending request for url",
    ];
    let output = output.to_lowercase();
    SIGNS.iter().any(|sign| output.contains(sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installation_in_the_home_comes_whole_but_never_the_home() {
        let home = Path::new("/home/ana");
        let program = |path: &str| program_folders(Path::new(path), home);
        // The tests run with a real `PATH`, so only what this fake home adds is looked at.
        assert!(program("/usr/bin/env").iter().all(|folder| depth(folder, home) > 0));
        assert_eq!((depth(home, home), depth(Path::new("/usr/bin"), home)), (0, 0));
        assert_eq!(depth(Path::new("/home/ana/.nvm/v20/bin"), home), 3);
    }

    #[test]
    fn a_missing_connection_is_recognised() {
        assert!(wanted_internet("npm error code EAI_AGAIN"));
        assert!(wanted_internet("curl: (6) Could not resolve host: x"));
        assert!(wanted_internet("[FATAL] Could not transfer artifact a:b:pom:1 from/to central"));
        assert!(!wanted_internet("AssertionError: 1 != 2"));
    }
}
