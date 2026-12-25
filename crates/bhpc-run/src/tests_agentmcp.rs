use serde_json::{json, Value};

use crate::agentmcp::McpServer;
use crate::tests_agentctl::FakeGame;

fn talk(port: u16, messages: &[Value]) -> Vec<Value> {
    let input: String = messages.iter().map(|m| format!("{m}\n\n")).collect();
    let mut out = Vec::new();
    McpServer::new(port).serve(&mut input.as_bytes(), &mut out);
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn call(id: u32, name: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": arguments } })
}

#[test]
fn the_handshake_lists_the_tools() {
    let replies = talk(
        1,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize" }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/list" }),
        ],
    );
    assert_eq!(replies.len(), 5, "a notification gets no answer");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "blockheads");
    assert_eq!(replies[1]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[2], json!({ "jsonrpc": "2.0", "id": 3, "result": {} }));
    let tools = replies[3]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let expected = [
        "blockheads",
        "status",
        "look",
        "inventory",
        "go",
        "act",
        "remove",
        "attack",
        "select",
        "use",
        "stop",
        "sleep",
        "wake",
        "ride",
        "steer",
        "view",
        "follow",
        "resume",
        "close",
        "recipes",
        "craft",
        "fuel",
        "chest",
        "put",
        "take",
        "drop",
        "do",
        "wait",
    ];
    assert_eq!(names, expected);
    let schema = |name: &str| &tools[names.iter().position(|n| *n == name).unwrap()]["inputSchema"];
    assert_eq!(schema("go")["required"], json!(["x", "y"]));
    assert_eq!(schema("steer")["required"], json!(["direction"]));
    assert_eq!(schema("steer")["properties"]["direction"]["type"], "string");
    assert_eq!(schema("steer")["properties"]["seconds"]["type"], "integer");
    assert_eq!(schema("go")["properties"]["wait_seconds"]["type"], "integer");
    assert_eq!(schema("select")["required"], json!(["slot"]));
    assert_eq!(schema("select")["properties"]["inside"]["type"], "integer");
    assert_eq!(schema("craft")["required"], json!(["x", "y", "item"]));
    assert_eq!(schema("recipes")["required"], json!(["x", "y"]));
    assert_eq!(schema("chest")["required"], json!([]));
    assert_eq!(schema("chest")["properties"]["x"]["type"], "integer");
    assert_eq!(schema("put")["required"], json!(["slot"]));
    assert_eq!(schema("put")["properties"]["inside"]["type"], "integer");
    assert_eq!(schema("take")["required"], json!(["slot"]));
    assert_eq!(schema("take")["properties"]["count"]["type"], "integer");
    assert_eq!(schema("do")["required"], json!(["action"]));
    assert_eq!(schema("do")["properties"]["action"]["type"], "string");
    assert_eq!(schema("do")["properties"]["args"]["items"]["type"], "string");
    assert_eq!(schema("look")["required"], json!([]));
    assert_eq!(schema("look")["properties"]["radius"]["type"], "integer");
    assert_eq!(schema("stop")["properties"].as_object().unwrap().len(), 1);
    assert_eq!(replies[4]["error"]["code"], -32601);
}

#[test]
fn tool_calls_reach_the_game() {
    let game = FakeGame::start();
    game.keep_busy(1);
    let mut out = Vec::new();
    McpServer::new(game.port).serve(&mut "this is not json\n".as_bytes(), &mut out);
    assert!(String::from_utf8(out).unwrap().contains("-32700"));
    let replies = talk(
        game.port,
        &[
            call(1, "look", json!({ "radius": 2 })),
            call(2, "go", json!({ "x": 3, "y": 4, "wait_seconds": 5 })),
            call(3, "status", json!({ "blockhead": "NOBODY" })),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "blockheads" } }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {} }),
        ],
    );
    let text = |i: usize| replies[i]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text(0).contains("JULIA is at x=10 y=20") && replies[0]["result"]["isError"] == false, "{}", text(0));
    assert!(text(1).contains("\"queued\": true") && text(1).contains("\"idle\": true"), "{}", text(1));
    assert_eq!((text(2), &replies[2]["result"]["isError"]), ("no blockhead is called NOBODY", &json!(true)));
    assert!(text(3).contains("JULIA"), "{}", text(3));
    assert!(text(4).contains("no \"cmd\"") && replies[4]["result"]["isError"] == true, "{}", text(4));
}

#[test]
fn a_tool_call_without_a_game_is_an_error_result() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let replies = talk(port, &[call(1, "blockheads", json!({}))]);
    assert_eq!(replies[0]["result"]["isError"], true);
    assert!(replies[0]["result"]["content"][0]["text"].as_str().unwrap().contains("no game is listening"));
}
