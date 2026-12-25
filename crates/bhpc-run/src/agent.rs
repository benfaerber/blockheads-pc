//! Agent control in the play build: runs the commands of [`crate::agentctl`] in the game.
//!
//! Everything here happens on the game's main thread, from the frame hook, which is where the game's own taps
//! queue their actions. A command ends in the methods a tap ends in: `-[Blockhead queueActionWithGoalPos:...]` with
//! the interaction `-[Blockhead currentInteractionTypeForTile:...]` chose, so a steered blockhead walks, digs and
//! picks up by the game's own rules (path finding, tools, protection).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bhpc_cpu::Cpu;
use serde_json::{json, Map, Value};

use crate::agentctl::{Command, Server};
use crate::modglue::Objc;
use crate::objchook::{ObjcHooks, Runtime, Target};

const WORLD_UPDATE: &str = "-[World update:accurateDT:pinchScale:dragInProgress:]";
const WORLD_DEALLOC: &str = "-[World dealloc]";
const QUEUE: &str = "queueActionWithGoalPos:goalInteraction:pathType:interactionObjectID:craftableItemObject:\
craftCountOrExtraData:disableCancelCheck:isAI:";
const INTERACTION: &str =
    "currentInteractionTypeForTile:atPos:pickupRejectedDueToInventoryFull:includeActions:faceIndex:allowProtectedActions:";
/// How long a command waits for a frame of the game.
const PATIENCE: Duration = Duration::from_secs(5);
const LEGEND: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
/// `sizeof(Tile)`, the byte of a tile that says what the block holds, and the block type of an empty tile.
const TILE_SIZE: u32 = 64;
const IDLE_RESET_FRAMES: u32 = 120;
const TILE_CONTENTS: usize = 3;
const TILE_AIR: u8 = 2;
/// The interactions seen so far: a plain walk, removing a block or what a tile holds, placing the held block.
const MOVE: u32 = 0;
const DIG: u32 = 1;
const PLACE: u32 = 3;

/// The game's functions and instance variables the commands need.
struct Game {
    tile_loaded: u32,
    item_from_tile: u32,
    pos: u32,
    dynamic_world: u32,
    is_net: u32,
    tile_is_solid: u32,
    item_name: Option<u32>,
    class_name: Option<u32>,
}

impl Game {
    fn resolve(export: &dyn Fn(&str) -> Option<u32>, app_base: Option<u32>) -> Result<Game, String> {
        let need = |name: &str| export(name).ok_or(format!("the game has no {name}"));
        Ok(Game {
            tile_loaded: need("_Z25tileAtWorldPositionLoadediiP5World")?,
            item_from_tile: need("_Z28itemTypeFromTileIsForegorundP4Tile7intpairaP5World")?,
            pos: need("OBJC_IVAR_$_DynamicObject.pos")?,
            dynamic_world: need("OBJC_IVAR_$_World.dynamicWorld")?,
            is_net: need("OBJC_IVAR_$_DynamicObject.isNet")?,
            tile_is_solid: need("_Z11tileIsSolidP4Tile")?,
            item_name: app_base.map(|base| base + crate::items::NAME_FUNCS[0]),
            class_name: export("NSStringFromClass"),
        })
    }
}

/// The open world during one frame.
struct Scene<'a> {
    game: &'a Game,
    objc: &'a Objc,
    c: &'a mut Cpu,
    world: u32,
}

