//! Turns the text of a command into a program and its arguments. There is no shell, on purpose:
//! pipes and `&&` would hide what is really being approved.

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
    fn windows_paths_keep_their_backslashes() {
        assert_eq!(split_quotes(r#"py "my app\run.py" a\b """#).unwrap(), ["py", r"my app\run.py", r"a\b", ""]);
        assert!(split_quotes("\"open").is_none());
    }
}
