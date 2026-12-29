//! Skills and tools from outside. A small model gets worse and slower with every line of its prompt, so it only sees
//! their names until it asks for one. What it asks for arrives as the result of a call, at the end of the
//! conversation, and the model does not have to read everything again.

use std::iter;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kern_llm::Cancel;
use serde_json::{Value, json};

use crate::external::ExternalTool;
use crate::mcp::{Server, ServerConfig};
use crate::process::shorten;
use crate::schema;
use crate::skills::{self, Skill};

pub const LOAD: &str = "load_extra";
pub const USE: &str = "use_extra";
/// Letters of a description in the list, by how much room there is.
const LENGTHS: [usize; 3] = [100, 50, 0];
/// And for a skill, while there is room.
const SKILL: usize = 200;
const ANSWER: usize = 12_000;

/// Something that adds abilities, for the interfaces to list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extra {
    Skill {
        name: String,
        description: String,
        /// From a folder that other agents use too, so it may not have been meant for Kern.
        shared: bool,
    },
    Server {
        name: String,
        tools: usize,
    },
    /// Searches and pages of the internet, by whoever shows Kern.
    Web,
}

#[derive(Default)]
pub struct Extras {
    skills: Vec<Skill>,
    tools: Vec<Arc<dyn ExternalTool>>,
    /// Their tools are not known yet, because they never ran.
    unknown: Vec<Arc<Server>>,
}

/// Everything that may be plugged in, before the person's choice of what is off.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    /// Where the person keeps skills. The places inside the project come before.
    pub skills: Vec<PathBuf>,
    /// Where several agents look for them.
    pub shared: Vec<PathBuf>,
    pub servers: Vec<(String, ServerConfig)>,
}

impl Sources {
    fn skills(&self, project: &Path) -> Vec<(Skill, Extra)> {
        let own = skills::IN_PROJECT.iter().map(|place| project.join(place)).chain(self.skills.iter().cloned());
        let places: Vec<PathBuf> = own.chain(self.shared.iter().cloned()).collect();
        let shared: Vec<PathBuf> = self.shared.iter().filter_map(|place| dunce::canonicalize(place).ok()).collect();
        let describe = |skill: Skill| {
            let extra = Extra::Skill {
                name: skill.name.clone(),
                description: skill.description.clone(),
                shared: shared.iter().any(|place| skill.folder.starts_with(place)),
            };
            (skill, extra)
        };
        skills::find(&places).into_iter().map(describe).collect()
    }

    /// Everything there is for this project, on or off.
    pub fn list(&self, project: &Path, data: &Path) -> Vec<Extra> {
        let skills = self.skills(project).into_iter().map(|(_, extra)| extra);
        let servers = self.servers.iter().map(|(name, config)| {
            let tools = Server::new(name, config, project, data).known_tools().map_or(0, |tools| tools.len());
            Extra::Server { name: name.clone(), tools }
        });
        skills.chain(servers).collect()
    }

    pub fn open(&self, project: &Path, data: &Path, on: &dyn Fn(&Extra) -> bool) -> Extras {
        let skills = self.skills(project).into_iter().filter(|(_, extra)| on(extra)).map(|(skill, _)| skill).collect();
        let mut extras = Extras { skills, ..Extras::default() };
        for (name, config) in &self.servers {
            if !on(&Extra::Server { name: name.clone(), tools: 0 }) {
                continue;
            }
            let server = Server::new(name, config, project, data);
            match server.known_tools() {
                Some(tools) => extras.tools.extend(tools),
                None => extras.unknown.push(server),
            }
        }
        extras
    }
}

impl Extras {
    pub fn add(&mut self, tool: Arc<dyn ExternalTool>) {
        self.tools.push(tool);
    }

    /// Folders that the commands of a skill need to see.
    pub fn folders(&self) -> Vec<PathBuf> {
        self.skills.iter().map(|skill| skill.folder.clone()).collect()
    }

    /// Starts the servers that never ran, to learn what they have. Returns those that did not work, and why.
    pub fn learn(&mut self, cancel: &Cancel) -> Vec<(String, String)> {
        let mut failed = Vec::new();
        for server in std::mem::take(&mut self.unknown) {
            match server.learn_tools(cancel) {
                Ok(tools) => self.tools.extend(tools),
                Err(_) if cancel.is_cancelled() => self.unknown.push(server),
                Err(error) => failed.push((server.name().to_string(), error)),
            }
        }
        failed
    }

    /// Name of a tool in the list. Two servers may have tools with the same name.
    fn label(&self, tool: &Arc<dyn ExternalTool>) -> String {
        let taken = |name: &str| {
            self.tools.iter().any(|other| !Arc::ptr_eq(other, tool) && other.name() == name)
                || self.skills.iter().any(|skill| skill.name == name)
        };
        if taken(tool.name()) { format!("{}/{}", tool.source(), tool.name()) } else { tool.name().into() }
    }