impl Scene<'_> {
    fn word(&mut self, at: u32) -> u32 {
        self.c.mem().read_u32(at).unwrap_or(0)
    }

    fn ivar(&mut self, object: u32, export: u32) -> u32 {
        object + self.word(export)
    }

    fn flag(&mut self, object: u32, selector: &str) -> bool {
        self.objc.send(self.c, object, selector, &[]) & 0xff != 0
    }

    fn float(&mut self, object: u32, selector: &str) -> f64 {
        let bits = self.objc.send(self.c, object, selector, &[]);
        (f64::from(f32::from_bits(bits)) * 100.0).round() / 100.0
    }

    fn array(&mut self, array: u32) -> Vec<u32> {
        let count = self.objc.send(self.c, array, "count", &[]).min(4096);
        (0..count).map(|i| self.objc.send(self.c, array, "objectAtIndex:", &[i])).collect()
    }

    fn dynamic_world(&mut self) -> u32 {
        let at = self.ivar(self.world, self.game.dynamic_world);
        self.word(at)
    }

    fn blockheads(&mut self) -> Vec<u32> {
        let dynamic_world = self.dynamic_world();
        let all = self.objc.send(self.c, dynamic_world, "allBlockheadsIncludingNet", &[]);
        let all = self.array(all);
        let mut local = Vec::new();
        for blockhead in all {
            let is_net = self.ivar(blockhead, self.game.is_net);
            if self.c.mem().read_u8(is_net).unwrap_or(1) == 0 {
                local.push(blockhead);
            }
        }
        local
    }

    fn name(&mut self, blockhead: u32) -> String {
        let name = self.objc.send(self.c, blockhead, "name", &[]);
        self.objc.string(self.c, name)
    }

    fn pos(&mut self, blockhead: u32) -> (i32, i32) {
        let at = self.ivar(blockhead, self.game.pos);
        (self.word(at) as i32, self.word(at + 4) as i32)
    }

    fn find(&mut self, who: Option<&str>) -> Result<u32, String> {
        let all = self.blockheads();
        let names: Vec<String> = all.iter().map(|b| self.name(*b)).collect();
        let found = match who {
            Some(who) => names.iter().position(|n| n.eq_ignore_ascii_case(who)),
            None => {
                let dynamic_world = self.dynamic_world();
                let active = self.objc.send(self.c, dynamic_world, "activeBlockhead", &[]);
                all.iter().position(|b| *b == active).or((all.len() == 1).then_some(0))
            }
        };
        found.map(|i| all[i]).ok_or(format!(
            "no blockhead {}; the blockheads here: {}",
            who.map_or("is selected".to_string(), |w| format!("is called {w}")),
            if names.is_empty() { "none".to_string() } else { names.join(", ") }
        ))
    }

    fn item_name(&mut self, item: u32) -> Option<String> {
        let known = self.game.item_name.filter(|f| [self.word(*f), self.word(*f + 4)] == crate::items::NAME_PROLOGUE);
        let name = known.filter(|_| item != 0).and_then(|f| self.c.call(f, &[item]).ok()).map_or(0, |r| r.r0);
        Some(self.objc.string(self.c, name).to_lowercase()).filter(|text| !text.is_empty())
    }

    fn status(&mut self, blockhead: u32) -> Value {
        let (x, y) = self.pos(blockhead);
        let actions = self.objc.send(self.c, blockhead, "actionCount", &[]);
        let busy = self.flag(blockhead, "interacting") || self.flag(blockhead, "moving");
        let held = self.objc.send(self.c, blockhead, "heldItemType", &[]);
        let dynamic_world = self.dynamic_world();
        json!({
            "name": self.name(blockhead),
            "x": x,
            "y": y,
            "idle": actions == 0 && !busy,
            "queued_actions": actions,
            "asleep": self.flag(blockhead, "asleep"),
            "game_paused": self.flag(blockhead, "paused"),
            "holding": self.item_name(held).unwrap_or("nothing".to_string()),
            "selected_slot": self.objc.send(self.c, blockhead, "selectedToolIndex", &[]),
            "health": self.float(blockhead, "health"),
            "fullness": self.float(blockhead, "fullness"),
            "energy": self.float(blockhead, "energy"),
            "happiness": self.float(blockhead, "happiness"),
            "being_played": self.objc.send(self.c, dynamic_world, "activeBlockhead", &[]) == blockhead,
        })
    }

    fn tile(&mut self, x: i32, y: i32) -> u32 {
        self.c.call(self.game.tile_loaded, &[x as u32, y as u32, self.world]).map_or(0, |r| r.r0)
    }

    fn tile_item(&mut self, tile: u32, x: i32, y: i32) -> Option<String> {
        let args = [tile, x as u32, y as u32, 0, self.world];
        let item = self.c.call(self.game.item_from_tile, &args).map_or(0, |r| r.r0);
        self.item_name(item)
    }

    /// What a tile is, in words: the block, what it holds (ore, a tree, a plant) and whether it can be walked through.
    fn describe(&mut self, tile: u32, x: i32, y: i32) -> String {
        let bytes = self.c.mem().read_bytes(tile, TILE_SIZE).unwrap_or_default();
        let (kind, contents) = (bytes.first().copied().unwrap_or(0), bytes.get(TILE_CONTENTS).copied().unwrap_or(0));
        let solid = self.c.call(self.game.tile_is_solid, &[tile]).is_ok_and(|r| r.r0 & 0xff != 0);
        let held =
            Some(contents).filter(|c| *c != 0).map(|c| self.tile_item(tile, x, y).unwrap_or(format!("contents {c}")));
        let block = self.with_scratch(TILE_SIZE, |scene, copy| {
            let mut plain = bytes.clone();
            plain.iter_mut().skip(TILE_CONTENTS).take(1).for_each(|b| *b = 0);
            let _ = scene.c.mem().write_bytes(copy, &plain);
            scene.tile_item(copy, x, y)
        });
        let block = block.unwrap_or(if kind == TILE_AIR { "air".to_string() } else { format!("tile {kind}") });
        match (solid, held) {
            (true, Some(held)) => format!("{block} with {held}"),
            (true, None) => block,
            (false, Some(held)) => format!("{held} (not solid)"),
            (false, None) if kind == TILE_AIR => block,
            (false, None) => format!("{block} (not solid)"),
        }
    }

    fn objects(&mut self, x: i32, y: i32, radius: i32) -> Vec<Value> {
        let dynamic_world = self.dynamic_world();
        let mut found = Vec::new();
        for ty in (y - radius..=y + radius).rev() {
            for tx in x - radius..=x + radius {
                let object = self.objc.send(self.c, dynamic_world, "interactionObjectAtPos:", &[tx as u32, ty as u32]);
                if object != 0 {
                    let class = self.objc.send(self.c, object, "class", &[]);
                    let name = self.game.class_name.and_then(|f| self.c.call(f, &[class]).ok()).map_or(0, |r| r.r0);
                    found.push(json!({ "x": tx, "y": ty, "kind": self.objc.string(self.c, name) }));
                }
            }
        }
        found
    }

    fn look(&mut self, blockhead: u32, radius: i32) -> Value {
        let (x, y) = self.pos(blockhead);
        let mut legend = Map::new();
        let mut kinds: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        for ty in (y - radius..=y + radius).rev() {
            let mut row = String::new();
            for tx in x - radius..=x + radius {
                let tile = self.tile(tx, ty);
                let what = if tile == 0 { "not loaded".to_string() } else { self.describe(tile, tx, ty) };
                let mark = match what.as_str() {
                    _ if (tx, ty) == (x, y) => '@',
                    "air" => '.',
                    "not loaded" => '?',
                    _ => {
                        let known = kinds.iter().position(|k| *k == what);
                        let index = known.unwrap_or_else(|| {
                            kinds.push(what.clone());
                            kinds.len() - 1
                        });
                        LEGEND.chars().nth(index).unwrap_or('#')
                    }
                };
                let meaning = match mark {
                    '@' => format!("{} (standing in: {what})", self.name(blockhead)),
                    '#' => "something else".to_string(),
                    _ => what,
                };
                legend.insert(mark.to_string(), json!(meaning));
                row.push(mark);
            }
            rows.push(row);
        }
        json!({
            "name": self.name(blockhead),
            "x": x,
            "y": y,
            "left": x - radius,
            "top": y + radius,
            "rows": rows,
            "legend": legend,
            "objects": self.objects(x, y, radius),
        })
    }

    fn inventory(&mut self, blockhead: u32) -> Value {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let mut filled = Vec::new();
        for (slot, stack) in self.array(slots).into_iter().enumerate() {
            let items = self.array(stack);
            if let Some(first) = items.first() {
                let item = self.objc.send(self.c, *first, "itemType", &[]);
                let name = self.item_name(item).unwrap_or(format!("item {item}"));
                filled.push(json!({ "slot": slot, "item": name, "item_id": item, "count": items.len() }));
            }
        }
        json!({ "name": self.name(blockhead), "selected_slot": self.objc.send(self.c, blockhead, "selectedToolIndex", &[]), "slots": filled })
    }

    fn with_scratch<T>(&mut self, len: u32, f: impl FnOnce(&mut Self, u32) -> T) -> T {
        let sp = self.c.sp();
        let at = (sp - len - 16) & !7;
        let _ = self.c.mem().write_bytes(at, &vec![0; len as usize]);
        self.c.set_sp(at);
        let result = f(self, at);
        self.c.set_sp(sp);
        result
    }

    fn loaded_tile(&mut self, x: i32, y: i32) -> Result<u32, String> {
        Some(self.tile(x, y))
            .filter(|t| *t != 0)
            .ok_or(format!("the tile at x={x} y={y} is not loaded (too far away?)"))
    }

    fn queue(&mut self, blockhead: u32, x: i32, y: i32, interaction: u32) -> Result<Value, String> {
        let args = [x as u32, y as u32, interaction, 0, 0, 0, 0, 0, 0, 0];
        if self.objc.send(self.c, blockhead, QUEUE, &args) & 0xff == 0 {
            return Err(format!("the game refused: nothing to do at x={x} y={y}, or the blockhead cannot reach it"));
        }
        let action = match interaction {
            MOVE => "walk".to_string(),
            DIG => "dig or harvest".to_string(),
            PLACE => "place the held block".to_string(),
            other => format!("interaction {other}"),
        };
        let waiting = self.objc.send(self.c, blockhead, "actionCount", &[]);
        Ok(json!({ "queued": true, "action": action, "queued_actions": waiting }))
    }

    fn go(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        self.loaded_tile(x, y)?;
        self.queue(blockhead, x, y, MOVE)
    }

    fn act(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        let tile = self.loaded_tile(x, y)?;
        let (interaction, full) = self.with_scratch(4, |scene, out| {
            let chosen = scene.objc.send(scene.c, blockhead, INTERACTION, &[tile, x as u32, y as u32, out, 1, 0, 1]);
            (chosen, scene.c.mem().read_u8(out).unwrap_or(0) != 0)
        });
        if full {
            return Err("the blockhead's inventory is full".to_string());
        }
        if interaction == MOVE {
            return Err(format!("there is nothing to do at x={x} y={y} with the held item (use go to walk there)"));
        }
        self.queue(blockhead, x, y, interaction)
    }

    /// Uses the held item on the blockhead itself. The game's answer does not say whether it did, the inventory does.
    fn use_held(&mut self, blockhead: u32) -> Result<Value, String> {
        let held = self.objc.send(self.c, blockhead, "heldItemType", &[]);
        let before = self.objc.send(self.c, blockhead, "countOfInventoryItemsOfType:includeActions:", &[held, 0]);
        self.objc.send(self.c, blockhead, "useCurrentItemIfPossible", &[]);
        let after = self.objc.send(self.c, blockhead, "countOfInventoryItemsOfType:includeActions:", &[held, 0]);
        if after >= before {
            return Err("nothing happened: the held item cannot be used on the blockhead itself right now".to_string());
        }
        Ok(json!({ "used": self.item_name(held).unwrap_or(format!("item {held}")), "left": after }))
    }

    fn sleep(&mut self, blockhead: u32) -> Result<Value, String> {
        if !self.flag(blockhead, "asleep") {
            if !self.flag(blockhead, "canSleepOnSpot") {
                let name = self.name(blockhead);
                let energy = self.float(blockhead, "energy");
                return Err(format!(
                    "{name} cannot sleep now (energy {energy}): a blockhead sleeps when it is tired and stands on the ground"
                ));
            }
            self.objc.send(self.c, blockhead, "sleepOnSpotIfPossible", &[]);
        }
        Ok(self.status(blockhead))
    }

    fn run(&mut self, command: &Command) -> Result<Value, String> {
        if let Command::Blockheads = command {
            let all = self.blockheads();
            return Ok(json!({ "blockheads": all.into_iter().map(|b| self.status(b)).collect::<Vec<_>>() }));
        }
        let blockhead = self.find(command.who())?;
        match command {
            Command::Blockheads | Command::Status { .. } => Ok(self.status(blockhead)),
            Command::Look { radius, .. } => Ok(self.look(blockhead, *radius as i32)),
            Command::Inventory { .. } => Ok(self.inventory(blockhead)),
            Command::Go { x, y, .. } => self.go(blockhead, *x, *y),
            Command::Act { x, y, .. } => self.act(blockhead, *x, *y),
            Command::Select { slot, .. } => {
                self.objc.send(self.c, blockhead, "setSelectedToolIndex:", &[*slot]);
                Ok(self.status(blockhead))
            }
            Command::Use { .. } => self.use_held(blockhead),
            Command::Stop { .. } => {
                self.objc.send(self.c, blockhead, "stopAllActions", &[]);
                Ok(self.status(blockhead))
            }
            Command::Sleep { .. } => self.sleep(blockhead),
            Command::Wake { .. } => {
                self.objc.send(self.c, blockhead, "wakeUp", &[]);
                Ok(self.status(blockhead))
            }
            Command::Follow { .. } => {
                self.objc.send(self.c, self.world, "setFollowingBlockhead:", &[1]);
                Ok(self.status(blockhead))
            }
            Command::Resume { .. } => {
                if self.flag(blockhead, "paused") {
                    self.objc.send(self.c, self.world, "pauseResumeButtonTapped", &[]);
                }
                Ok(self.status(blockhead))
            }
        }
    }
}

