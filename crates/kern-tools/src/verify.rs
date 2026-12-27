//! Finds how each project is tested or compiled. Small models tend to say "done" without running anything, so the code
//! runs it after an edit.

use std::fs;
use std::path::{Path, PathBuf};

use crate::command::parse;
use crate::process::find_program;
use crate::workspace::Workspace;

/// Outcome of running the project's tests, or of compiling it.
#[derive(Clone, Debug, PartialEq)]
pub struct Verification {
    pub command: String,
    pub ok: bool,
    /// There are no tests: it only compiled.
    pub builds: bool,
    pub summary: String,
    pub output: String,
    pub seconds: f64,
}

/// A command that tells whether a project works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// Runs in the root of the workspace, wherever the project is.
    pub command: String,
    /// There are no tests, so it only compiles.
    pub builds: bool,
}

impl Check {
    fn new(command: String, builds: bool) -> Self {
        Self { command, builds }
    }
}

/// How deep a project may be, such as `apps/web`.
const DEPTH: usize = 2;
/// Enough for a backend, a frontend and one more. All of them go into the prompt.
const PROJECTS: usize = 3;
const NOT_PROJECTS: [&str; 6] = ["node_modules", "target", "build", "dist", "vendor", "venv"];

/// The check of the whole workspace or, when the root has none, of the projects inside it.
pub fn checks(workspace: &Workspace) -> Vec<Check> {
    let root = workspace.root();
    let mut folders = vec![PathBuf::new()];
    for _ in 0..=DEPTH {
        let found: Vec<Check> = folders.iter().filter_map(|folder| check_in(root, folder)).take(PROJECTS).collect();
        if !found.is_empty() {
            return found;
        }
        folders = folders.iter().flat_map(|folder| inside(root, folder)).collect();
    }
    Vec::new()
}

/// The checks of the projects that these files belong to. Text for people breaks nothing.
pub fn checks_for(workspace: &Workspace, files: &[String]) -> Vec<Check> {
    let mut found = Vec::new();
    let code = |file: &&String| {
        let kind = Path::new(file.as_str()).extension().and_then(|kind| kind.to_str()).unwrap_or_default();
        !["md", "txt"].contains(&kind)
    };
    for file in files.iter().filter(code) {
        let check = Path::new(file).ancestors().skip(1).find_map(|folder| check_in(workspace.root(), folder));
        if let Some(check) = check.filter(|check| !found.contains(check)) {
            found.push(check);
        }
    }
    found
}

fn inside(root: &Path, folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root.join(folder)).into_iter().flatten().flatten();
    let mut folders: Vec<PathBuf> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.') && !NOT_PROJECTS.contains(&name.as_str()))
        .map(|name| folder.join(name))
        .collect();
    folders.sort();
    folders
}

fn check_in(root: &Path, folder: &Path) -> Option<Check> {
    let at = root.join(folder);
    let exists = |name: &str| at.join(name).is_file();
    let text = |name: &str| fs::read_to_string(at.join(name)).unwrap_or_default();
    let place = folder.to_str()?.replace('\\', "/");
    if place.contains(['\'', '"']) {
        return None;
    }
    // How to point each program to the folder, or nothing in the root.
    let point = |flag: &str, file: &str| match place.is_empty() {
        true => String::new(),
        false => format!(" {flag}{}", quoted(format!("{place}{file}"))),
    };
    let check = if exists("Cargo.toml") {
        Check::new(format!("cargo test -q{}", point("--manifest-path ", "/Cargo.toml")), false)
    } else if exists("go.mod") {
        Check::new(format!("go{} test ./...", point("-C ", "")), false)
    } else if exists("pom.xml") {
        // A module may need its siblings, so what runs is the project that lists it.
        let parent = folder.ancestors().skip(1).find(|above| {
            fs::read_to_string(root.join(above).join("pom.xml")).is_ok_and(|pom| pom.contains("<module>"))
        });
        if let Some(parent) = parent {
            return check_in(root, parent);
        }
        let tests = has_java_tests(&at) || text("pom.xml").contains("<module>");
        let goal = if tests { "test" } else { "compile" };
        Check::new(format!("{} -q{} {goal}", wrapped(&at, &place, "mvn", "mvnw"), point("-f ", "/pom.xml")), !tests)
    } else if exists("build.gradle") || exists("build.gradle.kts") {
        let parent = folder.ancestors().skip(1).find(|above| {
            ["settings.gradle", "settings.gradle.kts"].iter().any(|name| root.join(above).join(name).is_file())
        });
        if let Some(parent) = parent.filter(|above| {
            ["build.gradle", "build.gradle.kts"].iter().any(|name| root.join(above).join(name).is_file())
        }) {
            return check_in(root, parent);
        }
        let tests = has_java_tests(&at);
        let goal = if tests { "test" } else { "classes" };
        Check::new(format!("{} -q{} {goal}", wrapped(&at, &place, "gradle", "gradlew"), point("-p ", "")), !tests)
    } else if let Some((script, builds)) = package_script(&text("package.json"), at.join("node_modules").is_dir()) {
        Check::new(format!("npm{} {script}", point("--prefix ", "")), builds)
    } else if exists("pytest.ini")
        || exists("conftest.py")
        || exists("tests/conftest.py")
        || text("pyproject.toml").contains("[tool.pytest")
        || text("setup.cfg").contains("[tool:pytest")
        || text("tox.ini").contains("[pytest")
    {
        Check::new(format!("python -m pytest -q -x{}", point("", "")), false)
    } else if has_python_tests(&at.join("tests")) && (place.is_empty() || exists("tests/__init__.py")) {
        // From another folder, unittest only finds tests that are a package. Without this it fails before running any.
        let tests = if place.is_empty() {
            "tests".into()
        } else {
            format!("{} -t {}", quoted(format!("{place}/tests")), quoted(place))
        };
        Check::new(format!("python -m unittest discover -s {tests}"), false)
    } else {
        return None;
    };
    find_program(parse(&check.command).ok()?.first()?, root).map(|_| check)
}

