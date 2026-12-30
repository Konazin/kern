//! Turns the text of a command into a program and its arguments. There is no shell, on purpose:
//! pipes and `&&` would hide what is really being approved.

use std::path::Path;

use crate::Workspace;

const OPERATORS: [&str; 10] = ["&&", "||", "|", ";", ">", ">>", "<", "&", "2>", "2>/dev/null"];

pub fn parse(command: &str) -> Result<Vec<String>, String> {
    let mut argv = split(command).ok_or("the command has an unclosed quote")?;
    // Both streams are already captured together, so this common ending means nothing here.
    if argv.last().is_some_and(|last| last == "2>&1") {
        argv.pop();
    }
    if argv.is_empty() {
        return Err("the command is empty".into());
    }
    if argv.iter().any(|token| OPERATORS.contains(&token.as_str()) || (token.len() > 1 && token.ends_with(';'))) {
        return Err("there is no shell here: run one program at a time, without &&, pipes or redirects".into());
    }
    if argv[0] == "cd" {
        return Err("commands always run in the project folder; use paths relative to it instead of cd".into());
    }
    Ok(argv)
}

/// Takes away a `cd folder &&` that changes nothing. Small models write it in every command, often with the folder of
/// the exercises they learned from, such as `/testbed`, and repeat it no matter how the refusal is worded.
pub fn without_cd<'a>(command: &'a str, workspace: &Workspace) -> Result<&'a str, String> {
    let Some((before, rest)) = command.split_once("&&") else { return Ok(command) };
    let folder = match split(before).as_deref() {
        Some([cd, folder]) if cd == "cd" => folder.clone(),
        _ => return Ok(command),
    };
    let rest = rest.trim_start();
    match workspace.resolve(&folder) {
        Ok(path) if path == workspace.root() => Ok(rest),
        // Nothing is there, so it can only mean the project.
        Err(_) if Path::new(&folder).is_absolute() && !Path::new(&folder).exists() => Ok(rest),
        Ok(_) => Err(format!(
            "commands always run in the project folder; leave out `cd {folder} &&` and write paths from there"
        )),
        Err(_) => Err(format!("commands always run in the project folder; leave out `cd {folder} &&`")),
    }
}

/// The first word that is not an option is a text for these, and it may look like a path.
const LOOK_FOR: [&str; 5] = ["grep", "egrep", "rg", "sed", "awk"];

/// The same command with the paths that files have here. See [`Workspace::real_path`]. Only whole words change, and only
/// when the file is there: what names no file may be anything else that starts with `/`, such as the text of a search.
pub fn with_real_paths(command: &str, workspace: &Workspace) -> String {
    let words = split(command).unwrap_or_default();
    let Some((program, words)) = words.split_first() else { return command.into() };
    if ["echo", "printf"].contains(&program.as_str()) {
        return command.into();
    }
    let text = words.iter().find(|word| !word.starts_with('-')).filter(|_| LOOK_FOR.contains(&program.as_str()));
    let paths = words.iter().filter(|word| Some(*word) != text).map(String::as_str);
    let paths = paths.map(|word| (word, workspace.real_path(word)));
    let paths = paths.filter(|(old, new)| old != new && workspace.existing(new).is_ok());
    paths.fold(command.to_string(), |text, (old, new)| replace_word(&text, old, new))
}

fn replace_word(text: &str, old: &str, new: &str) -> String {
    let edge = |letter: Option<char>| letter.is_none_or(|c| c.is_whitespace() || c == '"' || c == '\'');
    let (mut done, mut from) = (String::new(), 0);
    for (at, _) in text.match_indices(old) {
        let end = at + old.len();
        if edge(text[..at].chars().next_back()) && edge(text[end..].chars().next()) {
            done += &text[from..at];
            done += new;
            from = end;
        }
    }
    done + &text[from..]
}