/// The game's side of the agent control channel.
pub(crate) struct Agent {
    rt: Runtime,
    objc: Arc<Objc>,
    hooks: Arc<ObjcHooks>,
    world: Arc<AtomicU32>,
    game: Game,
    server: Server,
    waiting: AtomicBool,
    frames: AtomicU32,
}

impl Agent {
    /// Starts listening on `port`. `export` finds a symbol in the game's libraries; `app_base` is where
    /// `libApplication.so` was loaded.
    pub(crate) fn start(
        port: u16,
        export: &dyn Fn(&str) -> Option<u32>,
        app_base: Option<u32>,
    ) -> Result<Agent, String> {
        let rt = Runtime::resolve(export)?;
        let game = Game::resolve(export, app_base)?;
        let server = Server::start(port, PATIENCE).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
        let agent = Agent {
            rt,
            objc: Arc::new(Objc::new(rt)),
            hooks: Arc::new(ObjcHooks::new()),
            world: Arc::new(AtomicU32::new(0)),
            game,
            server,
            waiting: AtomicBool::new(true),
            frames: AtomicU32::new(0),
        };
        let target = |s: &str| Target::parse(s).expect("valid target");
        let world = agent.world.clone();
        agent.hooks.hook(target(WORLD_UPDATE), None, move |inv| world.store(inv.receiver(), Ordering::Relaxed));
        let world = agent.world.clone();
        agent.hooks.hook(target(WORLD_DEALLOC), None, move |inv| {
            let _ = world.compare_exchange(inv.receiver(), 0, Ordering::Relaxed, Ordering::Relaxed);
        });
        eprintln!("[agent] listening on 127.0.0.1:{}", agent.server.port());
        Ok(agent)
    }

    pub(crate) fn install(&self, c: &mut Cpu) {
        for (name, why) in self.hooks.install(c, &self.rt).failed {
            eprintln!("[agent] cannot hook {name}: {why}");
        }
        self.waiting.store(self.hooks.waiting() > 0, Ordering::Relaxed);
    }

    /// Runs the commands that arrived since the last frame.
    pub(crate) fn frame(&self, c: &mut Cpu) {
        if self.waiting.load(Ordering::Relaxed) {
            self.install(c);
        }
        let world = self.world.load(Ordering::Relaxed);
        // The game pauses itself after a while without touches; an agent's commands are not touches.
        if world != 0 && self.frames.fetch_add(1, Ordering::Relaxed) % IDLE_RESET_FRAMES == 0 {
            self.objc.send(c, world, "resetPauseIdleTimer", &[]);
        }
        self.server.inbox().serve(|command| {
            if world == 0 {
                return Err("no world is open in the game".to_string());
            }
            Scene { game: &self.game, objc: &self.objc, c: &mut *c, world }.run(command)
        });
    }
}
