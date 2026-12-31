//! The tool descriptions sent to the model. A fine-tuned model learns these exact names, so changing
//! them means training again.

use serde_json::{Value, json};

/// A description in the format of the chat API.
pub fn tool(name: &str, description: &str, parameters: Value) -> Value {
    json!({"type": "function", "function": {"name": name, "description": description, "parameters": parameters}})
}

fn own(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    tool(name, description, json!({"type": "object", "properties": properties, "required": required}))
}

/// Tools that only look at the project.
pub fn readers(git: bool) -> Vec<Value> {
    let mut tools = vec![
        own(
            "list_files",
            "List the project's files",
            json!({"path": {"type": "string"}, "limit": {"type": "integer"}}),
            &[],
        ),
        own(
            "search_files",
            "Search the project's files with a regular expression",
            json!({"pattern": {"type": "string"}, "path": {"type": "string"}, "limit": {"type": "integer"}}),
            &["pattern"],
        ),
        own(
            "read_file",
            "Read a file. Each line starts with its number",
            json!({"path": {"type": "string"}, "start_line": {"type": "integer"}, "end_line": {"type": "integer"}}),
            &["path"],
        ),
    ];
    // Projects without git should not spend prompt tokens on it.
    if git {
        tools.push(own(
            "git",
            "Look at the git repository: status, diff or log",
            json!({"action": {"type": "string", "enum": ["status", "diff", "log"]}, "path": {"type": "string"},
                   "staged": {"type": "boolean"}, "limit": {"type": "integer"}}),
            &["action"],
        ));
    }
    tools
}

/// Tools that change something.
pub fn writers(git: bool) -> Vec<Value> {
    let mut tools = vec![
        own(
            "edit_file",
            "Replace text in a file. old_text must be copied exactly and appear only once",
            json!({"path": {"type": "string"}, "old_text": {"type": "string"}, "new_text": {"type": "string"}}),
            &["path", "old_text", "new_text"],
        ),
        own(
            "write_file",
            "Write a whole file, creating it if needed",
            json!({"path": {"type": "string"}, "content": {"type": "string"}}),
            &["path", "content"],
        ),
        own(
            "run_command",
            "Run one program in the project folder, without a shell",
            json!({"command": {"type": "string"}}),
            &["command"],
        ),
    ];
    if git {
        tools.push(own(
            "git_commit",
            "Commit the listed files",
            json!({"message": {"type": "string"}, "paths": {"type": "array", "items": {"type": "string"}}}),
            &["message", "paths"],
        ));
    }
    tools
}

/// Experimental treatment C/D: change descriptions only, never tool names, arguments or permissions.
pub fn guidance_v2(tools: &mut [Value]) {
    for tool in tools {
        let description = match tool["function"]["name"].as_str() {
            Some("list_files") => "List files to discover project structure. Narrow the path when known.",
            Some("search_files") => {
                "Search project files with a regular expression to locate relevant definitions, uses or errors."
            }
            Some("read_file") => {
                "Read a file with line numbers; use start_line and end_line for relevant sections of long files."
            }
            Some("git") => {
                "Inspect git status, diff or log. Use status or diff to understand existing changes before modifying them."
            }
            Some("edit_file") => {
                "Make a targeted change to an existing file. Prefer this for edits; old_text must match exactly once, new_text replaces it."
            }
            Some("write_file") => {
                "Create a new file or intentionally replace its whole contents. Prefer edit_file for targeted changes to existing files."
            }
            Some("run_command") => {
                "Run one program in the project folder for execution or verification. No shell, pipes or command chaining; output is captured."
            }
            Some("git_commit") => "Commit only the listed files when requested. Inspect changes before committing.",
            _ => continue,
        };
        tool["function"]["description"] = json!(description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guidance_changes_only_descriptions() {
        for git in [false, true] {
            let mut original = readers(git);
            original.extend(writers(git));
            let mut guided = original.clone();
            guidance_v2(&mut guided);
            assert_ne!(original, guided);
            assert_eq!(original.len(), guided.len());
            for (old, new) in original.iter_mut().zip(&mut guided) {
                old["function"]["description"] = Value::Null;
                new["function"]["description"] = Value::Null;
            }
            assert_eq!(original, guided);
        }
    }

    #[test]
    fn write_and_edit_have_explicit_selection_guidance() {
        let mut tools = writers(false);
        guidance_v2(&mut tools);
        assert!(tools[0]["function"]["description"].as_str().unwrap().contains("targeted"));
        assert!(tools[1]["function"]["description"].as_str().unwrap().contains("Prefer edit_file"));
    }
}