/// Single quotes, because the model writes the command inside JSON, where double ones need escaping.
fn quoted(path: String) -> String {
    if path.contains(char::is_whitespace) { format!("'{path}'") } else { path }
}

/// The program of the system, or else the copy that the project brings.
fn wrapped(at: &Path, place: &str, program: &str, copy: &str) -> String {
    let own = at.join(copy).is_file() && cfg!(unix) && find_program(program, at).is_none();
    match (own, place.is_empty()) {
        (false, _) => program.into(),
        (true, true) => format!("./{copy}"),
        (true, false) => quoted(format!("{place}/{copy}")),
    }
}

/// The script that tests a Node project, or else one that checks it without leaving anything behind.
fn package_script(package: &str, installed: bool) -> Option<(String, bool)> {
    let package = serde_json::from_str::<serde_json::Value>(package).ok()?;
    let script = |name: &str| package.get("scripts")?.get(name)?.as_str();
    if script("test").is_some_and(|script| !script.contains("no test specified")) {
        return Some(("test --silent".into(), false));
    }
    // Without its packages it would fail for a reason that has nothing to do with the edit.
    if !installed {
        return None;
    }
    let build = script("build").filter(|script| script.trim_end().ends_with("vite build"));
    if build.is_some() {
        return Some(("run build --silent -- --outDir node_modules/.kern-build --logLevel warn".into(), true));
    }
    let name = ["type-check", "typecheck"].into_iter().find(|name| script(name).is_some())?;
    Some((format!("run {name} --silent"), true))
}

fn has_java_tests(project: &Path) -> bool {
    fn any(folder: &Path, depth: usize) -> bool {
        depth > 0
            && fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
                let path = entry.path();
                let source = path.extension().is_some_and(|kind| kind == "java" || kind == "kt");
                source || entry.file_type().is_ok_and(|kind| kind.is_dir()) && any(&path, depth - 1)
            })
    }
    any(&project.join("src/test"), 12)
}

fn has_python_tests(folder: &Path) -> bool {
    fs::read_dir(folder).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with("test") && name.ends_with(".py")
    })
}

