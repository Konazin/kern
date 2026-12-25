//! How much the model thinks before it answers. Each family of models has its own way to be told, and the server
//! says which one by the chat template.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Thinking {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl Thinking {
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// The same in every language, for files.
    pub fn code(self) -> &'static str {
        ["off", "low", "medium", "high"][self as usize]
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.code() == code.trim())
    }

    pub fn less(self) -> Self {
        Self::ALL[(self as usize).saturating_sub(1)]
    }

    /// Most tokens of thinking, for models that only know on and off.
    fn budget(self) -> Option<u32> {
        match self {
            Self::Low => Some(512),
            Self::Medium => Some(2048),
            Self::Off | Self::High => None,
        }
    }
}

/// The level in use. Every copy of it moves together.
#[derive(Clone, Debug, Default)]
pub struct Dial(Arc<AtomicU8>);

impl Dial {
    pub fn new(level: Thinking) -> Self {
        Self(Arc::new(AtomicU8::new(level as u8)))
    }

    pub fn get(&self) -> Thinking {
        Thinking::ALL[usize::from(self.0.load(Ordering::Relaxed))]
    }

    pub fn set(&self, level: Thinking) {
        self.0.store(level as u8, Ordering::Relaxed);
    }
}

/// Variables that make a template keep the thinking of earlier steps, with the value that does it.
const KEEP: [(&str, bool); 4] = [
    ("preserve_thinking", true),
    ("clear_thinking", false),
    ("truncate_history_thinking", false),
    ("drop_thinking", false),
];

/// How many names of levels the server tries.
const EVERY_LEVEL: usize = 7;

/// What the chat template of a model understands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    /// Thinking can be turned on and off.
    switch: bool,
    /// Names of the levels of effort, from the lowest.
    efforts: Vec<String>,
    keep: Vec<(&'static str, bool)>,
}

impl Abilities {
    /// Reads the answer of `/props`. Older servers do not list the levels, but show the template.
    pub(crate) fn read(props: &Value) -> Option<Self> {
        let template = props.get("chat_template")?.as_str()?;
        let listed = props.pointer("/chat_template_caps/reasoning_effort_levels").and_then(Value::as_array);
        let listed: Vec<String> =
            listed.into_iter().flatten().filter_map(|level| level.as_str().map(Into::into)).collect();
        let efforts = match template.contains("reasoning_effort") {
            // A template that only repeats the word seems to know every level, while the model knows the usual three.
            true if listed.is_empty() || listed.len() == EVERY_LEVEL => {
                ["low", "medium", "high"].map(String::from).into()
            }
            _ => listed,
        };
        let keep = KEEP.into_iter().filter(|(name, _)| template.contains(name)).collect();
        Some(Self { switch: template.contains("enable_thinking"), efforts, keep })
    }

    pub fn thinks(&self) -> bool {
        self.switch || !self.efforts.is_empty()
    }

    /// The effort is part of the instructions, instead of a switch at the end of the prompt.
    pub fn effort_in_prompt(&self) -> bool {
        !self.switch && !self.efforts.is_empty()
    }

    /// The levels that make a difference.
    pub fn levels(&self) -> &'static [Thinking] {
        match self.thinks() {
            false => &[Thinking::Off],
            true if self.switch || self.efforts.iter().any(|name| name == "none") => &Thinking::ALL,
            true => &Thinking::ALL[1..],
        }
    }

    /// The name that the model gives to a level, or the closest one it has.
    fn effort(&self, level: Thinking) -> Option<&String> {
        let named = |name: &str| self.efforts.iter().find(|effort| *effort == name);
        let last = self.efforts.last();
        match level {
            Thinking::Off => named("none").or(named("minimal")).or(named("low")).or(self.efforts.first()),
            Thinking::Low => named("low").or(self.efforts.iter().find(|name| *name != "none")),
            Thinking::Medium => named("medium").or(named("high")).or(last),
            Thinking::High => named("high").or(last),
        }
    }

    /// Adds to a request what makes the model think as much as asked.
    pub(crate) fn ask(&self, level: Thinking, body: &mut Value) {
        let mut options = self.kept();
        if self.switch {
            options.insert("enable_thinking".into(), json!(level != Thinking::Off));
        }
        if let Some(effort) = self.effort(level)
            && !(self.switch && level == Thinking::Off)
        {
            options.insert("reasoning_effort".into(), json!(effort));
        } else if let Some(budget) = level.budget().filter(|_| self.switch) {
            body["reasoning_budget_tokens"] = json!(budget);
        }
        body["chat_template_kwargs"] = Value::Object(options);
    }

    /// Without this the template drops the thinking when anything is said in the middle of the work.
    pub(crate) fn kept(&self) -> Map<String, Value> {
        self.keep.iter().map(|(name, value)| ((*name).to_string(), json!(value))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(template: &str, level: Thinking) -> Value {
        let mut body = json!({});
        Abilities::read(&json!({"chat_template": template})).unwrap().ask(level, &mut body);
        body
    }

    #[test]
    fn each_family_is_told_in_its_own_way() {
        let qwen = "{% if enable_thinking %}{% if preserve_thinking %}";
        assert_eq!(
            asked(qwen, Thinking::Low),
            json!({"reasoning_budget_tokens": 512,
                   "chat_template_kwargs": {"enable_thinking": true, "preserve_thinking": true}})
        );
        assert_eq!(
            asked("enable_thinking", Thinking::Off),
            json!({"chat_template_kwargs": {"enable_thinking": false}})
        );
        // It always thinks, so the least is the closest to none.
        for (level, effort) in [(Thinking::Off, "low"), (Thinking::Low, "low"), (Thinking::High, "high")] {
            assert_eq!(asked("reasoning_effort", level), json!({"chat_template_kwargs": {"reasoning_effort": effort}}));
        }
        assert_eq!(asked("plain", Thinking::High), json!({"chat_template_kwargs": {}}));
    }

    #[test]
    fn only_an_effort_without_a_switch_lives_in_the_instructions() {
        for (template, there) in [("reasoning_effort", true), ("enable_thinking reasoning_effort", false), ("x", false)]
        {
            assert_eq!(Abilities::read(&json!({"chat_template": template})).unwrap().effort_in_prompt(), there);
        }
    }

    #[test]
    fn only_the_levels_that_work_are_offered() {
        let read = |template: &str, levels: &[&str]| {
            let caps = json!({"reasoning_effort_levels": levels});
            Abilities::read(&json!({"chat_template": template, "chat_template_caps": caps})).unwrap()
        };
        assert_eq!(read("plain", &[]).levels(), [Thinking::Off]);
        assert_eq!(read("enable_thinking", &[]).levels(), Thinking::ALL);
        assert_eq!(read("reasoning_effort", &["low", "medium", "high"]).levels(), &Thinking::ALL[1..]);
        let every = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];
        assert_eq!(read("reasoning_effort", &every).levels(), &Thinking::ALL[1..]);
        assert_eq!(read("reasoning_effort", &["none", "high", "max"]).levels(), Thinking::ALL);
    }
}