    fn visible(&self, read_only: bool) -> Vec<&Arc<dyn ExternalTool>> {
        self.tools.iter().filter(|tool| !read_only || tool.reads_only()).collect()
    }

    /// The tools that reach all of them. There are none while nothing is plugged in, so that costs nothing.
    /// `room` is how many letters the list may take.
    pub fn schemas(&self, read_only: bool, room: usize) -> Vec<Value> {
        let tools = self.visible(read_only);
        if self.skills.is_empty() && tools.is_empty() {
            return Vec::new();
        }
        let list = self.list(&tools, room);
        let name = json!({"type": "string"});
        let mut schemas = vec![schema::tool(
            LOAD,
            &format!("Get the instructions of an extra. Do it before the work that the extra is about. Extras:{list}"),
            json!({"type": "object", "properties": {"name": name}, "required": ["name"]}),
        )];
        if !tools.is_empty() {
            schemas.push(schema::tool(
                USE,
                "Call a tool from the extras, after loading it",
                json!({"type": "object", "properties": {"name": name, "arguments": {"type": "object"}},
                       "required": ["name", "arguments"]}),
            ));
        }
        schemas
    }

    /// One line for each, shorter as the room ends. Servers with too many tools become one line.
    fn list(&self, tools: &[&Arc<dyn ExternalTool>], room: usize) -> String {
        let line = |name: &str, description: &str, length: usize| match brief(description, length) {
            text if text.is_empty() => format!("\n- {name}"),
            text => format!("\n- {name}: {text}"),
        };
        let skills = |length| -> String {
            self.skills.iter().map(|skill| line(&skill.name, &skill.description, length)).collect()
        };
        // A tool is found by its name. A skill is only used when its description says when, often in a second sentence.
        let whole: String = self
            .skills
            .iter()
            .map(|skill| format!("\n- {}: {}", skill.name, cut(skill.description.trim_end_matches('.'), SKILL)))
            .collect();
        for length in LENGTHS {
            let tools = tools.iter().map(|tool| line(&self.label(tool), tool.description(), length));
            let text = whole.clone() + &tools.collect::<String>();
            if text.len() <= room {
                return text;
            }
        }
        let servers: String = self
            .servers(tools)
            .into_iter()
            .map(|(server, count)| format!("\n- {server}: {count} tools, load it to see their names"))
            .collect();
        for text in iter::once(whole).chain(LENGTHS.into_iter().map(skills)) {
            let text = text + &servers;
            if text.len() <= room {
                return text;
            }
        }
        format!("\n- all: load it to see the names of all {} extras", self.skills.len() + tools.len())
    }

    fn servers<'a>(&self, tools: &[&'a Arc<dyn ExternalTool>]) -> Vec<(&'a str, usize)> {
        let mut servers: Vec<(&str, usize)> = Vec::new();
        for tool in tools {
            match servers.iter_mut().find(|(name, _)| *name == tool.source()) {
                Some((_, count)) => *count += 1,
                None => servers.push((tool.source(), 1)),
            }
        }
        servers
    }

    pub fn find(&self, name: &str, read_only: bool) -> Option<&Arc<dyn ExternalTool>> {
        let mut tools = self.visible(read_only).into_iter();
        // The model may write only the name, or the whole of it, whichever way it was listed.
        tools.find(|tool| self.label(tool) == name || format!("{}/{}", tool.source(), tool.name()) == name)
    }

    /// What `load_extra` answers.
    pub fn load(&self, name: &str, read_only: bool) -> Result<String, String> {
        let name = name.trim().trim_matches('/');
        if let Some(skill) = self.skills.iter().find(|skill| skill.name == name) {
            return skill.instructions();
        }
        if let Some(tool) = self.find(name, read_only) {
            return Ok(shorten(&explain(&self.label(tool), tool.as_ref()), ANSWER));
        }
        if let Some((folder, file)) = name.split_once('/')
            && let Some(skill) = self.skills.iter().find(|skill| skill.name == folder)
        {
            return skill.file(file);
        }
        let all = name == "all";
        let tools: Vec<_> = self.visible(read_only).into_iter().filter(|tool| all || tool.source() == name).collect();
        let skills = self.skills.iter().filter(|_| all).map(|skill| (skill.name.clone(), &*skill.description));
        let lines: String = skills
            .chain(tools.iter().map(|tool| (self.label(tool), tool.description())))
            .map(|(name, description)| format!("- {name}: {}\n", brief(description, LENGTHS[0])))
            .collect();
        if lines.is_empty() {
            let names: Vec<_> = self.skills.iter().map(|skill| skill.name.clone()).collect();
            let tools = self.visible(read_only).into_iter().map(|tool| self.label(tool));
            let known: Vec<_> = names.into_iter().chain(tools).collect();
            return Err(shorten(&format!("there is no extra called '{name}'. There are: {}", known.join(", ")), 1500));
        }
        Ok(shorten(&format!("{lines}Load one by its name before using it."), ANSWER))
    }
}

