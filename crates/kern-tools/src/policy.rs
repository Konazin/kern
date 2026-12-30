//! Which commands never run, which are safe without asking, and which always need a person.

use std::path::Path;

use crate::secrets::names_secret;
use crate::workspace::Workspace;

/// Programs with no place in a coding session. Approval cannot unlock them.
const NEVER: &[&str] = &[
    // Linux
    "sudo", "su", "doas", "pkexec", "mkfs", "dd", "shutdown", "reboot", "halt", "poweroff", "chown", "mount", "umount",
    // Windows
    "runas", "format", "diskpart", "bcdedit", "reg", "regedit", "takeown", "icacls", "vssadmin", "schtasks", "sc",
];
const NETWORK: &[&str] =
    &["curl", "wget", "ssh", "scp", "sftp", "rsync", "nc", "ncat", "telnet", "ftp", "gh", "certutil", "bitsadmin"];
const INSTALLERS: &[&str] = &[
    "pip", "pip3", "pipx", "npx", "conda", "apt", "apt-get", "brew", "dnf", "yum", "pacman", "snap", "flatpak",
    "winget", "choco", "scoop", "msiexec",
];
const MANAGERS: &[&str] = &["npm", "yarn", "pnpm", "cargo", "gem", "bundle", "go", "poetry", "uv"];
const MANAGER_ACTIONS: &[&str] = &[
    "install",
    "i",
    "add",
    "update",
    "upgrade",
    "publish",
    "remove",
    "uninstall",
    "get",
    "ci",
    "login",
    "fetch",
    "dlx",
    "create",
    "init",
    "yank",
    "owner",
    "mod",
    "pip",
    "sync",
    "tool",
];
/// They delete, stop or change what is outside the project, or show secrets.
const DESTROYERS: &[&str] = &[
    "rm",
    "rmdir",
    "del",
    "erase",
    "rd",
    "unlink",
    "shred",
    "truncate",
    "mv",
    "move",
    "ln",
    "chmod",
    "kill",
    "pkill",
    "killall",
    "taskkill",
    "systemctl",
    "service",
    "launchctl",
    "crontab",
    "at",
    "docker",
    "podman",
    "kubectl",
    "helm",
    "terraform",
    "psql",
    "mysql",
    "sqlite3",
    "mongosh",
    "redis-cli",
    "dropdb",
    "printenv",
    "set",
];
/// These run whatever text they receive, so their arguments say nothing about what will happen.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "cmd", "powershell", "pwsh", "env", "xargs", "wsl"];
const GIT_ASK: &[&str] = &[
    "push",
    "pull",
    "fetch",
    "clone",
    "remote",
    "submodule",
    "reset",
    "clean",
    "rebase",
    "filter-branch",
    "gc",
    "prune",
    "reflog",
    "commit",
];
const GIT_READ: &[&str] = &["status", "diff", "log", "show", "rev-parse", "ls-files", "blame", "shortlog", "describe"];

/// Their whole point is outside the project: another computer, an account, the system's services.
const OUTSIDE: &[&str] = &[
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "gh",
    "docker",
    "podman",
    "kubectl",
    "helm",
    "terraform",
    "systemctl",
    "service",
    "crontab",
    "at",
    "kill",
    "pkill",
    "killall",
];
const GIT_REMOTE: &[&str] = &["push", "pull", "fetch", "clone", "remote", "submodule"];

/// What an approved command gets, when there is a sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Project,
    /// The project and the internet.
    Internet,
    /// No sandbox. These always go to a person, who sees it.
    Computer,
}

pub fn reach(argv: &[String]) -> Reach {
    let name = program_name(argv);
    let name = name.as_str();
    let word = |list: &[&str]| argv.iter().skip(1).any(|arg| list.contains(&arg.as_str()));
    if OUTSIDE.contains(&name) || (name == "git" && word(GIT_REMOTE)) {
        Reach::Computer
    } else if NETWORK.contains(&name)
        || INSTALLERS.contains(&name)
        || (MANAGERS.contains(&name) && word(MANAGER_ACTIONS))
        || (name.starts_with("py") && word(&["pip"]))
    {
        Reach::Internet
    } else {
        Reach::Project
    }
}

