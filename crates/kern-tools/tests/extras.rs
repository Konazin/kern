//! Skills and MCP servers as the agent meets them, with a real server process.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use kern_llm::{Cancel, ToolCall};
use kern_tools::{Access, Approval, Extra, ServerConfig, Sources, Status, ToolResult, Toolbox};
use serde_json::{Value, json};

const SERVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/server.py");
/// Room for the list, in letters.
const ROOM: usize = 1200;

fn server(kind: &str) -> ServerConfig {
    ServerConfig {
        command: "python".into(),
        args: vec![SERVER.into(), kind.into()],
        env: [("GIVEN".to_string(), "given".to_string())].into(),
        ..ServerConfig::default()
    }
}

fn open(folder: &Path, sources: &Sources, access: Access) -> Toolbox {
    let data = folder.join("data");
    let mut tools = Toolbox::new(folder, &data, access, Arc::new(|_: &Approval| true)).unwrap();
    tools.set_extras(sources.open(folder, &data, &|_| true));
    assert_eq!(tools.extras().learn(&Cancel::default()), []);
    tools
}

fn call(tools: &mut Toolbox, name: &str, arguments: Value) -> ToolResult {
    tools.run(&ToolCall::parse("1", name, &arguments.to_string()), &Cancel::default())
}

fn list(tools: &Toolbox) -> String {
    tools.extra_schemas(ROOM)[0]["function"]["description"].as_str().unwrap().into()
}

#[test]
fn every_kind_of_server_works() {
    std::thread::scope(|scope| {
        for kind in ["modern", "old", "leaves", "silent"] {
            scope.spawn(move || {
                let folder = tempfile::tempdir().unwrap();
                let sources = Sources { servers: vec![("math".into(), server(kind))], ..Sources::default() };
                let mut tools = open(folder.path(), &sources, Access::Full);
                assert!(list(&tools).ends_with("\n- sum: Adds numbers\n- fail: Fails"), "{kind}: {}", list(&tools));
                assert!(call(&mut tools, "load_extra", json!({"name": "sum"})).text.contains("\"numbers\""));
                let result = call(&mut tools, "use_extra", json!({"name": "sum", "arguments": {"numbers": [1, 2]}}));
                // The environment has what was given and nothing secret.
                assert_eq!(result.text, "3 given None\n[image left out]", "{kind}");
                assert!(call(&mut tools, "fail", json!({})).text.contains("it broke"));
            });
        }
    });
}

#[test]
fn a_known_server_only_starts_when_it_is_used() {
    let folder = tempfile::tempdir().unwrap();
    let mut config = server("modern");
    let sources = Sources { servers: vec![("math".into(), config.clone())], ..Sources::default() };
    drop(open(folder.path(), &sources, Access::Full));
    assert_eq!(
        sources.list(folder.path(), &folder.path().join("data")),
        [Extra::Server { name: "math".into(), tools: 2 }]
    );

    // Had it started, it would have complained about this variable.
    config.env.insert("X".into(), "$KERN_MISSING".into());
    let sources = Sources { servers: vec![("math".into(), config)], ..Sources::default() };
    let mut tools = open(folder.path(), &sources, Access::Full);
    assert!(list(&tools).contains("- sum"));
    let result = call(&mut tools, "sum", json!({"numbers": [1]}));
    assert_eq!(result.status, Status::Failed);
    assert!(result.text.contains("KERN_MISSING"), "{}", result.text);
}

#[test]
fn a_big_server_takes_little_of_the_prompt() {
    let folder = tempfile::tempdir().unwrap();
    let sources = Sources { servers: vec![("math".into(), server("big"))], ..Sources::default() };
    let mut tools = open(folder.path(), &sources, Access::Full);
    let size: usize = tools.extra_schemas(ROOM).iter().map(|schema| schema.to_string().len()).sum();
    assert!(size < ROOM + 700, "{size}");
    assert!(call(&mut tools, "load_extra", json!({"name": "math"})).text.contains("- sum59: Adds numbers"));
    // Small models leave the object out, or write it as text.
    for arguments in
        [json!({"name": "sum7", "numbers": [4]}), json!({"name": "sum7", "arguments": "{\"numbers\": [4]}"})]
    {
        assert!(call(&mut tools, "use_extra", arguments).text.starts_with("4 "));
    }
}

#[test]
fn a_server_that_does_not_open_says_why() {
    let folder = tempfile::tempdir().unwrap();
    let broken = ServerConfig { command: "kern-no-such-server".into(), ..ServerConfig::default() };
    let sources = Sources { servers: vec![("bad".into(), broken)], ..Sources::default() };
    let data = folder.path().join("data");
    let mut extras = sources.open(folder.path(), &data, &|_| true);
    let failed = extras.learn(&Cancel::default());
    assert_eq!(failed, [("bad".to_string(), "program not found: kern-no-such-server".to_string())]);
    assert!(extras.schemas(false, ROOM).is_empty());
    assert!(sources.open(folder.path(), &data, &|_| false).learn(&Cancel::default()).is_empty());
}

#[test]
fn a_skill_is_read_only_when_asked() {
    let folder = tempfile::tempdir().unwrap();
    let skill = folder.path().join(".kern/skills/invoice");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: invoice\ndescription: Makes invoices. Use for bills.\n---\nStep one\n",
    )
    .unwrap();
    let mut tools = open(folder.path(), &Sources::default(), Access::Read);
    let schemas = tools.extra_schemas(ROOM);
    assert_eq!(schemas.len(), 1, "without outside tools there is nothing to call");
    assert!(list(&tools).ends_with("\n- invoice: Makes invoices. Use for bills") && !list(&tools).contains("Step one"));
    assert_eq!(call(&mut tools, "load_extra", json!({"name": "invoice"})).text, "Step one");
    let wrong = call(&mut tools, "use_extra", json!({"name": "invoice", "arguments": {}}));
    assert!(wrong.text.contains("Read it with load_extra"), "{}", wrong.text);
}