/// Takes away a `PYTHONPATH=.` before `python -m`, which already looks in the project. There is no shell to read it, and
/// small models write it in every command.
pub fn without_python_path(command: &str) -> &str {
    let bare = ["PYTHONPATH=. ", "PYTHONPATH=./ "].iter().find_map(|text| command.trim_start().strip_prefix(text));
    bare.map(str::trim_start)
        .filter(|rest| rest.starts_with("python -m ") || rest.starts_with("python3 -m "))
        .unwrap_or(command)
}

#[cfg(unix)]
fn split(command: &str) -> Option<Vec<String>> {
    shlex::split(command)
}

/// Windows paths use `\`, so only quotes are special there.
#[cfg(windows)]
fn split(command: &str) -> Option<Vec<String>> {
    split_quotes(command)
}

#[cfg(any(windows, test))]
fn split_quotes(command: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in command.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => (quote, started) = (Some(c), true),
            None if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            None => word.push(c),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    quote.is_none().then_some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_commands_parse_and_shell_syntax_is_explained() {
        assert_eq!(parse("python -m pytest -k 'a or b' 2>&1").unwrap(), ["python", "-m", "pytest", "-k", "a or b"]);
        assert_eq!(parse("rg 'a|b' src").unwrap()[1], "a|b");
        for bad in ["a && b", "a | b", "a > b", "a; b", "cd src", "", "echo 'x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_cd_that_changes_nothing_is_left_out() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("sub")).unwrap();
        let workspace = Workspace::new(folder.path()).unwrap();
        let clean = |command: &str| without_cd(command, &workspace).map(str::to_string);
        let here = workspace.root().display().to_string();
        #[cfg(unix)]
        assert_eq!(clean("cd /testbed && python -m pytest").unwrap(), "python -m pytest");
        assert_eq!(clean(&format!("cd '{here}' && pytest 2>&1")).unwrap(), "pytest 2>&1");
        assert_eq!(clean("cd . && pytest").unwrap(), "pytest");
        for same in ["pytest", "a && b", "cd a b && c", "echo 'cd . && x'"] {
            assert_eq!(clean(same).unwrap(), same);
        }
        assert!(clean("cd sub && pytest").unwrap_err().contains("cd sub &&"));
        let outside = tempfile::tempdir().unwrap();
        assert!(clean(&format!("cd '{}' && ls", outside.path().display())).is_err(), "a real folder elsewhere");
        assert!(clean("cd .. && ls").is_err());
        // Only the first one goes; the rest is still refused.
        assert!(parse(&clean("cd . && a && b").unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn invented_folders_become_the_project() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a.py", "b c.py"] {
            std::fs::write(folder.path().join(name), "").unwrap();
        }
        let workspace = Workspace::new(folder.path()).unwrap();
        let fixed = |command: &str| with_real_paths(command, &workspace);
        assert_eq!(fixed("cat /testbed/a.py '/testbed/b c.py'"), "cat a.py 'b c.py'");
        assert_eq!(fixed("ls /testbed"), "ls .");
        assert_eq!(fixed("python /a.py --name x/a.py /a.py.bak"), "python a.py --name x/a.py /a.py.bak");
        assert_eq!(fixed("grep -n import /a.py"), "grep -n import a.py");
        let same =
            ["cat /etc/passwd", "ls /tmp", "python -m unittest", "echo 'x", "grep -rn /api/users .", "echo /a.py"];
        for same in same.into_iter().chain(["cat /missing.py", "grep -rn /a.py ."]) {
            assert_eq!(fixed(same), same);
        }
    }

    #[test]
    fn a_python_path_that_changes_nothing_is_left_out() {
        assert_eq!(without_python_path("PYTHONPATH=. python3 -m unittest"), "python3 -m unittest");
        for same in ["PYTHONPATH=src python -m unittest", "PYTHONPATH=. make", "python -m unittest"] {
            assert_eq!(without_python_path(same), same);
        }
    }

    #[test]
    fn windows_paths_keep_their_backslashes() {
        assert_eq!(split_quotes(r#"py "my app\run.py" a\b """#).unwrap(), ["py", r"my app\run.py", r"a\b", ""]);
        assert!(split_quotes("\"open").is_none());
    }
}
