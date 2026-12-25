//! `bhpc-run agent ...`: the command line of the agent control channel ([`crate::agentctl`]).

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::agentctl::{Command, Session, DEFAULT_PORT};
use crate::agentmcp::McpServer;

pub const USAGE: &str = "usage: bhpc-run agent [--port N] [--blockhead NAME] COMMAND
  blockheads              the blockheads you can steer
  status                  where a blockhead is and whether it is busy
  look [--radius N]       a map of the tiles around a blockhead
  inventory               what a blockhead carries
  go X Y [--wait [S]]     walk to a tile
  ride X Y                board the boat, hand car or train car at a tile
  steer DIR [SECONDS]     lean the ride left, right, up or down for some seconds (default 3), stop, or get off (off)
  view X Y                turn the camera to a far tile so the game loads what stands there (a portal to teleport to)
  act X Y [--wait [S]]    do what a tap on that tile does with the held item (dig, chop, pick, place, open a chest)
  remove X Y [--wait [S]] take up what stands on that tile (a chest, a bench, a bed, a fire), as the game's Remove button does
  attack X Y [--wait [S]] go after the animal at or near that tile with the held item and strike it once
  select SLOT [INSIDE]    hold the item of an inventory slot, or of a place inside the basket in that slot
  use                     use the held item on the blockhead itself (eat the held food, put on held clothing)
  stop                    drop everything the blockhead was told to do
  sleep                   lie down and sleep where the blockhead stands (it wakes up rested)
  wake                    wake a sleeping blockhead
  follow                  keep the game's camera on the blockhead (with --blockhead: play that one from now on)
  resume                  leave the game's pause menu
  close                   close the panels the game has open on the screen
  recipes X Y             what the workbench (or portal) at that tile makes, and what each item needs
  craft X Y ITEM [COUNT]  make an item of that list at the workbench (the blockhead walks there first)
  fuel X Y ITEM [COUNT]   feed the furnace, kiln or other burner next to the blockhead: ITEM is a number of the
                          burns list that recipes prints under fuel
  chest [X Y]             what is in the chest at that tile, or in the chest the blockhead has open
  put SLOT [COUNT] [--inside PLACE]
                          move items of an inventory slot (or of a place in its basket) into the open chest
  take SLOT [COUNT]       move items of a slot of the open chest into the inventory
  drop SLOT [COUNT] [--inside PLACE]
                          drop items of an inventory slot (or of a place in its basket) on the ground
  do ACTION [WORDS...]    the rarer things a player does in panels and popups (do help lists them)
  wait [--wait S]         wait until the blockhead has nothing left to do
  mcp                     serve these commands as MCP tools on stdin/stdout
The game must run with \"AI control\" switched on (bhpc-run --agent).";

enum Request {
    Mcp,
    Game(Value),
}

/// A parsed `bhpc-run agent` command line.
pub struct Cli {
    port: u16,
    request: Request,
}

struct Words<'a> {
    left: std::slice::Iter<'a, String>,
}

impl Words<'_> {
    fn number<T: std::str::FromStr>(&mut self, what: &str) -> Result<T, String> {
        self.left.next().and_then(|v| v.parse().ok()).ok_or(format!("{what} needs a whole number"))
    }

    fn optional<T: std::str::FromStr>(&mut self, what: &str) -> Result<Option<T>, String> {
        if self.left.as_slice().is_empty() {
            return Ok(None);
        }
        self.number(what).map(Some)
    }

    fn seconds(&mut self) -> u64 {
        match self.left.as_slice().first().and_then(|v| v.parse().ok()) {
            Some(seconds) => {
                self.left.next();
                seconds
            }
            None => 60,
        }
    }
}

impl Cli {
    pub fn parse(args: &[String]) -> Result<Cli, String> {
        let mut words = Words { left: args.iter() };
        let mut port = DEFAULT_PORT;
        let mut request = json!({});
        let mut plain = Vec::new();
        while let Some(word) = words.left.next() {
            match word.as_str() {
                "--port" => port = words.number("--port")?,
                "--radius" => request["radius"] = json!(words.number::<u32>("--radius")?),
                "--inside" => request["inside"] = json!(words.number::<u32>("--inside")?),
                "--wait" => request["wait_seconds"] = json!(words.seconds()),
                "--blockhead" | "-b" => {
                    request["blockhead"] = json!(words.left.next().ok_or("--blockhead needs a name")?)
                }
                option if option.starts_with("--") => return Err(format!("unknown option {option}")),
                _ => plain.push(word.clone()),
            }
        }
        let mut plain = Words { left: plain.iter() };
        let verb = plain.left.next().ok_or("no command given")?;
        request["cmd"] = json!(verb);
        match verb.as_str() {
            "steer" => {
                let direction =
                    plain.left.next().ok_or("steer needs a direction: left, right, up, down, stop or off")?;
                request["direction"] = json!(direction);
                if let Some(seconds) = plain.optional::<u32>("SECONDS")? {
                    request["seconds"] = json!(seconds);
                }
            }
            "go" | "view" | "ride" | "act" | "remove" | "attack" | "recipes" | "craft" | "fuel" => {
                request["x"] = json!(plain.number::<i32>("X")?);
                request["y"] = json!(plain.number::<i32>("Y")?);
            }
            "chest" => {
                if let Some(x) = plain.optional::<i32>("X")? {
                    request["x"] = json!(x);
                    request["y"] = json!(plain.number::<i32>("Y")?);
                }
            }
            "select" => {
                request["slot"] = json!(plain.number::<u32>("SLOT")?);
                if let Some(place) = plain.optional::<u32>("INSIDE")? {
                    request["inside"] = json!(place);
                }
            }
            "put" | "take" | "drop" => request["slot"] = json!(plain.number::<u32>("SLOT")?),
            "do" => {
                request["action"] = json!(plain.left.next().ok_or("do needs an action (do help lists them)")?);
                request["args"] = json!(plain.left.by_ref().cloned().collect::<Vec<String>>());
            }
            _ => {}
        }
        if ["craft", "fuel"].contains(&verb.as_str()) {
            request["item"] = json!(plain.number::<u32>("ITEM")?);
        }
        if ["craft", "fuel", "put", "take", "drop"].contains(&verb.as_str()) {
            if let Some(count) = plain.optional::<u32>("COUNT")? {
                request["count"] = json!(count);
            }
        }
        if let Some(extra) = plain.left.next() {
            return Err(format!("unexpected \"{extra}\""));
        }
        let request = match verb.as_str() {
            "mcp" => Request::Mcp,
            "wait" => Request::Game(request),
            _ => Command::from_json(&request).map(|_| Request::Game(request))?,
        };
        Ok(Cli { port, request })
    }

    /// Runs the command line: exit code 0, 1 (the game refused or is not there) or 2 (bad usage).
    pub fn run(args: &[String], input: &mut dyn BufRead, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
        let cli = match Cli::parse(args) {
            Ok(cli) => cli,
            Err(e) => {
                let _ = writeln!(err, "bhpc-run agent: {e}\n{USAGE}");
                return 2;
            }
        };
        let request = match cli.request {
            Request::Game(request) => request,
            Request::Mcp => {
                McpServer::new(cli.port).serve(input, out);
                return 0;
            }
        };
        match Session::open(cli.port).and_then(|mut session| session.perform(&request)) {
            Ok(text) => {
                let _ = write!(out, "{text}");
                0
            }
            Err(e) => {
                let _ = writeln!(err, "bhpc-run agent: {e}");
                1
            }
        }
    }
}
