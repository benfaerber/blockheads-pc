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
hold another inventory item. Workbenches make things: recipes lists what one makes and craft makes it. Chests store \
things: act on a chest's tile to open it, then chest, put and take. Blockheads take time: pass wait_seconds to go and \
act, or call wait, then look again.";

struct Tool {
    name: &'static str,
    about: &'static str,
    takes_tile: bool,
    extra: &'static [(&'static str, &'static str)],
}

const TOOLS: [Tool; 28] = [
    Tool {
        name: "blockheads",
        about: "List the blockheads that can be steered, with position and state.",
        takes_tile: false,
        extra: &[],
    },
    Tool {
        name: "status",
        about: "Where a blockhead is, its health, hunger and energy and whether it is busy. Also what a player reads off \
                the screen: notice (the message at the top, such as why the blockhead is slow), light (0 to 1; below 0.1 \
                it cannot see and moves and works slowly), daylight (low at night), temperature, environment (how well \
                it copes with light, temperature and exposure), rain and drowning. trading tells a run of deals at a trade portal that is still going. work tells what the blockhead is at work on right now: doing, the \
item it works with and, for a dig, tool (right, wrong or hand: a tool that broke shows as bare hand). making tells what the blockhead is \
                crafting: the item, how many are left, how far the one in work is (done, 0 to 1) and about how many \
                seconds remain. popup is the alert the game shows over everything, or null: while one is up nothing \
                else can be seen or done on the screen, so answer it with do press. jetpack tells the fuel of a worn jet pack. world_width is how many tiles the world is around: x wraps there.",
        takes_tile: false,
        extra: &[],
    },
    Tool {
        name: "look",
        about: "A map of the tiles around a blockhead, one character per tile, with a legend and coordinates. Under it: \
                objects (workbenches, chests), dropped (items lying on the ground; walking there picks them up) and \
                creatures (animals in view, such as dodo or dropbear, each with its health from 1 down to 0), plants (each tree \
with its kind and height and each crop with its kind and whether it flowers, at the tile it grows from). The map names \
what stands in a tile too: a ladder, a door, a window, a lantern, a fire. A comma is air in front of a back wall (the \
legend names the wall's blocks): a room with back walls is shelter, a dot is open air. A tree's tiles read leaves and \
tree trunk, with what they give. An object tells more where the game shows more: a sign its text, a working bench what \
it is making and how far it is, a machine its electricity. An animal tells its name, whether it is tame, its fullness, its breed (breed_number 12 and up is a unicorn for a donkey), its age_minutes and whether it can_mate. A door reads open or closed: a blockhead walks through \
a door by itself when the door's bottom tile is level with the floor on both sides. A tree tells the fruit it bears. \
A rail reads as the game shapes it: rail (level), rail sloping up to the east or west, rail at the foot of a slope. \
tracks lists the rails in view as lines, each from its west end to its east end with its number of rails: rails in \
neighbouring columns join when they lie level or one apart in height, so one railway that shows as two tracks has a gap \
between one's east end and the other's west end, and a car that runs off an end falls off and lies there as an item. A \
rail can only be laid on a tile that has a solid block right under it.",
        takes_tile: false,
        extra: &[("radius", "How many tiles to show in each direction (default 8).")],
    },
    Tool {
        name: "inventory",
        about: "What a blockhead carries, by inventory slot. A used tool or piece of clothing tells its condition: \
how much of it is left, from 1 down to 0, where it breaks (of a stack, the most used one).",
        takes_tile: false,
        extra: &[],
    },
    Tool { name: "go", about: "Walk to a tile (the game finds the path).", takes_tile: true, extra: &[] },
    Tool {
        name: "act",
        about: "Do what a tap on a tile does with the held item: dig a block, chop a tree, pick fruit, place the held \
block, open the chest that stands there. The blockhead walks there first. The answer carries the game's green or red \
highlight: tool is right, wrong, or hand when the blockhead digs with its bare hand because it holds no tool (slow: \
the hand print over its head), and right_tools lists the carried items the game would mark green for this, with their \
slot (and inside for a place in a basket). A dig takes the right tool by itself when one is carried and another item \
is held: dug_with names it, and the held item stays the same. So wrong or hand on a dig means no fitting tool is \
carried.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "remove",
        about: "Take up what stands on a tile, as the Remove button of the game's menu does: a chest, a workbench, a \
bed, a campfire. It becomes an item again (a chest keeps what is in it). The blockhead walks there first and needs a \
free inventory slot.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "attack",
        about: "Go after an animal with the held item, as a tap on the animal does: the blockhead follows it even when \
it moves, and strikes once. Give the tile look listed it at; the nearest animal within 8 tiles is taken. The answer \
names the animal and its health (1 = unhurt). Pass wait_seconds, then look: the animal's health has dropped, or it is \
gone and what it left lies under dropped. Call again until it is gone. With food it likes or shears held, the same tap \
feeds or shears instead.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "select",
        about:
            "Hold the item of an inventory slot (see inventory). What a blockhead digs up often lands in its basket.",
        takes_tile: false,
        extra: &[
            ("slot", "The inventory slot, counted from 0."),
            ("inside", "When that slot holds a basket: the place inside it whose item to hold, counted from 0."),
        ],
    },
    Tool {
        name: "use",
        about: "Use the held item on the blockhead itself: eat the held food, or put on the held piece of clothing (it \
moves to inventory slot 0, the clothing slot).",
        takes_tile: false,
        extra: &[],
    },
    Tool { name: "stop", about: "Drop everything the blockhead was told to do.", takes_tile: false, extra: &[] },
    Tool {
        name: "sleep",
        about:
            "Lie down and sleep where the blockhead stands. A blockhead whose energy is near 0 barely moves until it \
                has slept; it wakes up by itself when rested.",
        takes_tile: false,
        extra: &[],
    },
    Tool { name: "wake", about: "Wake a sleeping blockhead.", takes_tile: false, extra: &[] },
    Tool {
        name: "ride",
        about: "Board the boat, hand car or train car at a tile (the map of look names them). The blockhead walks \
there and gets on; status then tells riding. A donkey is mounted by attack with a carrot on a stick held.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "steer",
        about: "Steer what the blockhead rides, as a phone player does by tilting the device: lean left, right, up \
or down for some seconds (a boat sails, a hand car is pumped along its rails, a donkey walks), then the ride coasts \
to a halt. stop ends a lean early; off gets the blockhead off its ride. Check status for where the ride got to.",
        takes_tile: false,
        extra: &[
            ("direction", "left, right, up, down, stop or off."),
            ("seconds", "How long to lean (default 3, at most 30)."),
        ],
    },
    Tool {
        name: "view",
        about: "Turn the game's camera to a tile far from every blockhead, as a player pans there. The game only \
keeps the world loaded around blockheads and the camera: a workbench or portal further away answers recipes and \
craft with there is no workbench until it is in view. To teleport to a far portal: view its tile, wait a few \
seconds, read recipes there, then craft its teleport here entry. The camera returns with the next order or follow.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "follow",
        about: "Keep the game's camera on the blockhead. With a blockhead named, that one becomes the one being \
played: the one commands without a name go to. With several blockheads the camera moves by itself to the one that \
was last given something to do, and away from one that sleeps or stands while another works.",
        takes_tile: false,
        extra: &[],
    },
    Tool {
        name: "resume",
        about: "Leave the game's pause menu. A status with game_paused true means nothing happens until this is sent.",
        takes_tile: false,
        extra: &[],
    },
    Tool {
        name: "close",
        about: "Close the panels the game has open on the screen (the status panel that stays after a sleep).",
        takes_tile: false,
        extra: &[],
    },
    Tool {
        name: "recipes",
        about: "What the workbench at a tile makes (the portal is one too; look lists workbenches under objects): \
each item with its number in the list, what it needs and whether the blockhead carries enough. Time crystals are not \
carried: a recipe that needs them is paid from the count that status gives as time_crystals. A furnace, kiln or other \
burner also tells its fuel: how much is left (crafting stops at 0) and the things it burns, each with its number.",
        takes_tile: true,
        extra: &[],
    },
    Tool {
        name: "craft",
        about: "Make an item at the workbench at a tile. The blockhead walks there, and crafting takes a while: \
check status and the inventory afterwards. Two entries of a portal are no craft: blockhead warps in a new blockhead \
with a name and look of the game's choosing (it becomes the one being played; name the blockhead in every call from \
then on), and teleport here brings the blockhead to that portal at once from wherever it is.",
        takes_tile: true,
        extra: &[
            ("item", "The item's number in the list recipes printed."),
            ("count", "How many times to make it (default 1)."),
        ],
    },
    Tool {
        name: "fuel",
        about: "Feed the furnace, kiln or other burner at a tile from the inventory. The blockhead must stand next to \
it. A burner holds at most 10 fuel.",
        takes_tile: true,
        extra: &[
            ("item", "The fuel's number in the burns list that recipes printed under fuel."),
            ("count", "How many to put in (default 1)."),
        ],
    },
    Tool {
        name: "chest",
        about: "What a chest holds, by chest slot: the chest at a tile (look lists chests under objects), or without \
x and y the chest the blockhead has open.",
        takes_tile: false,
        extra: &[("x", "The chest's x."), ("y", "The chest's y.")],
    },
    Tool {
        name: "put",
        about: "Move items from the inventory into the chest the blockhead has open (open it with act on its tile \
and wait). The chest stacks them with the same kind or uses a free slot.",
        takes_tile: false,
        extra: &[
            ("slot", "The inventory slot, counted from 0."),
            ("count", "How many items to move (default: all of them)."),
            ("inside", "When that slot holds a basket: the place inside it whose items to move, counted from 0."),
        ],
    },
    Tool {
        name: "take",
        about: "Move items from the chest the blockhead has open into its inventory.",
        takes_tile: false,
        extra: &[
            ("slot", "The chest slot, counted from 0 (see chest)."),
            ("count", "How many items to move (default: all of them)."),
        ],
    },
    Tool {
        name: "drop",
        about: "Drop items from the inventory on the ground where the blockhead stands, to free a slot. They lie there \
as dropped items (look lists them) and are picked up again by act on their tile.",
        takes_tile: false,
        extra: &[
            ("slot", "The inventory slot, counted from 0."),
            ("count", "How many items to drop (default: all of them)."),
            ("inside", "When that slot holds a basket: the place inside it whose items to drop, counted from 0."),
        ],
    },
    Tool {
        name: "do",
        about: "The rarer things a player does in panels and popups. action names one, args are its words. \
popup: the alert the game shows over everything, with its words and button captions (status gives it as popup too). \
press: press the button of that alert whose caption args give, as in press [\"NOT NOW\"]. \
meditate: sit down and meditate. \
hurry: finish at once for time crystals, as the Complete button does: the blockhead's craft, or its sleep when it is \
asleep (it wakes rested; a blockhead that was not on screen is put there first and hurry has to be asked again). \
jetfuel: put carried fuel into the jet pack it wears. freeflight: the jet pack's free flight button. \
name: give the tame animal at a tile a name, args [X, Y, NAME]. \
write: the text of the sign at a tile, or the name of the train station there, args [X, Y, TEXT]; a blockhead that \
has just put a sign down stays busy at the game's own text prompt until stop. \
paint: make a painting at an easel of a picture you draw, args [X, Y, ITEM, ROW, ROW, ...]: ITEM is the painting's \
number in the easel's recipes, each ROW a word of colour letters, top row first, all the same length (w white, k black, \
r red, o orange, y yellow, g green, b blue, s sky blue, n brown, and more: help lists them); the picture is stretched \
over the painting. craft refuses paintings, which need this. \
trade: at a trade portal (act on it first), what it deals in with prices in copper coins; args [\"buy\"] or [\"sell\"] \
turn the panel to that side, [\"buy\", ITEM, TIMES] and [\"sell\", ITEM, TIMES] press that item's button, [\"upgrade\"] \
raises the portal's level so that it deals in more. Deals are made one at a time, a few a second, 100 a command at most: \
status tells trading until a run is done, another buy or sell is refused until then, [\"stop\"] ends it. \
move: move carried items to another slot, args [FROM, TO] or [FROM, TO, COUNT], each a slot number or SLOT.PLACE for a \
place inside the basket in that slot, as in move [\"6\", \"3.1\"]. \
help: the full list this game build knows, with what each takes.",
        takes_tile: false,
        extra: &[
            ("action", "The action's name."),
            ("args", "The action's words, in order: numbers too are written as strings."),
        ],
    },
    Tool {
        name: "wait",
        about: "Wait until the blockhead has nothing left to do, then report its status.",
        takes_tile: false,
        extra: &[("wait_seconds", "How long to wait at most (default 60).")],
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
        for (name, about) in self.extra {
            properties[*name] = match *name {
                "direction" | "action" => json!({ "type": "string", "description": about }),
                "args" => json!({ "type": "array", "items": { "type": "string" }, "description": about }),
                _ => whole(about),
            };
            required.extend(["slot", "item", "direction", "action"].contains(name).then_some(*name));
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
