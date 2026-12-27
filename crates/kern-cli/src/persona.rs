//! How the model talks and what it knows about the person. It goes at the end of the prompt, in few words.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "persona";
/// It is read again with each request, and the window may be small.
pub const LONGEST: usize = 600;
/// Goes last, so that asking for short answers, or for no warnings, does not hide a problem.
const HONEST: &str = "Whatever the style, always say what failed, what you did not test and what is risky.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Voice {
    #[default]
    Plain,
    Direct,
    Partner,
    Teacher,
}

/// What the person knows about programming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Knows {
    #[default]
    Unsaid,
    Starting,
    Programs,
    Expert,
}

impl Voice {
    pub const ALL: [Self; 4] = [Self::Plain, Self::Direct, Self::Partner, Self::Teacher];

    fn rule(self) -> Option<&'static str> {
        Some(match self {
            Self::Plain => return None,
            Self::Direct => {
                "Be direct and specific: name the file, the function and the cause. No greetings, no praise, no summary of the request, no generic advice."
            }
            Self::Partner => {
                "Talk like a close teammate: informal, in the user's own way of speaking, with a clear opinion, and honest about what you doubt."
            }
            Self::Teacher => {
                "Teach while you work: say why you chose each change, in plain words. You may use up to eight sentences."
            }
        })
    }
}

impl Knows {
    pub const ALL: [Self; 4] = [Self::Unsaid, Self::Starting, Self::Programs, Self::Expert];

    fn rule(self) -> Option<&'static str> {
        Some(match self {
            Self::Unsaid => return None,
            Self::Starting => {
                "The user is learning to program: explain each term, and give the exact command and what to expect from it."
            }
            Self::Programs => {
                "The user programs: do not explain the basics or how to run the project, only what is particular to this change."
            }
            Self::Expert => {
                "The user is an experienced developer who knows what to do next: skip explanations and steps, and give the decision, its trade-offs and what is risky."
            }
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Persona {
    pub voice: Voice,
    pub knows: Knows,
    /// What the person wrote about themselves or about how to answer.
    pub words: String,
}

impl Persona {
    pub fn load(data: &Path) -> Self {
        fs::read_to_string(data.join(FILE)).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        fs::write(data.join(FILE), toml::to_string(self).map_err(std::io::Error::other)?)
    }

    /// What the model reads. Empty when nothing was chosen, so it costs nothing.
    pub fn prompt(&self) -> String {
        let words: String = self.words.trim().chars().take(LONGEST).collect();
        let words = (!words.is_empty()).then(|| format!("In the user's words: {words}"));
        let rules = [self.voice.rule().map(String::from), self.knows.rule().map(String::from), words];
        let rules: Vec<String> = rules.into_iter().flatten().collect();
        if rules.is_empty() {
            return String::new();
        }
        format!("How to talk to this user:\n{}\n{HONEST}", rules.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_chosen_is_kept_and_nothing_costs_nothing() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(Persona::load(data.path()).prompt(), "");
        let persona = Persona { voice: Voice::Direct, knows: Knows::Expert, words: "uso \"Vue\"\n e Java ".into() };
        persona.save(data.path()).unwrap();
        assert_eq!(Persona::load(data.path()), persona);
        let prompt = persona.prompt();
        assert!(
            prompt.contains("Be direct") && prompt.ends_with(&format!("words: uso \"Vue\"\n e Java\n{HONEST}")),
            "{prompt}"
        );
    }
}