/// What the model needs of the output: no advice about Maven itself, nothing said twice, and paths as it knows them.
pub fn essential(output: &str, root: &Path) -> String {
    const ADVICE: [&str; 5] =
        ["To see the full stack trace", "Re-run Maven", "For more information about", "[Help ", "-> [Help"];
    // On Windows, Maven writes `/C:/folder/A.java`.
    let root = root.display().to_string();
    let slashes = root.replace('\\', "/");
    let output = [format!("/{slashes}/"), format!("{slashes}/"), format!("{root}\\")]
        .iter()
        .fold(output.to_string(), |text, root| text.replace(root, ""));
    let mut seen = std::collections::HashSet::new();
    let lines = output.lines().filter(|line| {
        let said = line.trim_start_matches("[ERROR]").trim();
        let maven = line.starts_with("[ERROR]");
        !(maven && (said.is_empty() || ADVICE.iter().any(|advice| said.starts_with(advice)) || !seen.insert(said)))
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(files: &[(&str, &str)], changed: &[&str]) -> (Vec<String>, Vec<String>) {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let workspace = Workspace::new(folder.path()).unwrap();
        let commands = |checks: Vec<Check>| checks.into_iter().map(|check| check.command).collect();
        let changed: Vec<String> = changed.iter().map(|file| file.to_string()).collect();
        (commands(checks(&workspace)), commands(checks_for(&workspace, &changed)))
    }

    #[test]
    fn the_project_of_a_changed_file_is_the_one_that_is_checked() {
        if ["cargo", "npm"].iter().any(|program| find_program(program, Path::new(".")).is_none()) {
            return;
        }
        let files = [
            ("api/Cargo.toml", ""),
            ("web/package.json", r#"{"scripts": {"build": "vue-tsc -b && vite build"}}"#),
            ("web/node_modules/vite/x.js", ""),
            ("web/src/a.vue", ""),
        ];
        let api = "cargo test -q --manifest-path api/Cargo.toml";
        let web = "npm --prefix web run build --silent -- --outDir node_modules/.kern-build --logLevel warn";
        let (all, changed) = found(&files, &["web/src/a.vue", "web/src/b.vue", "web/README.md", "notes.py"]);
        assert_eq!((all, changed), (vec![api.into(), web.into()], vec![web.to_string()]));
        // Without its packages, building says nothing about the edit.
        assert_eq!(found(&[files[1]], &["web/src/a.vue"]).0, Vec::<String>::new());
        // The root covers what has no project of its own.
        let files = [("Cargo.toml", ""), ("web/package.json", r#"{"scripts": {"test": "vitest"}}"#)];
        let (all, changed) = found(&files, &["src/lib.rs", "web/a.ts"]);
        assert_eq!(
            (all, changed),
            (vec!["cargo test -q".into()], vec!["cargo test -q".into(), "npm --prefix web test --silent".to_string()])
        );
    }

    #[test]
    fn a_folder_with_spaces_is_quoted() {
        let program = |name: &str| find_program(name, Path::new(".")).is_some();
        if program("cargo") {
            let files = [("my app/Cargo.toml", ""), ("it's/Cargo.toml", "")];
            let (all, changed) = found(&files, &["my app/src/lib.rs", "it's/src/lib.rs"]);
            assert_eq!(all, ["cargo test -q --manifest-path 'my app/Cargo.toml'"]);
            assert_eq!(changed, all);
            assert_eq!(parse(&all[0]).unwrap().last().unwrap(), "my app/Cargo.toml");
        }
        if program("python") {
            let tests = [("my app/tests/test_a.py", ""), ("my app/tests/__init__.py", "")];
            assert_eq!(found(&tests[..1], &[]).0, Vec::<String>::new());
            assert_eq!(found(&tests, &[]).0, ["python -m unittest discover -s 'my app/tests' -t 'my app'"]);
        }
        if cfg!(unix) && !program("mvn") {
            // It is not marked as a program, so only its name is looked at.
            assert_eq!(wrapped(Path::new("."), "my app", "mvn", "Cargo.toml"), "'my app/Cargo.toml'");
        }
    }

    #[test]
    fn a_java_project_without_tests_is_compiled() {
        if find_program("mvn", Path::new(".")).is_none() {
            return;
        }
        let pom = ("backend/pom.xml", "<project/>");
        assert_eq!(found(&[pom], &[]).0, ["mvn -q -f backend/pom.xml compile"]);
        assert_eq!(
            found(&[pom, ("backend/src/test/java/a/ATest.java", "")], &[]).0,
            ["mvn -q -f backend/pom.xml test"]
        );
        let parent = ("pom.xml", "<modules><module>backend</module></modules>");
        assert_eq!(found(&[parent, pom], &["backend/src/main/java/A.java"]).1, ["mvn -q test"]);
    }

    #[test]
    fn the_output_keeps_only_what_helps() {
        let output = "[ERROR] COMPILATION ERROR : \n[ERROR] /p/api/A.java:[3,8] cannot find symbol\n[ERROR] /p/api/A.java:[3,8] cannot find symbol\n[ERROR] \n[ERROR] Re-run Maven using the -X switch\n[ERROR] [Help 1] http://x";
        assert_eq!(
            essential(output, Path::new("/p")),
            "[ERROR] COMPILATION ERROR : \n[ERROR] api/A.java:[3,8] cannot find symbol"
        );
        let windows = "/C:/p/api/A.java:[3,8] and C:\\p\\api\\B.java";
        assert_eq!(essential(windows, Path::new("C:\\p")), "api/A.java:[3,8] and api\\B.java");
    }
}
