//! Files that usually keep passwords and keys. The model never reads or changes them, and a command that names one
//! always goes to the person. Code of the project still opens them on its own, or it would not run.

const NAMES: [&str; 10] = [
    ".netrc",
    ".pgpass",
    ".pypirc",
    ".htpasswd",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "credentials.json",
    "service-account.json",
];
const ENDINGS: [&str; 7] = [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".env"];
/// `secrets.json` and the like.
const SECRETS: [&str; 4] = [".json", ".yml", ".yaml", ".toml"];
/// Models of an `.env` have the names without the values.
const MODELS: [&str; 5] = [".example", ".sample", ".template", ".dist", ".defaults"];

/// Told by the name, without the folder.
pub fn is_secret(name: &str) -> bool {
    let name = name.to_lowercase();
    if MODELS.iter().any(|end| name.ends_with(end)) {
        return false;
    }
    let bare = name.strip_prefix("secrets").or_else(|| name.strip_prefix("secret"));
    NAMES.contains(&name.as_str())
        || name.starts_with(".env.")
        || ENDINGS.iter().any(|end| name.ends_with(end))
        || bare.is_some_and(|end| SECRETS.contains(&end))
}

/// The same for a word of a command, such as `--file=.env` or `HEAD:.env`.
pub fn names_secret(word: &str) -> bool {
    word.rsplit(['/', '\\', '=', ':']).next().is_some_and(is_secret)
}

pub fn refusal(path: &str) -> String {
    format!(
        "'{path}' may keep passwords, so only the user opens or changes it. Say what is needed from it, and never ask \
         for the values"
    )
}

/// `grep -r` would go through them too.
pub fn keep_out(argv: &mut Vec<String>) {
    let patterns = NAMES.iter().map(|name| (*name).to_string());
    let patterns = patterns.chain(ENDINGS.iter().map(|end| format!("*{end}"))).chain([".env.*".into()]);
    let patterns = patterns.chain(SECRETS.iter().flat_map(|end| [format!("secret{end}"), format!("secrets{end}")]));
    argv.splice(1..1, patterns.map(|pattern| format!("--exclude={pattern}")));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_known_by_name() {
        for yes in [".env", ".ENV.local", "prod.env", "server.key", "id_ed25519", "secrets.yaml", "credentials.json"] {
            assert!(is_secret(yes), "{yes}");
        }
        for no in [".env.example", "env.py", "secrets.py", "keys.json", "environment.ts", ".gitignore", "id_rsa.pub"] {
            assert!(!is_secret(no), "{no}");
        }
        for yes in ["config/.env", "--env-file=.env", "HEAD:.env"] {
            assert!(names_secret(yes), "{yes}");
        }
    }
}
