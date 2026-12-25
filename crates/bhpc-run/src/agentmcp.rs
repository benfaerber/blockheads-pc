//! The agent control channel as an MCP server (`bhpc-run agent mcp`): JSON-RPC 2.0, one message per line on
//! stdin/stdout, tools only. Each tool call opens a connection to the game, so the server can start before the game.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::agentctl::Session;

const PROTOCOL: &str = "2025-06-18";
const INSTRUCTIONS: &str = "Steers blockheads in a running game of The Blockheads (Blockheads PC with \"AI control\" \
switched on). The world is a grid of tiles: x grows to the right, y grows upward. A blockhead stands in the tile at \
its x/y; the ground is the tile below. Use look to see the tiles around a blockhead, go to walk, act to do what a \
tap on a tile does with the held item (dig a block, chop a tree, pick something up, place the held block), select to \
hold another inventory item. Blockheads take time: pass wait_seconds to go and act, or call wait, then look again.";

struct Tool {
    name: &'static str,
    about: &'static str,
    takes_tile: bool,
    extra: Option<(&'static str, &'static str)>,
}

const TOOLS: [Tool; 14] = [
    Tool {
        name: "blockheads",
        about: "List the blockheads that can be steered, with position and state.",
        takes_tile: false,
        extra: None,
    },
    Tool {
        name: "status",
        about: "Where a blockhead is, its health, hunger and energy, and whether it is busy.",
        takes_tile: false,
        extra: None,
    },
    Tool {
        name: "look",
        about: "A map of the tiles around a blockhead, one character per tile, with a legend and coordinates.",
        takes_tile: false,
        extra: Some(("radius", "How many tiles to show in each direction (default 8).")),
    },
    Tool { name: "inventory", about: "What a blockhead carries, by inventory slot.", takes_tile: false, extra: None },
    Tool { name: "go", about: "Walk to a tile (the game finds the path).", takes_tile: true, extra: None },
    Tool {
        name: "act",
        about: "Do what a tap on a tile does with the held item: dig a block, chop a tree, pick fruit, place the held \
block. The blockhead walks there first.",
        takes_tile: true,
        extra: None,
    },
    Tool {
        name: "select",
        about: "Hold the item of an inventory slot (see inventory).",
        takes_tile: false,
        extra: Some(("slot", "The inventory slot, counted from 0.")),
    },
    Tool {
        name: "use",
        about: "Use the held item on the blockhead itself, such as eating the held food.",
        takes_tile: false,
        extra: None,
    },
    Tool { name: "stop", about: "Drop everything the blockhead was told to do.", takes_tile: false, extra: None },
    Tool {
        name: "sleep",
        about:
            "Lie down and sleep where the blockhead stands. A blockhead whose energy is near 0 barely moves until it \
                has slept; it wakes up by itself when rested.",
        takes_tile: false,
        extra: None,
    },
    Tool { name: "wake", about: "Wake a sleeping blockhead.", takes_tile: false, extra: None },
    Tool { name: "follow", about: "Keep the game's camera on the blockhead.", takes_tile: false, extra: None },
    Tool {
        name: "resume",
        about: "Leave the game's pause menu. A status with game_paused true means nothing happens until this is sent.",
        takes_tile: false,
        extra: None,
    },
    Tool {
        name: "wait",
        about: "Wait until the blockhead has nothing left to do, then report its status.",
        takes_tile: false,
        extra: Some(("wait_seconds", "How long to wait at most (default 60).")),
    },
];

impl Tool {
    fn schema(&self) -> Value {
        let whole = |about: &str| json!({ "type": "integer", "description": about });
        let mut properties = json!({
            "blockhead": { "type": "string", "description": "The blockhead's name; the one being played when left out." },
        });
        let mut required = Vec::new();
        if self.takes_tile {
            properties["x"] = whole("The tile's x.");
            properties["y"] = whole("The tile's y.");
            properties["wait_seconds"] = whole("Wait up to this many seconds for the blockhead to finish.");
            required.extend(["x", "y"]);
        }
        if let Some((name, about)) = self.extra {
            properties[name] = whole(about);
            required.extend((name == "slot").then_some(name));
        }
        json!({
            "name": self.name,
            "description": self.about,
            "inputSchema": { "type": "object", "properties": properties, "required": required },
        })
    }
}

pub struct McpServer {
    port: u16,
}

impl McpServer {
    pub fn new(port: u16) -> McpServer {
        McpServer { port }
    }

    /// Answers the messages on `input` until it ends.
    pub fn serve(&self, input: &mut dyn BufRead, out: &mut dyn Write) {
        for line in input.lines().map_while(Result::ok).filter(|l| !l.trim().is_empty()) {
            if let Some(reply) = self.answer(&line) {
                let _ = writeln!(out, "{reply}");
                let _ = out.flush();
            }
        }
    }

    fn answer(&self, line: &str) -> Option<Value> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Some(
                json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "parse error" } }),
            );
        };
        let id = message.get("id")?.clone();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match message.get("method").and_then(Value::as_str).unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "blockheads", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": TOOLS.iter().map(Tool::schema).collect::<Vec<_>>() }),
            "tools/call" => self.call(&params),
            other => {
                let error = json!({ "code": -32601, "message": format!("unknown method {other}") });
                return Some(json!({ "jsonrpc": "2.0", "id": id, "error": error }));
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(&self, params: &Value) -> Value {
        let mut request = params.get("arguments").filter(|a| a.is_object()).cloned().unwrap_or(json!({}));
        request["cmd"] = params.get("name").cloned().unwrap_or(Value::Null);
        let outcome = Session::open(self.port).and_then(|mut session| session.perform(&request));
        let failed = outcome.is_err();
        let text = outcome.unwrap_or_else(|e| e);
        json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
    }
}