/// How to call a tool.
fn explain(label: &str, tool: &dyn ExternalTool) -> String {
    format!(
        "{}\n\nCall it with use_extra, name \"{label}\". Its arguments, as a JSON schema:\n{}",
        tool.description().trim(),
        tool.parameters()
    )
}

/// What is wrong with the arguments, with how they should be. Better said now than after bothering the person.
pub fn missing(label: &str, tool: &dyn ExternalTool, arguments: &Value) -> Option<String> {
    let parameters = tool.parameters();
    let required = parameters.get("required").and_then(Value::as_array)?;
    let absent: Vec<&str> =
        required.iter().filter_map(Value::as_str).filter(|name| arguments.get(name).is_none()).collect();
    (!absent.is_empty())
        .then(|| shorten(&format!("missing arguments: {}\n\n{}", absent.join(", "), explain(label, tool)), ANSWER))
}

/// The first sentence, up to a length.
fn brief(text: &str, length: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(line.split_once(". ").map_or(line.trim_end_matches('.'), |(first, _)| first), length)
}

fn cut(text: &str, length: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= length {
        return line;
    }
    if length == 0 {
        return String::new();
    }
    let cut: String = line.chars().take(length).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(start, _)| start))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(&'static str, String);

    impl ExternalTool for Fake {
        fn source(&self) -> &str {
            self.0
        }

        fn name(&self) -> &str {
            &self.1
        }

        fn description(&self) -> &str {
            "Does something useful with the numbers of the month. Then it says a lot more about that."
        }

        fn parameters(&self) -> Value {
            json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"]})
        }

        fn call(&self, _: &Value, _: &Cancel) -> Result<String, String> {
            Ok("done".into())
        }
    }

    fn extras(tools: &[(&'static str, usize)]) -> Extras {
        let mut extras = Extras::default();
        for (source, count) in tools {
            (0..*count).for_each(|n| extras.add(Arc::new(Fake(source, format!("tool{n}")))));
        }
        extras
    }

    fn listed(extras: &Extras, room: usize) -> String {
        extras.schemas(false, room)[0]["function"]["description"].as_str().unwrap().into()
    }

    #[test]
    fn nothing_plugged_in_costs_nothing_and_a_huge_server_costs_little() {
        assert!(Extras::default().schemas(false, 2500).is_empty());
        let few = listed(&extras(&[("a", 2)]), 2500);
        assert!(few.ends_with("\n- tool1: Does something useful with the numbers of the month"), "{few}");
        let many = listed(&extras(&[("a", 400)]), 2500);
        assert!(many.ends_with("\n- a: 400 tools, load it to see their names"), "{many}");
        assert!(extras(&[("a", 400)]).load("a", false).unwrap().contains("- tool0: Does"));
    }

    #[test]
    fn a_skill_keeps_when_to_use_it_beside_many_tools() {
        let folder = tempfile::tempdir().unwrap();
        let skill = folder.path().join("changelog");
        std::fs::create_dir(&skill).unwrap();
        let text =
            "---\nname: changelog\ndescription: How to write an entry. Use it for any change in the changelog.\n---\nx";
        std::fs::write(skill.join("SKILL.md"), text).unwrap();
        let tools = (0..12).map(|n| Arc::new(Fake("server", format!("tool_{n}"))) as Arc<dyn ExternalTool>).collect();
        let extras = Extras { skills: skills::find(&[folder.path().to_path_buf()]), tools, ..Extras::default() };
        for room in [4000, 400, 200] {
            let schema = extras.schemas(false, room)[0].to_string();
            assert!(schema.contains("Use it for any change in the changelog"), "{room}: {schema}");
        }
        assert!(!extras.schemas(false, 60)[0].to_string().contains("How to write"));
    }

    #[test]
    fn a_repeated_name_is_told_apart() {
        let extras = extras(&[("a", 1), ("b", 1)]);
        assert!(listed(&extras, 2500).contains("- b/tool0:"));
        assert_eq!(extras.find("b/tool0", false).unwrap().source(), "b");
        assert!(extras.find("tool0", false).is_none());
        assert!(extras.load("tool0", false).unwrap_err().contains("a/tool0, b/tool0"));
        // None of these says that it only reads.
        assert!(extras.schemas(true, 2500).is_empty() && extras.find("b/tool0", true).is_none());
    }

    #[test]
    fn a_call_without_its_arguments_teaches_them() {
        let extras = extras(&[("a", 1)]);
        let tool = extras.find("tool0", false).unwrap();
        assert!(missing("tool0", tool.as_ref(), &json!({})).unwrap().contains("\"integer\""));
        assert_eq!(missing("tool0", tool.as_ref(), &json!({"n": 1})), None);
    }
}