/// Program name without folder or Windows extension, in lower case.
pub fn program_name(argv: &[String]) -> String {
    let name = argv.first().map(String::as_str).unwrap_or_default();
    let name = if cfg!(windows) { name.rsplit(['/', '\\']).next() } else { name.rsplit('/').next() }.unwrap_or(name);
    let name = name.to_lowercase();
    [".exe", ".cmd", ".bat", ".com"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(&name).to_string()
}

/// Reason a command may not run at all.
pub fn blocked(argv: &[String], workspace: &Workspace) -> Option<String> {
    let name = program_name(argv);
    if NEVER.contains(&name.as_str()) || name.starts_with("mkfs.") {
        return Some(format!("'{name}' is not allowed"));
    }
    let recursive = |a: &String| {
        a == "--recursive" || (a.starts_with('-') && !a.starts_with("--") && a.to_lowercase().contains('r'))
    };
    if name == "rm" && argv[1..].iter().any(recursive) {
        for target in argv[1..].iter().filter(|a| !a.starts_with('-')) {
            if workspace.resolve(target).map_or(true, |path| path == workspace.root()) {
                return Some(format!("recursive rm of '{target}' is only allowed on folders inside the project"));
            }
        }
    }
    None
}

/// True for commands that only read the project or run its tests. The arguments are checked one by one;
/// anything not recognised goes to the person.
pub fn is_safe(argv: &[String], workspace: &Workspace) -> bool {
    let Some((program, args)) = argv.split_first() else { return false };
    if program.contains(['/', '\\']) || args.iter().any(|arg| names_secret(arg)) {
        return false; // `./ls` is not the system's `ls`
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (flags, values): (Vec<&str>, Vec<&str>) = args.iter().partition(|a| a.starts_with('-') && a.len() > 1);
    let letters = |allowed: &str| {
        flags.iter().all(|f| !f.starts_with("--") && f[1..].chars().all(|c| allowed.contains(c) || c.is_ascii_digit()))
    };
    let inside = |paths: &[&str]| paths.iter().all(|path| workspace.resolve(path).is_ok());
    let not_number = |v: &&str| !v.trim_start_matches('+').chars().all(|c| c.is_ascii_digit());
    let paths: Vec<&str> = values.iter().copied().filter(not_number).collect();

    match program.as_str() {
        "git" => is_safe_git(&args, workspace),
        "pytest" => is_safe_test(&args, workspace),
        "python" | "python3" | "py" => {
            args == ["--version"]
                || matches!(args.as_slice(), ["-m", "unittest" | "pytest", ..]) && is_safe_test(&args[2..], workspace)
        }
        "cargo" => matches!(args.as_slice(), ["test" | "check" | "build" | "clippy", rest @ ..]
            if rest.iter().all(|a| ["-q", "--quiet", "--all", "--workspace", "--release", "--all-targets", "--offline"].contains(a))),
        "go" => {
            matches!(args.as_slice(), ["test" | "vet" | "build", rest @ ..] if rest.iter().all(|a| ["./...", "-v"].contains(a)))
        }
        "npm" => matches!(args.as_slice(), ["test", rest @ ..] if rest.iter().all(|a| *a == "--silent")),
        "rg" => {
            let no_program =
                !flags.iter().any(|f| ["--pre", "--hostname-bin", "--search-zip"].iter().any(|b| f.starts_with(b)));
            // Without a pattern flag the first value is the pattern, not a path.
            no_program && letters("inlcwFSHsuoABCUPg") && inside(values.get(1..).unwrap_or_default())
        }
        _ if cfg!(windows) => false,
        "pwd" => args.is_empty(),
        "which" => flags.is_empty() && !values.is_empty(),
        "ls" => letters("alhRtrSF1d") && inside(&values),
        "cat" => letters("nAbs") && inside(&values),
        "head" | "tail" => letters("nc") && inside(&paths),
        "wc" => letters("lwcm") && inside(&values),
        "file" => letters("bi") && inside(&values),
        "stat" => flags.is_empty() && inside(&values),
        "diff" => letters("urNq") && inside(&values),
        "grep" => letters("inrRvlLcwEFHhoABCs") && inside(values.get(1..).unwrap_or_default()),
        "mkdir" => letters("pv") && !values.is_empty() && inside(&values),
        "find" => {
            const TESTS: &[&str] =
                &["-name", "-iname", "-type", "-maxdepth", "-mindepth", "-path", "-not", "-o", "-print", "-size"];
            flags.iter().all(|f| TESTS.contains(f))
                && inside(&args.iter().copied().take_while(|a| !a.starts_with('-')).collect::<Vec<_>>())
        }
        _ => false,
    }
}

fn is_safe_git(args: &[&str], workspace: &Workspace) -> bool {
    const RUNS_PROGRAMS: &[&str] = &["--output", "--ext-diff", "--textconv", "--no-index", "--exec", "--contents"];
    // The action must come first: `-c` and `-C` can run programs or leave the project.
    let [action, rest @ ..] = args else { return false };
    if rest.iter().any(|a| RUNS_PROGRAMS.iter().any(|bad| a.starts_with(bad)) || *a == "-o" || a.starts_with("-O")) {
        return false;
    }
    match *action {
        "branch" => rest.iter().all(|a| ["-a", "-v", "-vv", "--list", "--all"].contains(a)),
        action if GIT_READ.contains(&action) => {
            rest.iter().filter(|a| !a.starts_with('-')).all(|a| workspace.resolve(a).is_ok())
        }
        _ => false,
    }
}

fn is_safe_test(args: &[&str], workspace: &Workspace) -> bool {
    const FLAGS: &[&str] = &["-v", "-q", "-x", "-s", "-k", "-t", "-p", "-vv", "--tb=short", "--tb=long", "-b", "-f"];
    // `-p` names a file pattern in unittest but loads a plugin in pytest; both only reach project code.
    args.iter().all(|a| if a.starts_with('-') { FLAGS.contains(a) } else { workspace.resolve(a).is_ok() })
}

/// True for code of the project, or a few lines written on the spot, such as `python -c`. Alone it is not safe. In the
/// sandbox it can do no more than the tests, which run whatever the model wrote in them.
pub fn is_project_code(argv: &[String], workspace: &Workspace) -> bool {
    let Some((program, args)) = argv.split_first() else { return false };
    let inline = match program.as_str() {
        "python" | "python3" | "py" => "-c",
        "node" => "-e",
        _ => return false,
    };
    match args {
        [flag, _code, ..] if flag == inline => true,
        [file, ..] if !file.starts_with('-') => workspace.resolve(file).is_ok_and(|path| path.is_file()),
        _ => false,
    }
}

/// True when a command may reach the network, install something, rewrite history or leave the project.
/// These are asked about even when the person chose to approve everything.
pub fn needs_person(argv: &[String], workspace: &Workspace) -> bool {
    let name = program_name(argv);
    let name = name.as_str();
    let args = argv.get(1..).unwrap_or_default();
    let word = |list: &[&str]| args.iter().any(|a| list.contains(&a.as_str()));
    if [NETWORK, INSTALLERS, SHELLS].iter().any(|list| list.contains(&name))
        || (MANAGERS.contains(&name) && word(MANAGER_ACTIONS))
        || (name == "git" && word(GIT_ASK))
        || (name.starts_with("py") && word(&["pip", "ensurepip", "venv"]))
        || args.iter().any(|arg| names_secret(arg))
    {
        return true;
    }
    args.iter().any(|arg| {
        let value = if arg.starts_with('-') { arg.split_once('=').map_or("", |(_, value)| value) } else { arg };
        value.starts_with('$') || value.contains('%') && cfg!(windows) || workspace.resolve(value).is_err()
    }) || Path::new(&argv[0]).is_absolute()
}

/// True for the commands in between: nothing says that they are safe, but they are not of a kind that always goes to
/// the person. Only these may run because of the model's opinion, which can be wrong.
pub fn can_be_judged(argv: &[String], workspace: &Workspace) -> bool {
    let name = program_name(argv);
    let args = argv.get(1..).unwrap_or_default();
    !needs_person(argv, workspace)
        && !DESTROYERS.contains(&name.as_str())
        // What git throws away is work, and no undo of Kern brings it back.
        && (name != "git" || is_safe(argv, workspace))
        && !args.iter().any(|arg| arg == "-delete" || arg == "-exec")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    fn project() -> (tempfile::TempDir, Workspace) {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("tests")).unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        (folder, workspace)
    }

    #[test]
    fn safe_commands_are_recognised_by_their_arguments() {
        let (_folder, workspace) = project();
        for good in [
            "git status --short",
            "git diff HEAD -- a.py",
            "python -m unittest discover -s tests",
            "python3 -m pytest -q -x",
            "cargo test -q",
            "rg -n foo tests",
        ] {
            assert!(is_safe(&argv(good), &workspace), "{good}");
        }
        for bad in [
            "git -c core.pager=x log",
            "git diff --output=x",
            "git diff --no-index /etc/passwd a",
            "git push",
            "python x.py",
            "python -c print(1)",
            "python -m pytest ../other",
            "cargo install x",
            "rg --pre sh x",
            "rg x /etc",
            "./ls",
            "rm a",
            "go test -exec sh ./...",
            "cargo test --config x",
        ] {
            assert!(!is_safe(&argv(bad), &workspace), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_readers_stay_in_the_project() {
        let (_folder, workspace) = project();
        for good in ["ls -la tests", "head -n 20 a.py", "grep -rn def .", "find . -name *.py", "mkdir -p a/b"] {
            assert!(is_safe(&argv(good), &workspace), "{good}");
        }
        for bad in ["cat /etc/passwd", "cat ../x", "find . -delete", "find / -name x", "grep -f /etc/passwd x", "ls ~"]
        {
            assert!(!is_safe(&argv(bad), &workspace), "{bad}");
        }
    }

    #[test]
    fn code_of_the_project_is_told_apart() {
        let (folder, workspace) = project();
        std::fs::write(folder.path().join("a.py"), "").unwrap();
        for good in ["python -c print(1)", "python3 a.py --fast", "node -e 1"] {
            assert!(is_project_code(&argv(good), &workspace), "{good}");
            assert!(!is_safe(&argv(good), &workspace), "{good}");
        }
        for bad in
            ["python missing.py", "python ../a.py", "python -m pip install x", "python", "bash -c ls", "./python a.py"]
        {
            assert!(!is_project_code(&argv(bad), &workspace), "{bad}");
        }
    }

    #[test]
    fn dangerous_commands_are_blocked_or_asked() {
        let (_folder, workspace) = project();
        for bad in ["sudo ls", "/usr/bin/sudo ls", "mkfs.ext4 x", "rm -rf .", "rm -r ..", "rm -fr /", "FORMAT.COM c:"] {
            assert!(blocked(&argv(bad), &workspace).is_some(), "{bad}");
        }
        assert!(blocked(&argv("rm -r tests"), &workspace).is_none());
        for ask in [
            "curl x",
            "pip install x",
            "npm install",
            "python -m pip install x",
            "git push",
            "bash -c x",
            "cat /etc/hosts",
            "tool --out=/tmp/x",
        ] {
            assert!(needs_person(&argv(ask), &workspace), "{ask}");
        }
        for person in [
            "cat config/.env",
            "rm a.py",
            "git checkout -- .",
            "git push",
            "cat .env",
            "find . -delete",
            "docker ps",
            "curl x",
        ] {
            assert!(!can_be_judged(&argv(person), &workspace), "{person}");
        }
        for judged in ["python main.py", "cargo fmt", "make test", "npm run build"] {
            assert!(can_be_judged(&argv(judged), &workspace), "{judged}");
        }
        for free in ["python main.py", "cargo run", "npm test"] {
            assert!(!needs_person(&argv(free), &workspace), "{free}");
        }
    }
}
