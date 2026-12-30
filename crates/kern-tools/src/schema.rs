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

/// The steps of a long request, which the model writes down and marks.
pub fn tasks() -> Value {
    own(
        "update_tasks",
        "For a request with several parts: list each part, then mark it with [x] when done. Send the whole list every time",
        json!({"tasks": {"type": "array", "items": {"type": "string"}}}),
        &["tasks"],
    )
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
