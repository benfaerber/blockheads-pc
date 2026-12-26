//! Agent control in the play build: runs the commands of [`crate::agentctl`] in the game.
//!
//! Everything here happens on the game's main thread, from the frame hook, which is where the game's own taps
//! queue their actions. A command ends in the methods a tap ends in: `-[Blockhead queueActionWithGoalPos:...]` with
//! the interaction `-[Blockhead currentInteractionTypeForTile:...]` chose, so a steered blockhead walks, digs and
//! picks up by the game's own rules (path finding, tools, protection).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bhpc_cpu::Cpu;
use bhpc_jni::{TouchPhase, Vm};
use serde_json::{json, Map, Value};

use crate::agentctl::{Command, Lean, Server};
use crate::modglue::Objc;
use crate::objchook::{ObjcHooks, Runtime, Target};
use crate::picture::Picture;

const WORLD_UPDATE: &str = "-[World update:accurateDT:pinchScale:dragInProgress:]";
const WORLD_DEALLOC: &str = "-[World dealloc]";
const QUEUE: &str = "queueActionWithGoalPos:goalInteraction:pathType:interactionObjectID:craftableItemObject:\
craftCountOrExtraData:disableCancelCheck:isAI:";
/// What `do` knows, each with the words it takes.
const EXTRAS: [&str; 14] = [
    "help: this list",
    "popup: the alert the game shows over everything, with its title, message and buttons",
    "press CAPTION: press the button of that alert (or of another panel drawn like it) that shows this caption",
    "meditate: sit down and meditate; status tells meditating",
    "hurry: finish at once for time crystals, as the Complete button of the progress panel does: the blockhead's \
     craft, or its sleep when it is asleep (it wakes rested)",
    "move FROM TO [COUNT]: move carried items to another slot; FROM and TO are a slot number, or SLOT.PLACE for a \
     place inside the basket in that slot (move 6 3.1 puts slot 6 into place 1 of the basket in slot 3)",
    "jetfuel: put carried fuel into the jet pack the blockhead wears; status tells jetpack",
    "freeflight: the jet pack's free flight button",
    "name X Y NAME: give the tame animal at that tile a name",
    "write X Y TEXT: write the text of the sign at that tile, or the name of the train station there. The game \
     asks for a new sign's text at a prompt these tools do not see, and the blockhead that put it down stays busy \
     with that: write the text, then stop",
    "paint X Y ITEM ROWS...: make a painting at the easel at that tile, of a picture drawn here. ITEM is the \
     painting's number in the easel's recipes; each row is a word of colour letters, top row first, all the same \
     length, 96 at most (rows may also come in one word with / between them). The picture is stretched over the \
     painting, so keep its shape: square, 4 wide to 3 high for a landscape, 3 to 4 for a portrait (16 by 12 letters, \
     say). A small painting covers one tile and holds 32 pixels a side, a medium one 64, a large one 96. The \
     blockhead must carry what the recipe needs, a pigment of any colour among it. Letters: w white, k black, 1 light grey, 2 grey, 3 dark grey, r red, R dark red, o orange, y yellow, \
     Y gold, g green, G dark green, l lime, c cyan, t teal, b blue, B dark blue, s sky blue, p purple, P dark \
     purple, m magenta, i pink, n brown, N dark brown, a sand, f skin",
    "trade: at a trade portal (act on it first and wait until the blockhead stands there): what it deals in, with \
     prices in copper coins, and the coins carried",
    "trade buy | trade sell: turn the panel to that side and list it. trade buy ITEM [stack] [TIMES] and trade sell \
     ITEM [TIMES] press that item's button (trade buy oil 3; stack takes the row's stack button). The first deal is \
     made at once, the rest one at a time over the next seconds, 100 a command at most: status tells trading until \
     they are done, and no other buy or sell is taken until then. trade stop ends the run",
    "trade upgrade: raise the trade portal's level, which makes it deal in more; the answer names what is missing",
];
const GOOD_OR_BAD: &str = "goodOrBadInteractionForAction:";
const NEW_ACTION: &str = "initWithGoalPos:goalInteraction:pathType:interactionItem:itemIndex:itemSubIndex:\
interactionObjectID:craftableItemObject:craftCountOrExtraData:isAI:inventoryChange:";
const INTERACTION: &str =
    "currentInteractionTypeForTile:atPos:pickupRejectedDueToInventoryFull:includeActions:faceIndex:allowProtectedActions:";
/// How long a command waits for a frame of the game.
const PATIENCE: Duration = Duration::from_secs(5);
const LEGEND: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
/// `sizeof(Tile)`, the byte of a tile that says what the block holds, and the block type of an empty tile.
const TILE_SIZE: u32 = 64;
const IDLE_RESET_FRAMES: u32 = 120;
const TILE_CONTENTS: usize = 3;
/// The byte of a tile that says which block its back wall is made of (0 or air: none).
const TILE_BACK_WALL: usize = 1;
const WALLED_AIR: char = ',';
const DOOR: u32 = 20;
const RAIL: u32 = 40;
/// The most deals one command starts, how many frames lie between two of them at least, and how long one may take
/// to settle before the run is given up.
const DEALS_A_COMMAND: u32 = 100;
const DEAL_GAP_FRAMES: u32 = 6;
const DEAL_PATIENCE_FRAMES: u32 = 300;
const TRADE_PORTAL: u32 = 50;
/// The item a recipe names for "any pigment", and the pigments there are (`itemTypeIsPigment`).
const ANY_PIGMENT: u32 = 106;
const PIGMENTS: [u32; 8] = [56, 57, 99, 100, 101, 109, 110, 119];
const MACRO_TILES: u32 = 32;
const TILE_FITTING: usize = 0xc;
const FITTED_DOOR: u8 = 70;
const FITTED_TRAPDOOR: u8 = 75;
const TILE_AIR: u8 = 2;
const TILE_WATER: u8 = 3;
const TILE_SNOW: u8 = 5;
const TILE_PORTAL_BASE: u8 = 25;
const TILE_AMETHYST_PORTAL_BASE: u8 = 33;

/// The name of a block the game has no item for, so that the map does not show a bare number.
fn itemless_tile(kind: u8) -> Option<&'static str> {
    match kind {
        TILE_AIR => Some("air"),
        TILE_WATER => Some("water"),
        TILE_SNOW => Some("snow"),
        TILE_PORTAL_BASE | TILE_AMETHYST_PORTAL_BASE => Some("portal base"),
        _ => None,
    }
}
/// The pixels of the picture each kind of painting holds: the game scales a photo to these
/// (`-[CraftUI imagePickerFinishedWithImage:]`) and keeps it as a PNG.
fn painting_pixels(item: u32) -> Option<(u32, u32)> {
    match item {
        212 => Some((96, 96)),
        213 => Some((96, 72)),
        214 => Some((72, 96)),
        215 => Some((64, 64)),
        216 => Some((64, 48)),
        217 => Some((48, 64)),
        218 => Some((32, 32)),
        219 => Some((32, 24)),
        220 => Some((24, 32)),
        _ => None,
    }
}

/// How the game shapes a rail (`currentConfiguration`): it makes one a slope when the next tile along is solid or the
/// next rail lies one higher, and a foot when a level rail leads up to it from the other side.
fn rail_words(shape: u32) -> &'static str {
    match shape {
        2 => "rail sloping up to the west",
        5 => "rail sloping up to the east",
        4 => "rail at the foot of a slope up to the west",
        7 => "rail at the foot of a slope up to the east",
        _ => "rail",
    }
}

/// The rails of a view as tracks, each from its west end to its east end: rails in neighbouring columns join when
/// they lie level or one apart in height, so a line that shows as two tracks has a gap between them.
fn tracks(mut rails: Vec<(i32, i32)>) -> Vec<Value> {
    rails.sort_unstable();
    let mut runs: Vec<Vec<(i32, i32)>> = Vec::new();
    for rail in rails {
        let joins = |run: &&mut Vec<(i32, i32)>| {
            run.last().is_some_and(|end| rail.0 - end.0 == 1 && (rail.1 - end.1).abs() <= 1)
        };
        match runs.iter_mut().find(joins) {
            Some(run) => run.push(rail),
            None => runs.push(vec![rail]),
        }
    }
    let end = |rail: &(i32, i32)| json!({ "x": rail.0, "y": rail.1 });
    runs.iter()
        .map(|run| json!({ "west_end": end(&run[0]), "east_end": end(&run[run.len() - 1]), "rails": run.len() }))
        .collect()
}

/// What an interaction does, in the words the answers use.
fn interaction_words(interaction: u32) -> String {
    match interaction {
        MOVE => "walk".to_string(),
        DIG => "dig or harvest".to_string(),
        PLACE => "place the held block".to_string(),
        PUT_DOWN => "put the held item down".to_string(),
        USE_OBJECT => "open or use what stands there".to_string(),
        other => format!("interaction {other}"),
    }
}

/// The game's highlight in a word: green for the right tool, red for a wrong one, and neither when the held thing is
/// no tool at all, which is when the blockhead works with its hand (the hand print over its head).
fn tool_word(verdict: i32) -> &'static str {
    match verdict {
        1.. => "right",
        0 => "hand",
        _ => "wrong",
    }
}

/// The interactions seen so far: a plain walk, removing a block or what a tile holds, placing the held block.
const MOVE: u32 = 0;
const DIG: u32 = 1;
const PLACE: u32 = 3;
const PUT_DOWN: u32 = 2;
const USE_OBJECT: u32 = 5;
/// The game's object types for what stands in a tile that the tile's own block says nothing about, with the word for
/// the ones no item names.
const PLACED: [(u32, &str); 17] = [
    (16, "fire"),
    (17, "torch"),
    (19, "ladder"),
    (20, "door"),
    (30, "egg"),
    (31, "window"),
    (38, "wire"),
    (RAIL, "rail"),
    (48, "trading post"),
    (49, "train station"),
    (50, "trade portal"),
    (52, "painting"),
    (53, "column"),
    (54, "stairs"),
    (55, "elevator motor"),
    (56, "elevator shaft"),
    (64, "mirror"),
];
/// The object types of trees (the first eleven) and plants, each found at the tile it grows from.
const TREES: usize = 11;
const GROWING: [(u32, &str); 21] = [
    (1, "apple tree"),
    (2, "maple tree"),
    (3, "mango tree"),
    (4, "pine tree"),
    (5, "cactus"),
    (6, "coconut palm"),
    (7, "orange tree"),
    (8, "cherry tree"),
    (9, "coffee tree"),
    (37, "lime tree"),
    (57, "gem tree"),
    (10, "flax"),
    (11, "sunflower"),
    (12, "corn"),
    (27, "carrot"),
    (33, "chilli"),
    (34, "kelp"),
    (58, "vine"),
    (59, "tulip"),
    (61, "wheat"),
    (62, "tomato"),
];
/// The workbench type of a portal, whose list has the two entries that are no craft: a new blockhead and a teleport.
const PORTAL: u32 = 1;
const NEW_BLOCKHEAD: &str = "blockhead";
const TELEPORT: &str = "teleport here";
/// What a blockhead rides, by object type. Boats and train cars move, so no tile holds them: the game finds them
/// under a tap.
const VEHICLES: [(u32, &str); 5] =
    [(32, "boat"), (41, "hand car"), (42, "steam train"), (43, "freight car"), (44, "passenger car")];
/// The interactions a tap on a boat and on a train car queue.
const BOARD_BOAT: u32 = 17;
const BOARD_CAR: u32 = 21;
/// The path type the game queues a boarding with.
const RIDE_PATH: u32 = 4;
/// How many looks in a row (one each `IDLE_RESET_FRAMES`) must find a better view before the camera moves.
const CAMERA_PATIENCE: u32 = 3;
/// The wear at which a tool or a piece of clothing breaks.
const WORN_OUT: u32 = 16384;
/// The most fuel the game's fuel panel lets a workbench hold, and how near the blockhead must be to feed it.
const FUEL_FULL: u32 = 10;
const FUEL_REACH: i32 = 2;
/// How far from the named tile `attack` still finds its animal: they do not stand still.
const ATTACK_REACH: i32 = 8;
/// The chest type of the portal chest, whose things live on the game's servers, and the game's "no slot" (-1).
const PORTAL_CHEST: u32 = 4;
const NO_SLOT: u32 = u32::MAX;

/// The game's functions and instance variables the commands need.
struct Game {
    tile_loaded: u32,
    item_from_tile: u32,
    pos: u32,
    dynamic_world: u32,
    is_net: u32,
    unique_id: u32,
    tile_is_solid: u32,
    tile_is_tree: Option<u32>,
    tile_is_trunk: Option<u32>,
    item_name: Option<u32>,
    class_name: Option<u32>,
    craftable_class: Option<u32>,
    interaction_workbench: Option<u32>,
    trade: Option<TradeFields>,
    menu_items: Option<u32>,
    tilt: Option<[u32; 2]>,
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
            unique_id: need("OBJC_IVAR_$_DynamicObject.uniqueID")?,
            tile_is_solid: need("_Z11tileIsSolidP4Tile")?,
            tile_is_tree: export("_Z10tileIsTreeP4Tile"),
            tile_is_trunk: export("_Z15tileIsTreeTrunkP4Tile"),
            item_name: app_base.map(|base| base + crate::items::NAME_FUNCS[0]),
            class_name: export("NSStringFromClass"),
            craftable_class: export("OBJC_CLASS_$_CraftableItemObject"),
            interaction_workbench: export("OBJC_IVAR_$_Blockhead.interactionWorkbench"),
            trade: TradeFields::resolve(export),
            menu_items: export("OBJC_IVAR_$_CraftUI.craftableItems"),
            tilt: export("OBJC_IVAR_$_World.moveLeftRightFraction")
                .zip(export("OBJC_IVAR_$_World.moveUpDownFraction"))
                .map(|(across, upward)| [across, upward]),
        })
    }
}

/// One thing a workbench makes: the game's `CraftableItem` (`ii[8i][8i]iiiSSi[8i]`), word by word.
struct Recipe(Vec<u32>);

impl Recipe {
    const WORDS: u32 = 31;
    /// Where the eight source items start.
    const SOURCES: usize = 2;
    const LEVELS: u32 = 6;
    const MOST: u32 = 64;

    fn makes(&self) -> (u32, u32) {
        (self.0[0], self.0[1])
    }

    fn seconds(&self) -> u32 {
        self.0[19]
    }

    fn needs(&self) -> Vec<(u32, u32)> {
        let used = (self.0[18] as usize).min(8);
        (0..used).map(|i| (self.0[2 + i], self.0[10 + i])).filter(|(item, count)| *item != 0 && *count != 0).collect()
    }
}

/// Where the trade portal's panel keeps its category tabs, its list, the list's rows and each row's two buttons.
#[derive(Clone, Copy)]
struct TradeFields {
    tab_bar: u32,
    tabs: u32,
    list: u32,
    rows: u32,
    button: u32,
    stack_button: u32,
}

impl TradeFields {
    fn resolve(export: &dyn Fn(&str) -> Option<u32>) -> Option<TradeFields> {
        Some(TradeFields {
            tab_bar: export("OBJC_IVAR_$_TradePortalUI.scrollingButtons")?,
            tabs: export("OBJC_IVAR_$_ScrollingButtonsTradePortal.itemButtons")?,
            list: export("OBJC_IVAR_$_TradePortalUI.scrollingList")?,
            rows: export("OBJC_IVAR_$_ScrollingListTradePortal.items")?,
            button: export("OBJC_IVAR_$_TradePortalItem.buySellButton")?,
            stack_button: export("OBJC_IVAR_$_TradePortalItem.buyStackButton")?,
        })
    }
}

/// What one button of the trade portal's list deals: so many of an item for so many copper coins.
struct Offer {
    kind: u32,
    item: String,
    count: u32,
    price: u32,
}

/// A row of the trade portal's list that can be dealt.
struct TradeRow {
    one: Offer,
    stack: Option<Offer>,
}

impl TradeRow {
    fn told(&self) -> Value {
        let mut told = json!({ "item": self.one.item, "count": self.one.count, "price": self.one.price });
        if let Some(stack) = &self.stack {
            told["stack"] = json!({ "count": stack.count, "price": stack.price });
        }
        told
    }
}

/// The trade portal a blockhead stands at, with the panel the game shows for it.
#[derive(Clone, Copy)]
struct TradeDesk {
    portal: u32,
    panel: u32,
    fields: TradeFields,
}

/// What a workbench is making, as its progress bar shows it: the item, how many are still to come (the one in work
/// included), how far that one is and the seconds the recipe gives for one.
struct Making {
    item: String,
    left: u32,
    done: f64,
    each: Option<u32>,
}

impl Making {
    fn seconds_in_all(&self) -> Option<u32> {
        self.each.map(|each| each * self.left.max(1))
    }

    fn seconds_left(&self) -> Option<u32> {
        self.each.map(|each| ((f64::from(self.left.max(1)) - self.done) * f64::from(each)).max(0.0).round() as u32)
    }

    fn told(&self) -> Value {
        json!({ "item": self.item, "left": self.left, "done": self.done, "seconds_left": self.seconds_left() })
    }
}

/// How far the device is leaned for a riding blockhead, and until when.
#[derive(Clone, Copy)]
struct Tilt {
    across: f32,
    upward: f32,
    until: Instant,
}

/// A run of deals at a trade portal. The game is pressed for one deal, then for the next when that one has settled,
/// as the frames go by: presses on top of a deal that had not settled crashed it.
#[derive(Clone)]
struct Dealing {
    blockhead: u32,
    kind: u32,
    item: String,
    whole: bool,
    category: u32,
    left: u32,
    deals: u32,
    before: (u32, u32),
    waited: u32,
}

impl Dealing {
    fn told(&self) -> Value {
        json!({ "item": self.item, "deals_done": self.deals, "deals_to_come": self.left })
    }
}

/// A blockhead that `sleep` put to bed. When its sleep panel goes, the game puts the blockhead's own panel on the
/// screen, as for a player who tapped the blockhead to send it to sleep; no command of an agent is the tap that
/// takes it away again, so it is hidden for a moment after the blockhead woke.
#[derive(Clone, Copy)]
struct Sleeper {
    blockhead: u32,
    frames_awake: u32,
}

impl Sleeper {
    const WATCHED_AWAKE: u32 = 120;
}

/// The open world during one frame.
struct Scene<'a> {
    game: &'a Game,
    objc: &'a Objc,
    c: &'a mut Cpu,
    world: u32,
    tilt: &'a Mutex<Option<Tilt>>,
    dealing: &'a Mutex<Option<Dealing>>,
    sleepers: &'a Mutex<Vec<Sleeper>>,
    vm: &'a Vm,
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

    /// The message the game shows at the top of the screen ("... is moving slowly because he can't see"). It is about
    /// the blockhead the player has selected.
    fn notice(&mut self) -> Option<String> {
        let text = self.objc.send(self.c, self.world, "currentTipText", &[]);
        let line = self.objc.string(self.c, text).split_whitespace().collect::<Vec<_>>().join(" ");
        Some(line).filter(|line| !line.is_empty())
    }

    fn status(&mut self, blockhead: u32) -> Value {
        let (x, y) = self.pos(blockhead);
        let actions = self.objc.send(self.c, blockhead, "actionCount", &[]);
        let busy = self.flag(blockhead, "interacting") || self.flag(blockhead, "moving");
        let held = self.objc.send(self.c, blockhead, "heldItemType", &[]);
        let dynamic_world = self.dynamic_world();
        let at_chest = self.using_chest(blockhead).is_some();
        let played = self.objc.send(self.c, dynamic_world, "activeBlockhead", &[]) == blockhead;
        let notice = Some(played).filter(|played| *played).and_then(|_| self.notice());
        let bench = self.bench_of(blockhead);
        let making = self.making(bench).map(|making| making.told());
        json!({
            "name": self.name(blockhead),
            "x": x,
            "y": y,
            "idle": at_chest || (actions == 0 && !busy),
            "chest_open": at_chest,
            "queued_actions": actions,
            "asleep": self.flag(blockhead, "asleep"),
            "crafting": self.flag(blockhead, "isCraftingAtAnyWorkbench"),
            "making": making,
            "trading": self.dealing().filter(|run| run.blockhead == blockhead).map(|run| run.told()),
            "work": self.work(blockhead),
            "meditating": self.flag(blockhead, "meditating"),
            "popup": self.popup(),
            "jetpack": self.jetpack(blockhead),
            "world_width": self.objc.send(self.c, self.world, "worldWidthMacro", &[]) * MACRO_TILES,
            "game_paused": self.flag(blockhead, "paused"),
            "holding": self.item_name(held).unwrap_or("nothing".to_string()),
            "selected_slot": self.objc.send(self.c, blockhead, "selectedToolIndex", &[]),
            "health": self.float(blockhead, "health"),
            "fullness": self.float(blockhead, "fullness"),
            "energy": self.float(blockhead, "energy"),
            "happiness": self.float(blockhead, "happiness"),
            "light": self.float(blockhead, "environmentLight"),
            "daylight": self.float(self.world, "timeOfDayFraction"),
            "environment": self.float(blockhead, "environment"),
            "environment_temperature": self.float(blockhead, "environmentTemperature"),
            "environment_exposure": self.float(blockhead, "environmentExposure"),
            "temperature": self.float(blockhead, "currentTemperature"),
            "rain": self.float(self.world, "rainFraction"),
            "time_crystals": self.crystals(),
            "drowning": self.float(blockhead, "drownFraction"),
            "notice": notice,
            "being_played": played,
            "riding": self.riding(blockhead),
        })
    }

    /// The alert the game shows over everything: a player must answer it before anything else is seen or done.
    /// The game draws some as dialogs and builds others from views; of those only the words are known, the button
    /// captions among them.
    fn popup(&self) -> Option<Value> {
        if let Some(alert) = self.vm.dialog_alert() {
            let buttons: Vec<&String> = alert.cancel.iter().chain(&alert.buttons).map(|button| &button.0).collect();
            return Some(json!({ "title": alert.title, "message": alert.message, "buttons": buttons }));
        }
        Some(self.vm.shown_texts()).filter(|texts| !texts.is_empty()).map(|texts| json!({ "texts": texts }))
    }

    /// Presses the button that shows a caption, as a click in its middle does.
    fn press(&mut self, caption: &str) -> Result<Value, String> {
        let shown = self.vm.control_screen_pos(caption);
        let (x, y) = shown.ok_or(format!("no button on the screen shows \"{caption}\" (do popup lists them)"))?;
        for phase in [TouchPhase::Begin, TouchPhase::End] {
            self.vm
                .ui_touch(self.c, phase, x, y)
                .map_err(|_| format!("the game refused the press on \"{caption}\""))?;
        }
        Ok(json!({ "pressed": caption }))
    }

    fn meditate(&mut self, blockhead: u32) -> Result<Value, String> {
        if !self.flag(blockhead, "canMeditate") {
            return Err("the blockhead cannot meditate right now: it must be awake, idle and on its feet".to_string());
        }
        self.objc.send(self.c, blockhead, "meditateIfPossible", &[]);
        Ok(json!({ "meditating": self.flag(blockhead, "meditating") }))
    }

    fn field(&mut self, object: u32, export: u32) -> u32 {
        let at = self.ivar(object, export);
        self.word(at)
    }

    fn trade_desk(&mut self, blockhead: u32) -> Result<TradeDesk, String> {
        let portal = self.objc.send(self.c, blockhead, "interactionObject", &[]);
        let class = self.objc.class(self.c, "TradePortal");
        if portal == 0 || self.objc.send(self.c, portal, "isKindOfClass:", &[class]) & 0xff == 0 {
            return Err("the blockhead is not at a trade portal: act on one and wait until it stands there".to_string());
        }
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        let panel = self.objc.send(self.c, ui, "tradePortalUI", &[]);
        if self.objc.send(self.c, panel, "tradePortal", &[]) != portal {
            return Err("the trade portal's panel is not up (it shows for the blockhead on screen): act on it again"
                .to_string());
        }
        let fields = self.game.trade.ok_or("this build of the game has no trade portal panel")?;
        Ok(TradeDesk { portal, panel, fields })
    }

    fn offer(&mut self, button: u32) -> Option<Offer> {
        let item = Some(button).filter(|button| *button != 0).map(|b| self.objc.send(self.c, b, "itemType", &[]))?;
        Some(Offer {
            kind: item,
            item: self.item_name(item).unwrap_or(format!("item {item}")),
            count: self.objc.send(self.c, button, "listedCount", &[]),
            price: self.objc.send(self.c, button, "listedPrice", &[]),
        })
    }

    /// The rows of a category tab; the list holds only the rows of the tab it shows.
    fn trade_tab(&mut self, desk: TradeDesk, category: u32) -> Vec<u32> {
        let list = self.field(desk.panel, desk.fields.list);
        self.objc.send(self.c, list, "updateCategory:", &[category]);
        let rows = self.field(list, desk.fields.rows);
        self.array(rows)
    }

    /// Every row the portal deals in, tab by tab, and how many rows it shows without a button. The last tab changes
    /// coins into other coins, which the game does by itself in a deal, so it is left out.
    fn trade_rows(&mut self, desk: TradeDesk) -> (Vec<TradeRow>, usize) {
        let tab_bar = self.field(desk.panel, desk.fields.tab_bar);
        let tabs = self.field(tab_bar, desk.fields.tabs);
        let wares = (self.array(tabs).len() as u32).saturating_sub(1);
        let (mut dealt, mut shut) = (Vec::new(), 0);
        for category in 0..wares {
            for row in self.trade_tab(desk, category) {
                let button = self.field(row, desk.fields.button);
                let stack_button = self.field(row, desk.fields.stack_button);
                match self.offer(button) {
                    Some(one) => dealt.push(TradeRow { one, stack: self.offer(stack_button) }),
                    None => shut += 1,
                }
            }
        }
        (dealt, shut)
    }

    fn trade_told(&mut self, desk: TradeDesk) -> Value {
        let (rows, shut) = self.trade_rows(desk);
        json!({
            "mode": if self.flag(desk.portal, "isSellInteraction") { "sell" } else { "buy" },
            "coins": self.objc.send(self.c, desk.portal, "currentBlockheadCash", &[]),
            "portal_level": self.objc.send(self.c, desk.portal, "level", &[]) + 1,
            "offers": rows.iter().map(TradeRow::told).collect::<Vec<_>>(),
            "not_offered": shut,
            "note": "prices and coins are in copper coins (a gold coin is 100, change comes by itself); the rows not \
                     offered need a higher portal level (trade upgrade) or an item never found in this world",
        })
    }

    /// What a deal moves at once: the buyer's coins when buying, the sold items when selling (the other half
    /// follows a moment later).
    fn trade_mark(&mut self, blockhead: u32, desk: TradeDesk, kind: u32) -> (u32, u32) {
        (self.objc.send(self.c, desk.portal, "currentBlockheadCash", &[]), self.carried(blockhead, kind))
    }

    fn dealing(&self) -> Option<Dealing> {
        self.dealing.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_dealing(&self, run: Option<Dealing>) {
        *self.dealing.lock().unwrap_or_else(PoisonError::into_inner) = run;
    }

    /// The button of an item's row on the tab the list shows now, and what it offers.
    fn shown_offer(&mut self, desk: TradeDesk, kind: u32, whole: bool) -> Option<(u32, Offer)> {
        let list = self.field(desk.panel, desk.fields.list);
        let rows = self.field(list, desk.fields.rows);
        let pressed = if whole { desk.fields.stack_button } else { desk.fields.button };
        self.array(rows).into_iter().find_map(|row| {
            let button = self.field(row, pressed);
            self.offer(button).filter(|offer| offer.kind == kind).map(|offer| (button, offer))
        })
    }

    /// The tab that lists an item by name, with the item's number; the list is left on that tab.
    fn tab_of(&mut self, desk: TradeDesk, wanted: &str) -> Option<(u32, u32)> {
        let tab_bar = self.field(desk.panel, desk.fields.tab_bar);
        let tabs = self.field(tab_bar, desk.fields.tabs);
        let wares = (self.array(tabs).len() as u32).saturating_sub(1);
        (0..wares).find_map(|category| {
            self.trade_tab(desk, category).into_iter().find_map(|row| {
                let button = self.field(row, desk.fields.button);
                self.offer(button)
                    .filter(|offer| offer.item.to_lowercase() == wanted)
                    .map(|offer| (category, offer.kind))
            })
        })
    }

    /// One press of a row's button. A sale of more than is carried is not pressed: the game does not check it.
    fn press_deal(&mut self, blockhead: u32, desk: TradeDesk, kind: u32, whole: bool) -> Result<Offer, String> {
        let missing = if whole { "that row has no stack button" } else { "the list no longer has a button for it" };
        let (button, offer) = self.shown_offer(desk, kind, whole).ok_or(missing)?;
        let before = self.trade_mark(blockhead, desk, kind);
        if self.flag(desk.portal, "isSellInteraction") && before.1 < offer.count {
            return Err(format!("only {} carried, and a deal sells {}", before.1, offer.count));
        }
        let list = self.field(desk.panel, desk.fields.list);
        self.objc.send(self.c, list, "buySellButton:", &[button]);
        if self.trade_mark(blockhead, desk, kind) == before {
            return Err("the game dealt nothing: too few coins, or no room in the inventory".to_string());
        }
        Ok(offer)
    }

    /// Starts a run of deals with its first one; the rest follow from `keep_dealing`.
    fn deal(&mut self, blockhead: u32, desk: TradeDesk, words: &[String]) -> Result<Value, String> {
        if let Some(run) = self.dealing() {
            return Err(format!(
                "a run of deals is still going ({} of {} to come): one at a time, so wait until status no longer \
                 tells trading, or end it with do trade stop",
                run.left, run.item
            ));
        }
        let mut words = words.to_vec();
        let times = words.last().and_then(|word| word.parse::<u32>().ok());
        words.truncate(words.len() - usize::from(times.is_some()));
        let whole = words.last().is_some_and(|word| word == "stack");
        words.truncate(words.len() - usize::from(whole));
        let wanted = words.join(" ").to_lowercase();
        let found = self.tab_of(desk, &wanted);
        let (category, kind) =
            found.ok_or(format!("the portal's list has no \"{wanted}\" in this mode (do trade lists it)"))?;
        let before = self.trade_mark(blockhead, desk, kind);
        let offer = self.press_deal(blockhead, desk, kind, whole)?;
        let left = times.unwrap_or(1).clamp(1, DEALS_A_COMMAND) - 1;
        let run =
            Dealing { blockhead, kind, item: offer.item.clone(), whole, category, left, deals: 1, before, waited: 0 };
        self.set_dealing(Some(run));
        Ok(json!({
            "deals": 1,
            "item": offer.item,
            "items": offer.count,
            "copper_coins": offer.price,
            "deals_to_come": left,
            "note": "deals are made one at a time, a few a second: status tells trading until the run is done, and \
                     another trade buy or sell is refused until then. The price moves with every deal.",
        }))
    }

    /// The next deal of a run, once the last one has settled: the coins and the items have both changed hands.
    fn keep_dealing(&mut self) {
        let Some(mut run) = self.dealing() else { return };
        let Ok(desk) = self.trade_desk(run.blockhead) else { return self.set_dealing(None) };
        let now = self.trade_mark(run.blockhead, desk, run.kind);
        run.waited += 1;
        if now.0 == run.before.0 || now.1 == run.before.1 || run.waited < DEAL_GAP_FRAMES {
            return self.set_dealing(Some(run).filter(|run| run.waited < DEAL_PATIENCE_FRAMES));
        }
        if run.left == 0 {
            return self.set_dealing(None);
        }
        if self.shown_offer(desk, run.kind, run.whole).is_none() {
            self.trade_tab(desk, run.category);
        }
        if self.press_deal(run.blockhead, desk, run.kind, run.whole).is_err() {
            return self.set_dealing(None);
        }
        run = Dealing { left: run.left - 1, deals: run.deals + 1, before: now, waited: 0, ..run };
        self.set_dealing(Some(run));
    }

    /// The Upgrade button of the trade portal's panel.
    fn upgrade_portal(&mut self, blockhead: u32, desk: TradeDesk) -> Result<Value, String> {
        let words = self.send_struct(desk.portal, "upgradeCraftableItem", &[], Recipe::WORDS);
        let recipe = Some(words).filter(|words| words.len() == Recipe::WORDS as usize).map(Recipe);
        let recipe = recipe.ok_or("the game names no upgrade for this trade portal")?;
        let mut needs = Vec::new();
        let mut enough = !recipe.needs().is_empty();
        for (item, count) in recipe.needs() {
            let have = self.carried(blockhead, item);
            enough &= have >= count;
            needs.push(json!({ "item": self.item_name(item).unwrap_or(format!("item {item}")), "count": count, "carried": have }));
        }
        if !enough {
            return Err(format!("the upgrade needs {}", Value::from(needs)));
        }
        if self.objc.send(self.c, desk.portal, "takeItemsFromBlockheadForUpgradeToNextLevel", &[]) & 0xff == 0 {
            return Err("the game took nothing for the upgrade".to_string());
        }
        self.objc.send(self.c, desk.portal, "upgradeToNextLevel", &[]);
        Ok(json!({ "portal_level": self.objc.send(self.c, desk.portal, "level", &[]) + 1, "used": needs }))
    }

    /// The trade portal's panel: its list, its Buy and Sell sides, a row's buttons and the upgrade.
    fn trade(&mut self, blockhead: u32, args: &[String]) -> Result<Value, String> {
        let desk = self.trade_desk(blockhead)?;
        match args.first().map(String::as_str) {
            None => {}
            Some("stop") => {
                let ended = self.dealing().map(|run| run.told());
                self.set_dealing(None);
                return Ok(json!({ "stopped": ended }));
            }
            Some("upgrade") => return self.upgrade_portal(blockhead, desk),
            Some(mode @ ("buy" | "sell")) => {
                if self.flag(desk.portal, "isSellInteraction") != (mode == "sell") {
                    self.objc.send(self.c, desk.portal, "setWorkbenchChoiceUIOption:", &[u32::from(mode == "sell")]);
                    self.objc.send(self.c, desk.panel, "setTradePortal:blockhead:", &[desk.portal, blockhead]);
                }
                if args.len() > 1 {
                    return self.deal(blockhead, desk, &args[1..]);
                }
            }
            Some(other) => return Err(format!("trade takes buy, sell, stop or upgrade, not \"{other}\"")),
        }
        Ok(self.trade_told(desk))
    }

    /// The jet pack a blockhead wears, as its panel shows it.
    fn jetpack(&mut self, blockhead: u32) -> Option<Value> {
        self.flag(blockhead, "hasJetPackEquipped").then(|| {
            json!({
                "fuel": self.objc.send(self.c, blockhead, "jetpackFuelCount", &[]),
                "low_on_fuel": self.flag(blockhead, "jetPackIsLowOnFuel"),
                "free_flight": self.flag(blockhead, "isInJetPackFreeFlightMode"),
            })
        })
    }

    /// The two buttons of the jet pack's panel.
    fn jet(&mut self, blockhead: u32, button: &str) -> Result<Value, String> {
        if !self.flag(blockhead, "hasJetPackEquipped") {
            return Err("the blockhead wears no jet pack".to_string());
        }
        match button {
            "fuel" => {
                if self.objc.send(self.c, blockhead, "addToJetFuel", &[]) & 0xff == 0 {
                    return Err("the game added no fuel: the jet pack is full, or no fuel is carried".to_string());
                }
            }
            _ => {
                if !self.flag(blockhead, "canEnterFreeFlightMode") {
                    return Err("free flight is not to be had now (the panel's button is off)".to_string());
                }
                self.objc.send(self.c, blockhead, "freeFlightButtonTapped", &[]);
            }
        }
        Ok(json!({ "jetpack": self.jetpack(blockhead) }))
    }

    /// The name a tame animal's panel lets a player give it.
    fn name_pet(&mut self, args: &[String]) -> Result<Value, String> {
        let usage = "name needs X Y and the new name";
        let at = args.first().zip(args.get(1)).and_then(|(x, y)| x.parse::<i32>().ok().zip(y.parse::<i32>().ok()));
        let (x, y) = at.filter(|_| args.len() > 2).ok_or(usage)?;
        let (animal, kind) = self.creature(x, y).ok_or(format!("there is no animal at {x},{y} (see look)"))?;
        let npc = self.objc.class(self.c, "NPC");
        if self.objc.send(self.c, animal, "isKindOfClass:", &[npc]) & 0xff == 0 || !self.flag(animal, "tamed") {
            return Err(format!("the {kind} at {x},{y} is not tame: only a tame animal takes a name"));
        }
        let name = self.objc.new_string(self.c, &args[2..].join(" ").to_uppercase());
        self.objc.send(self.c, animal, "changeName:", &[name]);
        Ok(self.creature_told(animal, kind, x, y))
    }

    /// What the text prompt of a sign or of a train station does when its text is confirmed.
    fn write(&mut self, args: &[String]) -> Result<Value, String> {
        let usage = "write needs X Y and the text";
        let at = args.first().zip(args.get(1)).and_then(|(x, y)| x.parse::<i32>().ok().zip(y.parse::<i32>().ok()));
        let (x, y) = at.filter(|_| args.len() > 2).ok_or(usage)?;
        let object = self.placed(x, y);
        let setter = self.objc.sel(self.c, "setText:");
        if self.objc.send(self.c, object, "respondsToSelector:", &[setter]) & 0xff == 0 {
            return Err(format!("there is no sign or train station at x={x} y={y} (see look)"));
        }
        let text = self.objc.new_string(self.c, &args[2..].join(" ").to_uppercase());
        self.objc.send(self.c, object, "setText:", &[text]);
        Ok(self.object_told(object, x, y))
    }

    /// The Complete button of the sleep panel (or of the one a blockhead regenerates under): the panel names the
    /// price and takes it, so the blockhead has to be the one on screen.
    fn hurry_rest(&mut self, blockhead: u32, getter: &str) -> Result<Value, String> {
        if self.played() != blockhead {
            self.watch(blockhead);
            return Err("that blockhead was not the one on screen; it is now, so ask again".to_string());
        }
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        let panel = self.objc.send(self.c, ui, getter, &[]);
        let before = self.crystals();
        self.objc.send(self.c, panel, "completeButton:", &[0]);
        Ok(json!({ "time_crystals_spent": before.saturating_sub(self.crystals()), "status": self.status(blockhead) }))
    }

    /// What the Complete button of the craft's progress panel does: the workbench names the price in time crystals
    /// for the time that is left, then works through the rest in a moment.
    fn hurry(&mut self, blockhead: u32) -> Result<Value, String> {
        if self.flag(blockhead, "asleep") {
            return self.hurry_rest(blockhead, "sleepProgressUI");
        }
        if self.flag(blockhead, "regenerating") {
            return self.hurry_rest(blockhead, "regenerateUI");
        }
        let bench = self.bench_of(blockhead);
        let making = self.making(bench).ok_or("the blockhead is not crafting or asleep: there is nothing to hurry")?;
        let times = making.seconds_left().zip(making.seconds_in_all());
        let (left, all) = times.ok_or("the game does not tell how long this craft takes")?;
        let cost = self.objc.send(self.c, bench, "hurryCostForCraftTimeRemaining:totalCraftTime:", &[left, all]);
        if cost > self.crystals() {
            return Err(format!("hurrying this costs {cost} time crystals, more than there are"));
        }
        self.objc.send(self.c, bench, "hurryCompletion:", &[cost]);
        Ok(json!({ "hurrying": making.item, "time_crystals": cost }))
    }

    /// A slot of the inventory as the game's moves name it: the slot and the place in its basket, -1 outside one.
    fn slot_place(word: Option<&String>) -> Option<(u32, u32)> {
        let (slot, place) = word?.split_once('.').map_or((word?.as_str(), None), |(slot, place)| (slot, Some(place)));
        let place = match place {
            Some(place) => place.parse().ok()?,
            None => NO_SLOT,
        };
        Some((slot.parse().ok()?, place))
    }

    fn carried_at(&mut self, blockhead: u32, at: (u32, u32)) -> u32 {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let mut stack = self.array(slots).get(at.0 as usize).copied().unwrap_or(0);
        if at.1 != NO_SLOT {
            let container = self.array(stack).first().copied().unwrap_or(0);
            let inside = self.objc.send(self.c, container, "subItems", &[]);
            stack = self.array(inside).get(at.1 as usize).copied().unwrap_or(0);
        }
        self.array(stack).len() as u32
    }

    /// What a drag from one inventory button to another does.
    fn move_items(&mut self, blockhead: u32, args: &[String]) -> Result<Value, String> {
        let usage = "move needs FROM and TO: a slot number, or SLOT.PLACE for a place inside the basket in that slot";
        let (from, to) = Self::slot_place(args.first()).zip(Self::slot_place(args.get(1))).ok_or(usage)?;
        let carried = self.carried_at(blockhead, from);
        if carried == 0 {
            return Err(format!("there is nothing at {} to move (see inventory)", args[0]));
        }
        let count = args.get(2).and_then(|word| word.parse::<u32>().ok()).unwrap_or(carried).clamp(1, carried);
        let moving = "moveInventoryItemsFromIndex:fromSubIndex:toIndex:toSubIndex:count:";
        self.objc.send(self.c, blockhead, moving, &[from.0, from.1, to.0, to.1, count]);
        let moved = carried.saturating_sub(self.carried_at(blockhead, from));
        if moved == 0 {
            return Err(format!("the game moved nothing: {} holds another kind of item, or is full", args[1]));
        }
        Ok(json!({ "moved": moved, "inventory": self.inventory(blockhead) }))
    }

    /// The rarer things a player does in panels and popups, by name.
    fn extra(&mut self, blockhead: u32, action: &str, args: &[String]) -> Result<Value, String> {
        match action {
            "help" => Ok(json!({ "actions": EXTRAS })),
            "popup" => Ok(json!({ "popup": self.popup() })),
            "press" => self.press(&args.join(" ")),
            "meditate" => self.meditate(blockhead),
            "hurry" => self.hurry(blockhead),
            "move" => self.move_items(blockhead, args),
            "jetfuel" => self.jet(blockhead, "fuel"),
            "freeflight" => self.jet(blockhead, "flight"),
            "name" => self.name_pet(args),
            "write" => self.write(args),
            "paint" => self.paint(blockhead, args),
            "trade" => self.trade(blockhead, args),
            other => Err(format!("unknown action \"{other}\" (do help lists them)")),
        }
    }

    /// A method that returns a struct: its code is called with the place for the answer first.
    fn send_struct(&mut self, object: u32, selector: &str, args: &[u32], words: u32) -> Vec<u32> {
        let sel = self.objc.sel(self.c, selector);
        let code = self.objc.send(self.c, object, "methodForSelector:", &[sel]);
        if code == 0 {
            return Vec::new();
        }
        self.with_scratch(words * 4, |scene, out| {
            let mut all = vec![out, object, sel];
            all.extend_from_slice(args);
            let _ = scene.c.call(code, &all);
            (0..words).map(|i| scene.word(out + 4 * i)).collect()
        })
    }

    fn making(&mut self, workbench: u32) -> Option<Making> {
        let item = Some(self.objc.send(self.c, workbench, "currentlyCraftingItemType", &[])).filter(|i| *i != 0)?;
        let crafted = self.objc.send(self.c, workbench, "craftingItemObject", &[]);
        let recipe = self.send_struct(crafted, "craftableItem", &[], Recipe::WORDS);
        Some(Making {
            item: self.item_name(item).unwrap_or(format!("item {item}")),
            left: self.objc.send(self.c, workbench, "totalItemsLeftToCraft", &[]),
            done: self.float(workbench, "fractionComplete"),
            each: Some(recipe)
                .filter(|words| words.len() == Recipe::WORDS as usize)
                .map(|words| Recipe(words).seconds()),
        })
    }

    /// The workbench a blockhead is crafting at, 0 without one.
    fn bench_of(&mut self, blockhead: u32) -> u32 {
        if !self.flag(blockhead, "isCraftingAtAnyWorkbench") {
            return 0;
        }
        self.game.interaction_workbench.map_or(0, |export| {
            let at = self.ivar(blockhead, export);
            self.word(at)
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

    /// The name of the chest, workbench or other thing that stands in a tile.
    fn standing(&mut self, x: i32, y: i32) -> Option<String> {
        let object = self.placed(x, y);
        let title = self.objc.send(self.c, object, "title", &[]);
        Some(self.objc.string(self.c, title).to_lowercase()).filter(|text| !text.is_empty())
    }

    /// What a tile is, in words: the block, what it holds (ore, a tree, a plant) and whether it can be walked through.
    /// A shut door's tile reads as a block (the one behind it), so a door is told before anything else.
    fn door(&mut self, fitting: u8, x: i32, y: i32) -> Option<String> {
        let word = match fitting {
            FITTED_DOOR => "door",
            FITTED_TRAPDOOR => "trapdoor",
            _ => return None,
        };
        let object = [y, y - 1].into_iter().map(|at| self.object_of(DOOR, x, at)).find(|object| *object != 0)?;
        let item = self.objc.send(self.c, object, "freeblockCreationItemType", &[]);
        let name = Some(item).filter(|item| *item != 0).and_then(|item| self.item_name(item));
        let state = if self.flag(object, "isOpen") { "open, not solid" } else { "closed" };
        Some(format!("{} ({state})", name.unwrap_or(word.to_string())))
    }

    fn describe(&mut self, tile: u32, x: i32, y: i32) -> String {
        let bytes = self.c.mem().read_bytes(tile, TILE_SIZE).unwrap_or_default();
        if let Some(door) = self.door(bytes.get(TILE_FITTING).copied().unwrap_or(0), x, y) {
            return door;
        }
        let (kind, contents) = (bytes.first().copied().unwrap_or(0), bytes.get(TILE_CONTENTS).copied().unwrap_or(0));
        let solid = self.c.call(self.game.tile_is_solid, &[tile]).is_ok_and(|r| r.r0 & 0xff != 0);
        let held = Some(contents)
            .filter(|c| *c != 0)
            .map(|c| self.tile_item(tile, x, y).or_else(|| self.standing(x, y)).unwrap_or(format!("contents {c}")));
        let block = self.with_scratch(TILE_SIZE, |scene, copy| {
            let mut plain = bytes.clone();
            plain.iter_mut().skip(TILE_CONTENTS).take(1).for_each(|b| *b = 0);
            let _ = scene.c.mem().write_bytes(copy, &plain);
            scene.tile_item(copy, x, y)
        });
        let block = block.unwrap_or_else(|| self.itemless(kind, x, y));
        let is = |scene: &mut Self, test: Option<u32>| {
            test.is_some_and(|test| scene.c.call(test, &[tile]).is_ok_and(|r| r.r0 & 0xff != 0))
        };
        let part = match (is(self, self.game.tile_is_trunk), is(self, self.game.tile_is_tree)) {
            (true, _) => Some("tree trunk"),
            (false, true) => Some("leaves"),
            (false, false) => None,
        };
        let named = self.named(solid, held, block, kind, x, y);
        part.map_or(named.clone(), |part| format!("{part}, gives {named}"))
    }

    fn named(&mut self, solid: bool, held: Option<String>, block: String, kind: u8, x: i32, y: i32) -> String {
        match (solid, held) {
            (true, Some(held)) => format!("{block} with {held}"),
            (true, None) => block,
            (false, Some(held)) => format!("{held} (not solid)"),
            (false, None) if kind == TILE_AIR => {
                self.placed_thing(x, y).map_or(block, |thing| format!("{thing} (not solid)"))
            }
            (false, None) => format!("{block} (not solid)"),
        }
    }

    /// The name of a block no item names. The base under a portal changes its block with every upgrade of the portal.
    fn itemless(&mut self, kind: u8, x: i32, y: i32) -> String {
        if let Some(name) = itemless_tile(kind) {
            return name.to_string();
        }
        let dynamic_world = self.dynamic_world();
        for at in [y, y + 1] {
            let bench = self.objc.send(self.c, dynamic_world, "workbenchAtPos:", &[x as u32, at as u32]);
            if bench != 0 && self.objc.send(self.c, bench, "type", &[]) == PORTAL {
                return "portal base".to_string();
            }
            if self.object_of(TRADE_PORTAL, x, at) != 0 {
                return "trade portal base".to_string();
            }
        }
        format!("tile {kind}")
    }

    /// The block the back wall of a tile is made of, which shows where the tile itself is empty.
    fn back_wall(&mut self, tile: u32, x: i32, y: i32) -> Option<String> {
        let wall = self.c.mem().read_bytes(tile, TILE_SIZE).unwrap_or_default().get(TILE_BACK_WALL).copied()?;
        if wall == 0 || wall == TILE_AIR {
            return None;
        }
        let named = self.with_scratch(TILE_SIZE, |scene, copy| {
            let _ = scene.c.mem().write_bytes(copy, &[wall]);
            scene.tile_item(copy, x, y)
        });
        Some(named.unwrap_or_else(|| itemless_tile(wall).map_or(format!("tile {wall}"), str::to_string)))
    }

    fn object_of(&mut self, kind: u32, x: i32, y: i32) -> u32 {
        let dynamic_world = self.dynamic_world();
        self.objc.send(self.c, dynamic_world, "objectOfType:atPos:", &[kind, x as u32, y as u32])
    }

    /// The ladder, door, lantern, fire or other thing in a tile of air, named by the item it is where there is one.
    fn placed_thing(&mut self, x: i32, y: i32) -> Option<String> {
        if let Some((_, word, _)) = self.vehicle(x, y) {
            return Some(word);
        }
        let (object, kind, word) = PLACED.iter().find_map(|(kind, word)| {
            Some(self.object_of(*kind, x, y)).filter(|object| *object != 0).map(|object| (object, *kind, *word))
        })?;
        if kind == RAIL {
            return Some(rail_words(self.objc.send(self.c, object, "currentConfiguration", &[])).to_string());
        }
        let item = self.objc.send(self.c, object, "freeblockCreationItemType", &[]);
        Some(item).filter(|item| *item != 0).and_then(|item| self.item_name(item)).or(Some(word.to_string()))
    }

    /// The tree or plant that grows from a tile: its kind, and a tree's height or whether a plant is in flower.
    fn growing(&mut self, x: i32, y: i32) -> Option<Value> {
        let (index, object) = (0..GROWING.len()).find_map(|index| {
            Some(self.object_of(GROWING[index].0, x, y)).filter(|object| *object != 0).map(|object| (index, object))
        })?;
        let mut told = json!({ "x": x, "y": y, "kind": GROWING[index].1 });
        if index < TREES {
            told["height"] = json!(self.objc.send(self.c, object, "height", &[]));
            let fruit = self.objc.send(self.c, object, "fruitItemType", &[]);
            if let Some(fruit) = Some(fruit).filter(|fruit| *fruit != 0).and_then(|fruit| self.item_name(fruit)) {
                told["fruit"] = json!(fruit);
            }
        } else {
            told["flowering"] = json!(self.flag(object, "isFlowering"));
        }
        Some(told)
    }

    fn plants(&mut self, x: i32, y: i32, radius: i32) -> Vec<Value> {
        let mut found = Vec::new();
        for ty in (y - radius..=y + radius).rev() {
            for tx in x - radius..=x + radius {
                found.extend(self.growing(tx, ty));
            }
        }
        found
    }

    /// What stands in a tile, with what its looks tell a player: a sign's text, what a bench is making and how far
    /// it is, the power a machine gets and how full a flywheel is.
    fn object_told(&mut self, object: u32, x: i32, y: i32) -> Value {
        let class = self.objc.send(self.c, object, "class", &[]);
        let name = self.game.class_name.and_then(|f| self.c.call(f, &[class]).ok()).map_or(0, |r| r.r0);
        let kind = self.objc.string(self.c, name);
        let mut told = json!({ "x": x, "y": y, "kind": kind });
        if kind == "Sign" || kind == "TrainStation" {
            let text = self.objc.send(self.c, object, "text", &[]);
            told["text"] = json!(self.objc.string(self.c, text));
        }
        if kind == "Workbench" {
            if let Some(making) = self.making(object) {
                told["making"] = making.told();
            }
            if self.flag(object, "usesStoresConductsOrProducesElectricity") {
                told["electricity"] = json!(self.objc.send(self.c, object, "availableElectricity", &[]) & 0xffff);
                told["stored"] = json!(self.float(object, "energyFraction"));
            }
        }
        told
    }

    fn objects(&mut self, x: i32, y: i32, radius: i32) -> Vec<Value> {
        let dynamic_world = self.dynamic_world();
        let mut found = Vec::new();
        for ty in (y - radius..=y + radius).rev() {
            for tx in x - radius..=x + radius {
                let object = self.objc.send(self.c, dynamic_world, "interactionObjectAtPos:", &[tx as u32, ty as u32]);
                if object != 0 {
                    found.push(self.object_told(object, tx, ty));
                }
            }
        }
        found
    }

    /// The items lying loose in a tile (a blockhead picks them up by walking there), counted by name.
    fn dropped(&mut self, x: i32, y: i32) -> Vec<Value> {
        let dynamic_world = self.dynamic_world();
        let loose = self.objc.send(self.c, dynamic_world, "freeBlocksAtPos:", &[x as u32, y as u32]);
        let mut counts: Vec<(String, u32)> = Vec::new();
        for block in Some(loose).filter(|l| *l != 0).map(|l| self.array(l)).unwrap_or_default() {
            let item = self.objc.send(self.c, block, "itemType", &[]);
            let name = self.item_name(item).unwrap_or(format!("item {item}"));
            match counts.iter_mut().find(|(known, _)| *known == name) {
                Some((_, count)) => *count += 1,
                None => counts.push((name, 1)),
            }
        }
        counts.into_iter().map(|(item, count)| json!({ "x": x, "y": y, "item": item, "count": count })).collect()
    }

    /// The animal a tap in the middle of a tile would hit: the game's own object and its kind ("dodo", "dropbear").
    fn creature(&mut self, x: i32, y: i32) -> Option<(u32, String)> {
        let dynamic_world = self.dynamic_world();
        let tap = [(x as f32 + 0.5).to_bits(), (y as f32 + 0.5).to_bits(), 1, 1];
        let hit = "checkForHarmableDynamicObjectUnderTap:ignoreLocalBlockheads:ignoreAllBlockheads:";
        let found = Some(self.objc.send(self.c, dynamic_world, hit, &tap)).filter(|found| *found != 0)?;
        let class = self.objc.send(self.c, found, "class", &[]);
        let name = self.game.class_name.and_then(|f| self.c.call(f, &[class]).ok()).map_or(0, |r| r.r0);
        Some((found, self.objc.string(self.c, name).to_lowercase()))
    }

    fn nearest_creature(&mut self, x: i32, y: i32) -> Option<(u32, String)> {
        let mut nearest: Option<(i32, u32, String)> = None;
        for ty in y - ATTACK_REACH..=y + ATTACK_REACH {
            for tx in x - ATTACK_REACH..=x + ATTACK_REACH {
                let away = (tx - x).abs() + (ty - y).abs();
                if nearest.as_ref().is_some_and(|(best, ..)| *best <= away) {
                    continue;
                }
                if let Some((animal, kind)) = self.creature(tx, ty) {
                    nearest = Some((away, animal, kind));
                }
            }
        }
        nearest.map(|(_, animal, kind)| (animal, kind))
    }

    /// What a tap on an animal does: the game picks the interaction for the held item (strike, feed, shear, catch)
    /// and the action names the animal, so the blockhead follows it.
    fn attack(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        let (animal, kind) = self
            .nearest_creature(x, y)
            .ok_or(format!("no animal within {ATTACK_REACH} tiles of x={x} y={y} (look lists them under creatures)"))?;
        let held = self.objc.send(self.c, blockhead, "heldItemType", &[]);
        let chase = "goalInteractionForNPCChaseForNPC:withItemType:";
        let interaction = self.objc.send(self.c, blockhead, chase, &[animal, held]);
        let (ax, ay) = self.pos(animal);
        let id = self.unique_id(animal);
        self.leave_chest(blockhead);
        let args = [ax as u32, ay as u32, interaction, 0, id[0], id[1], 0, 0, 0, 0];
        if self.objc.send(self.c, blockhead, QUEUE, &args) & 0xff == 0 {
            return Err(format!("the game refused: the blockhead cannot reach the {kind} at x={ax} y={ay}"));
        }
        let deed = match interaction {
            10 => "strike",
            12 => "ride",
            19 => "catch",
            25 => "feed",
            27 => "milk or shear",
            _ => "go after",
        };
        Ok(json!({
            "queued": true,
            "action": format!("{deed} the {kind} (interaction {interaction})"),
            "x": ax,
            "y": ay,
            "health": self.float(animal, "healthFraction"),
            "queued_actions": self.objc.send(self.c, blockhead, "actionCount", &[]),
        }))
    }

    /// An animal as a player sees it: its kind, health and, for the game's animals, the name over its head, whether
    /// it is tame, how well fed it is and what its panel tells of its breed and age.
    fn creature_told(&mut self, animal: u32, kind: String, x: i32, y: i32) -> Value {
        let mut told = json!({ "x": x, "y": y, "kind": kind, "health": self.float(animal, "healthFraction") });
        let npc = self.objc.class(self.c, "NPC");
        if self.objc.send(self.c, animal, "isKindOfClass:", &[npc]) & 0xff != 0 {
            let name = self.objc.send(self.c, animal, "name", &[]);
            told["name"] = json!(Some(self.objc.string(self.c, name)).filter(|name| !name.is_empty()));
            told["tame"] = json!(self.flag(animal, "tamed"));
            told["fullness"] = json!(self.float(animal, "fullnessFraction"));
            let breed = self.objc.send(self.c, animal, "breedString", &[]);
            told["breed"] = json!(Some(self.objc.string(self.c, breed)).filter(|breed| !breed.is_empty()));
            told["breed_number"] = json!(self.objc.send(self.c, animal, "breed", &[]) & 0xffff);
            told["age_minutes"] = json!((self.float(animal, "age") / 6.0).round() / 10.0);
            told["can_mate"] = json!(self.flag(animal, "canMate"));
        }
        told
    }

    /// What moves or lies about within the radius: dropped items and animals, each animal once.
    fn loose(&mut self, x: i32, y: i32, radius: i32) -> (Vec<Value>, Vec<Value>) {
        let (mut dropped, mut creatures, mut seen) = (Vec::new(), Vec::new(), Vec::new());
        for ty in (y - radius..=y + radius).rev() {
            for tx in x - radius..=x + radius {
                dropped.extend(self.dropped(tx, ty));
                if let Some((animal, kind)) = self.creature(tx, ty).filter(|(animal, _)| !seen.contains(animal)) {
                    seen.push(animal);
                    creatures.push(self.creature_told(animal, kind, tx, ty));
                }
            }
        }
        (dropped, creatures)
    }

    fn look(&mut self, blockhead: u32, radius: i32) -> Value {
        let (x, y) = self.pos(blockhead);
        let mut legend = Map::new();
        let mut kinds: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        let mut walls: Vec<String> = Vec::new();
        let mut rails = Vec::new();
        for ty in (y - radius..=y + radius).rev() {
            let mut row = String::new();
            for tx in x - radius..=x + radius {
                let tile = self.tile(tx, ty);
                let what = if tile == 0 { "not loaded".to_string() } else { self.describe(tile, tx, ty) };
                let wall = (what == "air").then_some(tile).and_then(|tile| self.back_wall(tile, tx, ty));
                let on_rails = ["hand car", "steam train", "freight car", "passenger car"];
                let ridden = on_rails.iter().any(|ride| what.starts_with(ride)) && self.object_of(RAIL, tx, ty) != 0;
                if ridden || what.starts_with("rail") {
                    rails.push((tx, ty));
                }
                let mark = match what.as_str() {
                    _ if (tx, ty) == (x, y) => '@',
                    "air" if wall.is_some() => WALLED_AIR,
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
                if let Some(wall) = wall.filter(|wall| !walls.contains(wall)) {
                    walls.push(wall);
                }
                let meaning = match mark {
                    '@' => format!("{} (standing in: {what})", self.name(blockhead)),
                    WALLED_AIR => format!("air in front of a back wall ({})", walls.join(", ")),
                    '#' => "something else".to_string(),
                    _ => what,
                };
                legend.insert(mark.to_string(), json!(meaning));
                row.push(mark);
            }
            rows.push(row);
        }
        let (dropped, creatures) = self.loose(x, y, radius);
        json!({
            "name": self.name(blockhead),
            "x": x,
            "y": y,
            "left": x - radius,
            "top": y + radius,
            "rows": rows,
            "legend": legend,
            "objects": self.objects(x, y, radius),
            "plants": self.plants(x, y, radius),
            "tracks": tracks(rails),
            "dropped": dropped,
            "creatures": creatures,
        })
    }

    /// How much is left of the most used tool or piece of clothing of a stack, 1 down to 0: the game counts its
    /// wear in `dataA`. Food keeps other things there and in `dataB`, and what was never used tells nothing.
    fn condition(&mut self, items: &[u32]) -> Option<f64> {
        let mut most = 0;
        for item in items {
            if self.objc.send(self.c, *item, "dataB", &[]) & 0xffff != 0 {
                return None;
            }
            most = most.max(self.objc.send(self.c, *item, "dataA", &[]) & 0xffff);
        }
        let left = 1.0 - f64::from(most.min(WORN_OUT)) / f64::from(WORN_OUT);
        (most > 0).then(|| (left * 100.0).round() / 100.0)
    }

    fn stacks(&mut self, slots: u32) -> Vec<Value> {
        let mut filled = Vec::new();
        for (slot, stack) in self.array(slots).into_iter().enumerate() {
            let items = self.array(stack);
            if let Some(first) = items.first() {
                let item = self.objc.send(self.c, *first, "itemType", &[]);
                let name = self.item_name(item).unwrap_or(format!("item {item}"));
                let mut told = json!({ "slot": slot, "item": name, "item_id": item, "count": items.len() });
                if let Some(condition) = self.condition(&items) {
                    told["condition"] = json!(condition);
                }
                let inside = self.objc.send(self.c, *first, "subItems", &[]);
                if inside != 0 {
                    told["inside"] = json!(self.stacks(inside));
                    told["held_inside"] = json!(self.objc.send(self.c, *first, "selectedSubItemIndex", &[]) & 0xff);
                }
                filled.push(told);
            }
        }
        filled
    }

    fn hold_inside(&mut self, blockhead: u32, slot: u32, place: u32) -> Result<(), String> {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let stack = self.array(slots).get(slot as usize).copied().unwrap_or(0);
        let container = self.array(stack).first().copied().unwrap_or(0);
        let inside = if container == 0 { 0 } else { self.objc.send(self.c, container, "subItems", &[]) };
        if inside == 0 || place >= self.objc.send(self.c, inside, "count", &[]) {
            return Err(format!("slot {slot} holds no basket with a place {place} (see inventory)"));
        }
        self.objc.send(self.c, container, "setSelectedSubItemIndex:", &[place]);
        Ok(())
    }

    fn inventory(&mut self, blockhead: u32) -> Value {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        json!({
            "name": self.name(blockhead),
            "selected_slot": self.objc.send(self.c, blockhead, "selectedToolIndex", &[]),
            "slots": self.stacks(slots),
        })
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

    /// The id of the chest, door or other thing that stands in a tile; the game's taps name it when they use one.
    fn unique_id(&mut self, object: u32) -> [u32; 2] {
        let at = self.ivar(object, self.game.unique_id);
        [self.word(at), self.word(at + 4)]
    }

    fn object_id(&mut self, x: i32, y: i32) -> [u32; 2] {
        let dynamic_world = self.dynamic_world();
        match self.objc.send(self.c, dynamic_world, "interactionObjectAtPos:", &[x as u32, y as u32]) {
            0 => [0, 0],
            object => self.unique_id(object),
        }
    }

    /// The chest, bed, workbench or other placed thing of a tile, 0 without one.
    fn placed(&mut self, x: i32, y: i32) -> u32 {
        let dynamic_world = self.dynamic_world();
        let at = [x as u32, y as u32];
        match self.objc.send(self.c, dynamic_world, "interactionObjectAtPos:", &at) {
            0 => self.objc.send(self.c, dynamic_world, "workbenchAtPos:", &at),
            object => object,
        }
    }

    fn queue(&mut self, blockhead: u32, x: i32, y: i32, interaction: u32) -> Result<Value, String> {
        let object = if interaction == MOVE { [0, 0] } else { self.object_id(x, y) };
        let args = [x as u32, y as u32, interaction, 0, object[0], object[1], 0, 0, 0, 0];
        if self.objc.send(self.c, blockhead, QUEUE, &args) & 0xff == 0 {
            return Err(format!("the game refused: nothing to do at x={x} y={y}, or the blockhead cannot reach it"));
        }
        let action = interaction_words(interaction);
        let waiting = self.objc.send(self.c, blockhead, "actionCount", &[]);
        let mut told = json!({ "queued": true, "action": action, "queued_actions": waiting });
        if interaction != MOVE {
            self.tell_tool(blockhead, x, y, interaction, &mut told);
        }
        Ok(told)
    }

    /// The game's verdict on an action, the green or red of its highlight: 1 when the action's item is the right
    /// tool for it, -1 when it is a wrong one, 0 when the item makes no difference. The method returns a struct, so
    /// its code is called with the place for the answer first.
    fn verdict(&mut self, blockhead: u32, action: u32) -> i32 {
        if action == 0 {
            return 0;
        }
        self.send_struct(blockhead, GOOD_OR_BAD, &[action], 4).first().map_or(0, |word| *word as i32)
    }

    /// The verdict the same action would get with another carried item. The object id is a 64-bit argument, which the
    /// ARM calling convention puts at an even word: one word of padding comes before it.
    fn verdict_with(&mut self, blockhead: u32, goal: [u32; 3], item: u32, slot: u32, place: u32) -> i32 {
        let class = self.objc.class(self.c, "Action");
        let made = self.objc.send(self.c, class, "alloc", &[]);
        let object = self.object_id(goal[0] as i32, goal[1] as i32);
        let args = [goal[0], goal[1], goal[2], 0, item, slot, place, 0, object[0], object[1], 0, 0, 0, 0];
        let action = self.objc.send(self.c, made, NEW_ACTION, &args);
        let verdict = self.verdict(blockhead, action);
        self.objc.send(self.c, action, "release", &[]);
        verdict
    }

    fn right_tool(&mut self, blockhead: u32, goal: [u32; 3], stack: u32, slot: u32, place: u32) -> Option<Value> {
        let item = self.array(stack).first().copied()?;
        if self.verdict_with(blockhead, goal, item, slot, place) <= 0 {
            return None;
        }
        let kind = self.objc.send(self.c, item, "itemType", &[]);
        let mut told = json!({ "item": self.item_name(kind).unwrap_or(format!("item {kind}")), "slot": slot });
        if place != NO_SLOT {
            told["inside"] = json!(place);
        }
        Some(told)
    }

    /// The carried items the game would mark green for this action, with where they are: in a slot, or in a place
    /// inside the basket of a slot.
    fn right_tools(&mut self, blockhead: u32, goal: [u32; 3]) -> Vec<Value> {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let mut found = Vec::new();
        for (slot, stack) in self.array(slots).into_iter().enumerate() {
            found.extend(self.right_tool(blockhead, goal, stack, slot as u32, NO_SLOT));
            let container = self.array(stack).first().copied().unwrap_or(0);
            let inside = self.objc.send(self.c, container, "subItems", &[]);
            for (place, stack) in self.array(inside).into_iter().enumerate() {
                found.extend(self.right_tool(blockhead, goal, stack, slot as u32, place as u32));
            }
        }
        found
    }

    /// Says what a player reads off the highlight of a queued action: whether the held item is the right tool, and
    /// when it is not, which carried items are.
    /// What a blockhead is at work on: the action in progress, the item it works with and, for a dig, the word for
    /// the game's highlight. A tool that broke on the way shows here as a bare hand.
    fn work(&mut self, blockhead: u32) -> Option<Value> {
        let queued = self.objc.send(self.c, blockhead, "actionQueue", &[]);
        let first = Some(self.objc.send(self.c, queued, "firstObject", &[])).filter(|first| *first != 0)?;
        let interaction = self.objc.send(self.c, first, "goalInteraction", &[]);
        if interaction == MOVE || !self.flag(first, "inProgress") {
            return None;
        }
        let item = Some(self.objc.send(self.c, first, "interactionItem", &[])).filter(|item| *item != 0);
        let kind = item.map(|item| self.objc.send(self.c, item, "itemType", &[]));
        let with = kind.and_then(|kind| self.item_name(kind)).unwrap_or("bare hand".to_string());
        let mut told = json!({ "doing": interaction_words(interaction), "with": with });
        if interaction == DIG {
            told["tool"] = json!(tool_word(self.verdict(blockhead, first)));
        }
        Some(told)
    }

    fn tell_tool(&mut self, blockhead: u32, x: i32, y: i32, interaction: u32, told: &mut Value) {
        let queued = self.objc.send(self.c, blockhead, "actionQueue", &[]);
        let last = self.objc.send(self.c, queued, "lastObject", &[]);
        let verdict = self.verdict(blockhead, last);
        if verdict != 0 || interaction == DIG {
            told["tool"] = json!(tool_word(verdict));
        }
        if verdict > 0 {
            return;
        }
        let better = self.right_tools(blockhead, [x as u32, y as u32, interaction]);
        if !better.is_empty() {
            told["right_tools"] = json!(better);
        }
    }

    fn go(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        self.loaded_tile(x, y)?;
        self.leave_chest(blockhead);
        self.queue(blockhead, x, y, MOVE)
    }

    /// Takes up what stands in a tile (a chest, a bench, a bed), as the Remove button of the game's menu does: the game
    /// queues a dig that names the object.
    fn remove(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        self.loaded_tile(x, y)?;
        let object = self.placed(x, y);
        let what = self.standing(x, y).ok_or(format!("nothing stands at x={x} y={y} (use act to dig a block)"))?;
        if self.objc.send(self.c, object, "canBeRemovedByBlockhead:", &[blockhead]) & 0xff == 0 {
            return Err(format!("the game does not let this blockhead take up the {what} at x={x} y={y}"));
        }
        self.leave_chest(blockhead);
        let id = self.unique_id(object);
        let args = [x as u32, y as u32, DIG, 0, id[0], id[1], 0, 0, 0, 0];
        if self.objc.send(self.c, blockhead, QUEUE, &args) & 0xff == 0 {
            return Err(format!("the game refused: the blockhead cannot reach the {what} at x={x} y={y}"));
        }
        let waiting = self.objc.send(self.c, blockhead, "actionCount", &[]);
        Ok(json!({ "queued": true, "action": format!("take up the {what}"), "queued_actions": waiting }))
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
        if self.using_chest(blockhead).is_some_and(|chest| self.pos(chest) == (x, y)) {
            return Ok(json!({ "queued": false, "action": "this chest is open already" }));
        }
        self.leave_chest(blockhead);
        if interaction == DIG {
            return self.dig(blockhead, x, y);
        }
        self.queue(blockhead, x, y, interaction)
    }

    /// The place held inside the basket of a slot, nothing for a slot without one.
    fn held_inside(&mut self, blockhead: u32, slot: u32) -> Option<u32> {
        let stack = self.carried_stack(blockhead, slot, None);
        let container = self.array(stack).first().copied().unwrap_or(0);
        let inside = self.objc.send(self.c, container, "subItems", &[]);
        (inside != 0).then(|| self.objc.send(self.c, container, "selectedSubItemIndex", &[]) & 0xff)
    }

    /// Holds the item of a slot, or of a place inside the basket of a slot, as a tap on its button does.
    fn hold(&mut self, blockhead: u32, slot: u32, inside: Option<u32>) -> Result<(), String> {
        if let Some(place) = inside {
            self.hold_inside(blockhead, slot, place)?;
        }
        self.objc.send(self.c, blockhead, "setSelectedToolIndex:", &[slot]);
        Ok(())
    }

    /// A dig keeps the item that is held when it is queued. When that is no tool the game marks green for the tile
    /// and such a tool is carried, the dig is queued with that tool held and the hands go back to what they held:
    /// what a player does who changes tools between two taps.
    fn dig(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        let held = self.objc.send(self.c, blockhead, "selectedToolIndex", &[]);
        let held = (held, self.held_inside(blockhead, held));
        let place =
            |tool: &Value| (tool["slot"].as_u64().unwrap_or(0) as u32, tool["inside"].as_u64().map(|p| p as u32));
        let tools = self.right_tools(blockhead, [x as u32, y as u32, DIG]);
        let Some(tool) = tools.first().filter(|_| !tools.iter().any(|tool| place(tool) == held)).cloned() else {
            return self.queue(blockhead, x, y, DIG);
        };
        let (slot, inside) = place(&tool);
        let lay = self.held_inside(blockhead, slot);
        self.hold(blockhead, slot, inside)?;
        let queued = self.queue(blockhead, x, y, DIG);
        self.hold(blockhead, slot, lay)?;
        self.hold(blockhead, held.0, held.1)?;
        queued.map(|mut told| {
            told["dug_with"] = tool;
            told
        })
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

    fn workbench(&mut self, x: i32, y: i32) -> Result<u32, String> {
        let dynamic_world = self.dynamic_world();
        match self.objc.send(self.c, dynamic_world, "workbenchAtPos:", &[x as u32, y as u32]) {
            0 => Err(format!("there is no workbench at x={x} y={y}")),
            workbench => Ok(workbench),
        }
    }

    /// What the workbench's menu lists: the items of every level up to its own. A level's list ends with the upgrade
    /// to the next level (nothing but that marks its end: the next level's list may follow it in memory), and the
    /// menu leaves out the upgrades the workbench has already had.
    fn recipe_list(&mut self, workbench: u32) -> Vec<Recipe> {
        self.price_blockhead(workbench);
        let level = self.objc.send(self.c, workbench, "level", &[]).min(Recipe::LEVELS - 1);
        let levels = self.objc.send(self.c, workbench, "craftableItems", &[]);
        let mut list = Vec::new();
        for of_level in 0..=level {
            let mut at = self.word(levels + 4 * of_level);
            while at != 0 && self.word(at) != 0 && list.len() < Recipe::MOST as usize {
                let recipe = Recipe((0..Recipe::WORDS).map(|w| self.word(at + 4 * w)).collect());
                let upgrade = self.is_upgrade(&recipe);
                if !upgrade || of_level == level {
                    list.push(recipe);
                }
                if upgrade {
                    break;
                }
                at += 4 * Recipe::WORDS;
            }
        }
        list
    }

    /// What a new blockhead costs depends on how many there are: the game's craft menu writes the price into the
    /// portal's list each time it opens, and this has that menu do the same without showing it.
    fn price_blockhead(&mut self, workbench: u32) {
        let Some(slot) = self.game.menu_items else { return };
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        let menu = self.objc.send(self.c, ui, "craftUI", &[]);
        if menu == 0 || self.objc.send(self.c, workbench, "type", &[]) != PORTAL {
            return;
        }
        let at = self.ivar(menu, slot);
        let kept = self.word(at);
        let list = self.objc.send(self.c, workbench, "craftableItems", &[]);
        let _ = self.c.mem().write_bytes(at, &list.to_le_bytes());
        self.objc.send(self.c, menu, "updateBlockheadCraftableItem", &[]);
        let _ = self.c.mem().write_bytes(at, &kept.to_le_bytes());
    }

    /// The game's own panel for a new blockhead picks a name and a look at random and warps it in.
    fn warp_in(&mut self, blockhead: u32, workbench: u32, object: u32) -> Result<Value, String> {
        let before = self.blockheads();
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        let panel = self.objc.send(self.c, ui, "addBlockheadUI", &[]);
        if panel == 0 {
            return Err("the game has no panel for a new blockhead".to_string());
        }
        self.objc.send(self.c, panel, "setWorkbench:blockhead:craftableItemObject:", &[workbench, blockhead, object]);
        self.objc.send(self.c, panel, "craftButton:", &[0]);
        let all = self.blockheads();
        let new: Vec<String> = all.iter().filter(|b| !before.contains(b)).map(|b| self.name(*b)).collect();
        let names: Vec<String> = all.iter().map(|b| self.name(*b)).collect();
        Ok(json!({
            "warped_in": new,
            "blockheads": names,
            "note": "name the blockhead a command is for (blockhead: NAME); without a name it goes to the one being played",
        }))
    }

    fn is_upgrade(&mut self, recipe: &Recipe) -> bool {
        self.item_name(recipe.makes().0).is_none_or(|name| name == "unknown")
    }

    /// The player's time crystals: the number in the corner of the screen, which no inventory slot holds.
    fn crystals(&mut self) -> u32 {
        let class = self.objc.class(self.c, "CrystalManager");
        let manager = self.objc.send(self.c, class, "instance", &[]);
        Some(manager).filter(|m| *m != 0).map_or(0, |m| self.objc.send(self.c, m, "amount", &[]))
    }

    fn carried(&mut self, blockhead: u32, item: u32) -> u32 {
        match self.item_name(item).as_deref() {
            Some("time crystal") => self.crystals(),
            _ => self.objc.send(self.c, blockhead, "countOfInventoryItemsOfType:includeActions:", &[item, 0]),
        }
    }

    fn made(&mut self, workbench: u32, item: u32) -> String {
        match self.item_name(item) {
            Some(name) if name != "unknown" => name,
            _ => {
                let upgrade = self.objc.send(self.c, workbench, "upgradeName", &[]);
                format!("upgrade of this workbench: {}", self.objc.string(self.c, upgrade).to_lowercase())
            }
        }
    }

    fn recipe(&mut self, blockhead: u32, workbench: u32, number: usize, recipe: &Recipe) -> Value {
        let (item, count) = recipe.makes();
        let mut needs = Vec::new();
        let mut enough = !recipe.needs().is_empty();
        for (item, count) in recipe.needs() {
            let have = self.carried(blockhead, item);
            enough &= have >= count;
            needs.push(json!({ "item": self.item_name(item).unwrap_or(format!("item {item}")), "count": count, "carried": have }));
        }
        let mut told = json!({
            "item": number,
            "makes": self.made(workbench, item),
            "count": count,
            "needs": needs,
            "seconds": recipe.seconds(),
            "can_craft": enough,
        });
        if recipe.needs().is_empty() {
            told["note"] = json!("bought in the game's shop, not crafted");
        }
        told
    }

    fn int_list(&mut self, object: u32, list: &str, length: &str) -> Vec<u32> {
        let count = self.objc.send(self.c, object, length, &[]).min(32);
        let at = self.objc.send(self.c, object, list, &[]);
        (0..count).map(|i| self.word(at + 4 * i)).collect()
    }

    /// What the workbench burns: nothing is told for one that needs no fuel.
    fn fuel(&mut self, blockhead: u32, workbench: u32) -> Option<Value> {
        if !self.flag(workbench, "requiresFuel") {
            return None;
        }
        let mut burns = Vec::new();
        for (number, item) in self.int_list(workbench, "fuelItems", "fuelItemCount").into_iter().enumerate() {
            let carried = self.carried(blockhead, item);
            burns.push(json!({ "item": number, "burns": self.item_name(item).unwrap_or(format!("item {item}")), "carried": carried }));
        }
        Some(json!({ "left": self.objc.send(self.c, workbench, "fuelCount", &[]), "most": FUEL_FULL, "burns": burns }))
    }

    /// The electricity a workbench that runs on it can draw now: nothing is told for the others.
    fn electricity(&mut self, workbench: u32) -> Option<Value> {
        self.flag(workbench, "requiresElectricty")
            .then(|| json!({ "available": self.objc.send(self.c, workbench, "availableElectricity", &[]) & 0xffff }))
    }

    /// What the buttons of the game's fuel panel do, which shows once the blockhead stands at the workbench.
    fn add_fuel(&mut self, blockhead: u32, x: i32, y: i32, fuel: u32, count: u32) -> Result<Value, String> {
        let workbench = self.workbench(x, y)?;
        let title = self.objc.send(self.c, workbench, "title", &[]);
        let title = self.objc.string(self.c, title).to_lowercase();
        if !self.flag(workbench, "requiresFuel") {
            return Err(format!("the {title} burns no fuel"));
        }
        let (bx, by) = self.pos(blockhead);
        if (bx - x).abs() > FUEL_REACH || (by - y).abs() > FUEL_REACH {
            return Err(format!("the blockhead is at x={bx} y={by}: walk to the {title} first"));
        }
        let burns = self.int_list(workbench, "fuelItems", "fuelItemCount");
        let item = *burns
            .get(fuel as usize)
            .ok_or(format!("the {title} burns {} things, numbered from 0: there is no item {fuel}", burns.len()))?;
        let name = self.item_name(item).unwrap_or(format!("item {item}"));
        let mut added = 0;
        while added < count
            && self.objc.send(self.c, workbench, "fuelCount", &[]) < FUEL_FULL
            && self.carried(blockhead, item) > 0
        {
            self.objc.send(self.c, workbench, "addToFuelForItem:", &[item]);
            self.objc.send(self.c, blockhead, "subtractItemsFromInventoryOfType:count:", &[item, 1]);
            added += 1;
        }
        let left = self.objc.send(self.c, workbench, "fuelCount", &[]);
        match added {
            0 if left >= FUEL_FULL => Err(format!("the {title} is full: it holds {left} fuel")),
            0 => Err(format!("the blockhead carries no {name}")),
            _ => Ok(json!({ "added": added, "fuel": name, "left": left, "most": FUEL_FULL })),
        }
    }

    fn recipes(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        let workbench = self.workbench(x, y)?;
        let title = self.objc.send(self.c, workbench, "title", &[]);
        let list = self.recipe_list(workbench);
        Ok(json!({
            "workbench": self.objc.string(self.c, title).to_lowercase(),
            "level": self.objc.send(self.c, workbench, "level", &[]),
            "fuel": self.fuel(blockhead, workbench),
            "electricity": self.electricity(workbench),
            "recipes": list.iter().enumerate().map(|(i, r)| self.recipe(blockhead, workbench, i, r)).collect::<Vec<_>>(),
        }))
    }

    fn craft(&mut self, blockhead: u32, x: i32, y: i32, item: u32, count: u32) -> Result<Value, String> {
        let workbench = self.workbench(x, y)?;
        let list = self.recipe_list(workbench);
        let recipe = list
            .get(item as usize)
            .ok_or(format!("this workbench makes {} things, numbered from 0: there is no item {item}", list.len()))?;
        if painting_pixels(recipe.makes().0).is_some() {
            return Err(format!("a painting needs its picture: do paint {x} {y} {item} ROWS... (do help tells how)"));
        }
        let told = self.recipe(blockhead, workbench, item as usize, recipe);
        if told["can_craft"] != true {
            return Err(format!("the blockhead does not carry what this needs: {}", told["needs"]));
        }
        let class = self.game.craftable_class.ok_or("this build of the game has no CraftableItemObject")?;
        self.leave_chest(blockhead);
        // The game's craft call sends whichever blockhead is being played, whatever blockhead it is given.
        self.watch(blockhead);
        let object = self.objc.send(self.c, class, "alloc", &[]);
        let object = self.objc.send(self.c, object, "initWithCraftableItem:", &recipe.0);
        let done = match told["makes"].as_str() {
            Some(NEW_BLOCKHEAD) => self.warp_in(blockhead, workbench, object),
            Some(TELEPORT) => {
                let args = [workbench, blockhead, object];
                self.objc.send(self.c, self.world, "teleportToWorkbench:withBlockhead:craftableItemObject:", &args);
                Ok(json!({ "teleported_to": [x, y], "status": self.status(blockhead) }))
            }
            _ => {
                let args = [object, workbench, blockhead, count];
                self.objc.send(self.c, self.world, "craftItem:atWorkbench:withBlockhead:count:", &args);
                Ok(json!({ "crafting": told["makes"], "times": count, "status": self.status(blockhead) }))
            }
        };
        self.objc.send(self.c, object, "release", &[]);
        done
    }

    /// A pigment the blockhead carries, baskets included. A recipe asks for "pigment" (any of them) and the game's
    /// menu names the one it takes before it orders the craft: the workbench only takes the very item it is told.
    fn carried_pigment(&mut self, blockhead: u32) -> Option<u32> {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let mut stacks = self.array(slots);
        while let Some(stack) = stacks.pop() {
            let Some(first) = self.array(stack).first().copied() else { continue };
            let inside = self.objc.send(self.c, first, "subItems", &[]);
            stacks.extend(self.array(inside));
            let item = self.objc.send(self.c, first, "itemType", &[]);
            if PIGMENTS.contains(&item) {
                return Some(item);
            }
        }
        None
    }

    /// A painting: the game makes one of a photo the player picks, scaled to the painting's pixels and kept as a
    /// PNG in a `PaintingCraftableItemObject`. Here the picture is one the agent drew.
    fn paint(&mut self, blockhead: u32, args: &[String]) -> Result<Value, String> {
        let usage =
            "paint needs X Y of the easel, the ITEM number of a painting in its recipes, and the picture's rows";
        let number = |at: usize| args.get(at).and_then(|word| word.parse::<i32>().ok());
        let (x, y) = number(0).zip(number(1)).ok_or(usage)?;
        let item = args.get(2).and_then(|word| word.parse::<usize>().ok()).ok_or(usage)?;
        let picture = Picture::drawn(args.get(3..).unwrap_or_default())?;
        let workbench = self.workbench(x, y)?;
        let list = self.recipe_list(workbench);
        let recipe = list
            .get(item)
            .ok_or(format!("this workbench makes {} things, numbered from 0: there is no item {item}", list.len()))?;
        let told = self.recipe(blockhead, workbench, item, recipe);
        let (width, height) = painting_pixels(recipe.makes().0)
            .ok_or(format!("item {item} here is {}, which is no painting (see recipes)", told["makes"]))?;
        if told["can_craft"] != true {
            return Err(format!("the blockhead does not carry what this needs: {}", told["needs"]));
        }
        let class = self.objc.class(self.c, "PaintingCraftableItemObject");
        if class == 0 {
            return Err("this build of the game has no paintings".to_string());
        }
        let image = self.objc.new_data(self.c, &picture.png(width, height));
        self.leave_chest(blockhead);
        self.watch(blockhead);
        let mut words = recipe.0.clone();
        let pigment = self.carried_pigment(blockhead).ok_or("the blockhead carries no pigment")?;
        for source in words[Recipe::SOURCES..Recipe::SOURCES + 8].iter_mut().filter(|source| **source == ANY_PIGMENT) {
            *source = pigment;
        }
        words.extend([image, image]);
        let object = self.objc.send(self.c, class, "alloc", &[]);
        let object = self.objc.send(self.c, object, "initWithCraftableItem:imageData:outputImageData:", &words);
        self.objc.send(
            self.c,
            self.world,
            "craftItem:atWorkbench:withBlockhead:count:",
            &[object, workbench, blockhead, 1],
        );
        self.objc.send(self.c, object, "release", &[]);
        Ok(json!({
            "painting": told["makes"],
            "pixels": [width, height],
            "drawn": [picture.size().0, picture.size().1],
            "pigment": self.item_name(pigment),
            "status": self.status(blockhead),
        }))
    }

    fn is_chest(&mut self, object: u32) -> bool {
        let class = self.objc.class(self.c, "Chest");
        object != 0 && class != 0 && self.objc.send(self.c, object, "isKindOfClass:", &[class]) & 0xff != 0
    }

    fn chest_at(&mut self, x: i32, y: i32) -> Result<u32, String> {
        let dynamic_world = self.dynamic_world();
        let object = self.objc.send(self.c, dynamic_world, "interactionObjectAtPos:", &[x as u32, y as u32]);
        Some(object).filter(|o| self.is_chest(*o)).ok_or(format!("there is no chest at x={x} y={y}"))
    }

    /// The chest whose panel the blockhead has open: the only one the game lets a player move things in and out of.
    fn using_chest(&mut self, blockhead: u32) -> Option<u32> {
        let object = self.objc.send(self.c, blockhead, "interactionObject", &[]);
        Some(object).filter(|o| self.is_chest(*o))
    }

    fn open_chest(&mut self, blockhead: u32) -> Result<u32, String> {
        let Some(chest) = self.using_chest(blockhead) else {
            let name = self.name(blockhead);
            return Err(format!("{name} has no chest open: act on the chest's tile and wait, then try again"));
        };
        if self.objc.send(self.c, chest, "chestType", &[]) == PORTAL_CHEST {
            return Err("the portal chest cannot be steered".to_string());
        }
        Ok(chest)
    }

    /// Ends a visit to a chest the way a tap elsewhere does; the game closes the chest's panel with it.
    fn leave_chest(&mut self, blockhead: u32) {
        if self.using_chest(blockhead).is_some() {
            self.objc.send(self.c, blockhead, "stopAllActions", &[]);
        }
    }

    fn chest(&mut self, blockhead: u32, chest: u32) -> Value {
        let slots = self.objc.send(self.c, chest, "inventoryItems", &[]);
        let title = self.objc.send(self.c, chest, "title", &[]);
        let (x, y) = self.pos(chest);
        json!({
            "chest": self.objc.string(self.c, title).to_lowercase(),
            "x": x,
            "y": y,
            "open": self.using_chest(blockhead) == Some(chest),
            "slots": self.objc.send(self.c, slots, "count", &[]),
            "contents": self.stacks(slots),
        })
    }

    fn chest_changed(&mut self, chest: u32) {
        self.objc.send(self.c, chest, "contentsDidChange", &[]);
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        self.objc.send(self.c, ui, "updateChestUI", &[]);
    }

    fn stack_name(&mut self, stack: u32) -> String {
        let first = self.objc.send(self.c, stack, "lastObject", &[]);
        let item = self.objc.send(self.c, first, "itemType", &[]);
        self.item_name(item).unwrap_or(format!("item {item}"))
    }

    /// The items of an inventory slot, or of a place inside the basket in that slot.
    fn carried_stack(&mut self, blockhead: u32, slot: u32, inside: Option<u32>) -> u32 {
        let slots = self.objc.send(self.c, blockhead, "inventoryItems", &[]);
        let stack = self.array(slots).get(slot as usize).copied().unwrap_or(0);
        match inside {
            None => stack,
            Some(place) => {
                let basket = self.objc.send(self.c, stack, "lastObject", &[]);
                let within = self.objc.send(self.c, basket, "subItems", &[]);
                self.array(within).get(place as usize).copied().unwrap_or(0)
            }
        }
    }

    /// What a drag from the inventory onto the world does: the items lie on the ground at the blockhead's feet.
    fn drop_items(
        &mut self,
        blockhead: u32,
        slot: u32,
        inside: Option<u32>,
        count: Option<u32>,
    ) -> Result<Value, String> {
        let stack = self.carried_stack(blockhead, slot, inside);
        let held = self.array(stack).len();
        if held == 0 {
            return Err(format!("there is nothing in slot {slot} to drop (see inventory)"));
        }
        let name = self.stack_name(stack);
        let wanted = count.map_or(held, |n| (n as usize).min(held)) as u32;
        let args = [slot, inside.unwrap_or(NO_SLOT), wanted, 1];
        self.objc.send(self.c, blockhead, "dropInventoryItemsAtIndex:subIndex:count:ignoreFreeblocks:", &args);
        Ok(json!({ "dropped": name, "count": wanted, "inventory": self.inventory(blockhead) }))
    }

    /// What a drag from the inventory onto the chest panel does: the chest takes what it has room for from the end of
    /// the offered items (`moveInventoryItemsFromArray:toIndex:count:`), then the blockhead gives up that many from
    /// the end of the slot.
    fn put(&mut self, blockhead: u32, slot: u32, inside: Option<u32>, count: Option<u32>) -> Result<Value, String> {
        let chest = self.open_chest(blockhead)?;
        let stack = self.carried_stack(blockhead, slot, inside);
        let items = self.array(stack);
        if items.is_empty() {
            return Err(format!("there is nothing in slot {slot} to put away (see inventory)"));
        }
        let name = self.stack_name(stack);
        let wanted = count.map_or(items.len(), |n| (n as usize).min(items.len()));
        let class = self.objc.class(self.c, "NSMutableArray");
        let offered = self.objc.send(self.c, class, "array", &[]);
        for item in &items[items.len() - wanted..] {
            self.objc.send(self.c, offered, "addObject:", &[*item]);
        }
        let args = [offered, NO_SLOT, wanted as u32];
        let moved = self.objc.send(self.c, chest, "moveInventoryItemsFromArray:toIndex:count:", &args);
        if moved == 0 || moved > wanted as u32 {
            return Err(format!("the chest took no {name}: it is full, or it does not hold such things"));
        }
        let args = [slot, inside.unwrap_or(NO_SLOT), moved];
        self.objc.send(self.c, blockhead, "removeInventoryItemsFromIndex:fromSubIndex:count:", &args);
        self.chest_changed(chest);
        Ok(json!({ "put": name, "count": moved, "chest": self.chest(blockhead, chest) }))
    }

    /// What a drag from the chest panel onto the inventory does: each item goes where `addItemToInventory:` puts it.
    fn take(&mut self, blockhead: u32, slot: u32, count: Option<u32>) -> Result<Value, String> {
        let chest = self.open_chest(blockhead)?;
        let slots = self.objc.send(self.c, chest, "inventoryItems", &[]);
        let stack = self.array(slots).get(slot as usize).copied().unwrap_or(0);
        let held = self.objc.send(self.c, stack, "count", &[]);
        if held == 0 {
            return Err(format!("chest slot {slot} is empty (see chest)"));
        }
        let name = self.stack_name(stack);
        let mut moved = 0;
        while moved < count.unwrap_or(held).min(held) {
            let item = self.objc.send(self.c, stack, "lastObject", &[]);
            if self.objc.send(self.c, blockhead, "addItemToInventory:flash:", &[item, 1]) == NO_SLOT {
                break;
            }
            self.objc.send(self.c, stack, "removeLastObject", &[]);
            moved += 1;
        }
        if moved == 0 {
            return Err(format!("{} has no room for {name}", self.name(blockhead)));
        }
        self.chest_changed(chest);
        Ok(json!({ "took": name, "count": moved, "chest": self.chest(blockhead, chest) }))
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
        let mut sleepers = self.sleepers.lock().unwrap_or_else(PoisonError::into_inner);
        sleepers.retain(|sleeper| sleeper.blockhead != blockhead);
        sleepers.push(Sleeper { blockhead, frames_awake: 0 });
        drop(sleepers);
        Ok(self.status(blockhead))
    }

    fn hide_panels_of_the_woken(&mut self) {
        let sleepers = self.sleepers.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if sleepers.is_empty() {
            return;
        }
        let here = self.blockheads();
        let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
        let panel = self.objc.send(self.c, ui, "blockheadUI", &[]);
        let mut watched = Vec::new();
        for mut sleeper in sleepers.into_iter().filter(|sleeper| here.contains(&sleeper.blockhead)) {
            if !self.flag(sleeper.blockhead, "asleep") {
                sleeper.frames_awake += 1;
                let shown = self.flag(panel, "displayed")
                    && self.objc.send(self.c, panel, "blockhead", &[]) == sleeper.blockhead;
                if shown {
                    self.objc.send(self.c, panel, "setDisplayed:", &[0]);
                }
            }
            if sleeper.frames_awake < Sleeper::WATCHED_AWAKE {
                watched.push(sleeper);
            }
        }
        *self.sleepers.lock().unwrap_or_else(PoisonError::into_inner) = watched;
    }

    /// What the camera would rather show: 3 for a blockhead on the move or at a task, 2 for one that waits at a
    /// workbench for its craft, 1 for one standing awake, 0 for a sleeper.
    fn worth_watching(&mut self, blockhead: u32) -> u32 {
        if self.flag(blockhead, "asleep") {
            return 0;
        }
        if self.flag(blockhead, "isCraftingAtAnyWorkbench") {
            return 2;
        }
        let at_work = self.objc.send(self.c, blockhead, "actionCount", &[]) != 0
            || self.flag(blockhead, "interacting")
            || self.flag(blockhead, "moving");
        1 + 2 * u32::from(at_work)
    }

    fn played(&mut self) -> u32 {
        let dynamic_world = self.dynamic_world();
        self.objc.send(self.c, dynamic_world, "activeBlockhead", &[])
    }

    /// Makes a blockhead the one being played, as a tap on its portrait does: the camera goes to it.
    fn watch(&mut self, blockhead: u32) {
        if self.played() != blockhead {
            let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
            let world_ui = self.objc.send(self.c, ui, "worldUI", &[]);
            self.objc.send(self.c, world_ui, "setActiveBlockhead:dontFollow:", &[blockhead, 0]);
        }
        self.objc.send(self.c, self.world, "setFollowingBlockhead:", &[1]);
    }

    fn vehicle_name(&mut self, vehicle: u32) -> String {
        let kind = self.objc.send(self.c, vehicle, "objectType", &[]);
        VEHICLES.iter().find(|(known, _)| *known == kind).map_or("animal", |(_, word)| word).to_string()
    }

    /// The boat or train car a tap in the middle of a tile hits, with its name and the interaction that boards it.
    fn vehicle(&mut self, x: i32, y: i32) -> Option<(u32, String, u32)> {
        let dynamic_world = self.dynamic_world();
        let middle = [(x as f32 + 0.5).to_bits(), (y as f32 + 0.5).to_bits()];
        let boat = self.objc.send(self.c, dynamic_world, "checkForBoatUnderTap:", &middle);
        if boat != 0 {
            return Some((boat, self.vehicle_name(boat), BOARD_BOAT));
        }
        let car = self.objc.send(self.c, dynamic_world, "checkForTrainCarUnderTap:", &middle);
        (car != 0).then(|| (car, self.vehicle_name(car), BOARD_CAR))
    }

    /// What the blockhead sits on or in: a boat, a hand car, a train car, an animal.
    fn riding(&mut self, blockhead: u32) -> Option<String> {
        let ride = self.objc.send(self.c, blockhead, "rideObject", &[]);
        (ride != 0).then(|| self.vehicle_name(ride))
    }

    /// Boards what a tap on a boat or a train car boards: the game's own queued action, which names the vehicle.
    fn ride(&mut self, blockhead: u32, x: i32, y: i32) -> Result<Value, String> {
        let (vehicle, word, interaction) = self.vehicle(x, y).ok_or(format!(
            "there is no boat, hand car or train car at x={x} y={y} (the map of look names them); a donkey is \
             mounted by attack with a carrot on a stick held"
        ))?;
        let (at_x, at_y) = self.pos(vehicle);
        let id = self.unique_id(vehicle);
        self.leave_chest(blockhead);
        let args = [at_x as u32, at_y as u32, interaction, RIDE_PATH, id[0], id[1], 0, 0, 0, 0];
        if self.objc.send(self.c, blockhead, QUEUE, &args) & 0xff == 0 {
            return Err(format!("the game refused: the blockhead cannot reach the {word} at x={at_x} y={at_y}"));
        }
        let waiting = self.objc.send(self.c, blockhead, "actionCount", &[]);
        Ok(json!({ "queued": true, "action": format!("board the {word}"), "queued_actions": waiting }))
    }

    /// What the game reads off the accelerometer for whoever rides: how far the device leans, -1 to 1 each way.
    fn lean_world(&mut self, across: f32, upward: f32) {
        if let Some([left_right, up_down]) = self.game.tilt {
            for (ivar, lean) in [(left_right, across), (up_down, upward)] {
                let at = self.ivar(self.world, ivar);
                let _ = self.c.mem().write_bytes(at, &lean.to_bits().to_le_bytes());
            }
        }
    }

    fn hold_tilt(&mut self, tilt: Option<Tilt>) {
        *self.tilt.lock().unwrap_or_else(PoisonError::into_inner) = tilt;
        self.lean_world(tilt.map_or(0.0, |t| t.across), tilt.map_or(0.0, |t| t.upward));
    }

    fn steer(&mut self, blockhead: u32, lean: Lean, seconds: u32) -> Result<Value, String> {
        let Some(ride) = self.riding(blockhead) else {
            let name = self.name(blockhead);
            return Err(format!("{name} rides nothing: board a boat, a hand car or a train car with ride first"));
        };
        self.game.tilt.ok_or("this build of the game cannot be steered")?;
        let (across, upward) = match lean {
            Lean::Left => (-1.0, 0.0),
            Lean::Right => (1.0, 0.0),
            Lean::Up => (0.0, 1.0),
            Lean::Down => (0.0, -1.0),
            Lean::Stop | Lean::Off => (0.0, 0.0),
        };
        // The game steers the ride of the blockhead that is being played.
        self.watch(blockhead);
        let until = Instant::now() + Duration::from_secs(u64::from(seconds));
        let leaning = !matches!(lean, Lean::Stop | Lean::Off);
        self.hold_tilt(leaning.then_some(Tilt { across, upward, until }));
        if lean == Lean::Off {
            self.objc.send(self.c, blockhead, "stopRiding", &[]);
        }
        Ok(json!({ "steering": lean.word(), "seconds": seconds, "ride": ride, "status": self.status(blockhead) }))
    }

    /// Pans the camera to a tile, as a player's drag does: the game loads the world around what it shows.
    fn view(&mut self, x: i32, y: i32) -> Value {
        self.objc.send(self.c, self.world, "setFollowingBlockhead:", &[0]);
        let middle = [(x as f32 + 0.5).to_bits(), (y as f32 + 0.5).to_bits()];
        self.objc.send(self.c, self.world, "setTranslation:", &middle);
        json!({ "viewing": [x, y], "note": "the camera is there until the next order or follow; give the game a few seconds to load the place" })
    }

    /// A blockhead that does more than the one on screen: one at work while that one stands, one awake while it sleeps.
    fn better_view(&mut self) -> Option<u32> {
        let played = self.played();
        let shown = self.worth_watching(played);
        let mut best = None;
        for blockhead in self.blockheads() {
            let worth = self.worth_watching(blockhead);
            if blockhead != played && worth > best.map_or(shown, |(most, _)| most) {
                best = Some((worth, blockhead));
            }
        }
        best.map(|(_, blockhead)| blockhead)
    }

    /// An order moves the camera to its blockhead, unless the one on screen is on the move or at a task; an order
    /// for the one on screen brings back a camera that `view` turned away.
    fn watch_ordered(&mut self, blockhead: u32) {
        let played = self.played();
        if played == blockhead || self.worth_watching(played) < 3 {
            self.watch(blockhead);
        }
    }

    fn run(&mut self, command: &Command) -> Result<Value, String> {
        if let Command::Blockheads = command {
            let all = self.blockheads();
            return Ok(json!({ "blockheads": all.into_iter().map(|b| self.status(b)).collect::<Vec<_>>() }));
        }
        let blockhead = self.find(command.who())?;
        if command.orders() {
            self.watch_ordered(blockhead);
        }
        match command {
            Command::Blockheads | Command::Status { .. } => Ok(self.status(blockhead)),
            Command::Look { radius, .. } => Ok(self.look(blockhead, *radius as i32)),
            Command::Inventory { .. } => Ok(self.inventory(blockhead)),
            Command::Go { x, y, .. } => self.go(blockhead, *x, *y),
            Command::View { x, y, .. } => Ok(self.view(*x, *y)),
            Command::Ride { x, y, .. } => self.ride(blockhead, *x, *y),
            Command::Steer { lean, seconds, .. } => self.steer(blockhead, *lean, *seconds),
            Command::Act { x, y, .. } => self.act(blockhead, *x, *y),
            Command::Remove { x, y, .. } => self.remove(blockhead, *x, *y),
            Command::Attack { x, y, .. } => self.attack(blockhead, *x, *y),
            Command::Select { slot, inside, .. } => {
                self.hold(blockhead, *slot, *inside)?;
                Ok(self.status(blockhead))
            }
            Command::Use { .. } => self.use_held(blockhead),
            Command::Stop { .. } => {
                self.objc.send(self.c, blockhead, "stopAllActions", &[]);
                Ok(self.status(blockhead))
            }
            Command::Sleep { .. } => self.sleep(blockhead),
            Command::Close { .. } => {
                self.leave_chest(blockhead);
                let ui = self.objc.send(self.c, self.world, "uiManager", &[]);
                self.objc.send(self.c, ui, "hideAnyHideableUI", &[]);
                Ok(self.status(blockhead))
            }
            Command::Recipes { x, y, .. } => self.recipes(blockhead, *x, *y),
            Command::Craft { x, y, item, count, .. } => self.craft(blockhead, *x, *y, *item, *count),
            Command::Fuel { x, y, item, count, .. } => self.add_fuel(blockhead, *x, *y, *item, *count),
            Command::Chest { at: Some((x, y)), .. } => {
                let chest = self.chest_at(*x, *y)?;
                Ok(self.chest(blockhead, chest))
            }
            Command::Chest { at: None, .. } => {
                let chest = self.open_chest(blockhead)?;
                Ok(self.chest(blockhead, chest))
            }
            Command::Put { slot, inside, count, .. } => self.put(blockhead, *slot, *inside, *count),
            Command::Take { slot, count, .. } => self.take(blockhead, *slot, *count),
            Command::Drop { slot, inside, count, .. } => self.drop_items(blockhead, *slot, *inside, *count),
            Command::Do { action, args, .. } => self.extra(blockhead, action, args),
            Command::Wake { .. } => {
                self.objc.send(self.c, blockhead, "wakeUp", &[]);
                Ok(self.status(blockhead))
            }
            Command::Follow { .. } => {
                self.watch(blockhead);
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
    elsewhere: AtomicU32,
    tilt: Mutex<Option<Tilt>>,
    dealing: Mutex<Option<Dealing>>,
    sleepers: Mutex<Vec<Sleeper>>,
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
            elsewhere: AtomicU32::new(0),
            tilt: Mutex::new(None),
            dealing: Mutex::new(None),
            sleepers: Mutex::new(Vec::new()),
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

    /// With several blockheads the camera should not rest on a sleeper or a bystander while another works: after
    /// a few looks that find a better view, that blockhead becomes the one being played. A camera that `view`
    /// turned elsewhere is left there.
    fn aim_camera(&self, scene: &mut Scene) {
        if !scene.flag(scene.world, "followingBlockhead") {
            return;
        }
        match scene.better_view() {
            Some(blockhead) if self.elsewhere.fetch_add(1, Ordering::Relaxed) + 1 >= CAMERA_PATIENCE => {
                self.elsewhere.store(0, Ordering::Relaxed);
                scene.watch(blockhead);
            }
            Some(_) => {}
            None => self.elsewhere.store(0, Ordering::Relaxed),
        }
    }

    fn scene<'a>(&'a self, c: &'a mut Cpu, world: u32, vm: &'a Vm) -> Scene<'a> {
        let (tilt, dealing, sleepers) = (&self.tilt, &self.dealing, &self.sleepers);
        Scene { game: &self.game, objc: &self.objc, c, world, tilt, dealing, sleepers, vm }
    }

    /// Holds the lean a `steer` asked for, frame by frame (other input writes the same numbers), until its time is up.
    fn keep_tilt(&self, scene: &mut Scene) {
        let held = *self.tilt.lock().unwrap_or_else(PoisonError::into_inner);
        match held {
            Some(tilt) if Instant::now() < tilt.until => scene.lean_world(tilt.across, tilt.upward),
            Some(_) => scene.hold_tilt(None),
            None => {}
        }
    }

    /// Runs the commands that arrived since the last frame.
    pub(crate) fn frame(&self, c: &mut Cpu, vm: &Vm) {
        if self.waiting.load(Ordering::Relaxed) {
            self.install(c);
        }
        let world = self.world.load(Ordering::Relaxed);
        // The game pauses itself after a while without touches; an agent's commands are not touches.
        if world != 0 && self.frames.fetch_add(1, Ordering::Relaxed) % IDLE_RESET_FRAMES == 0 {
            self.objc.send(c, world, "resetPauseIdleTimer", &[]);
            self.aim_camera(&mut self.scene(c, world, vm));
        }
        if world != 0 {
            self.keep_tilt(&mut self.scene(c, world, vm));
            self.scene(c, world, vm).keep_dealing();
            self.scene(c, world, vm).hide_panels_of_the_woken();
        }
        self.server.inbox().serve(|command| {
            if world == 0 {
                return Err("no world is open in the game".to_string());
            }
            self.scene(c, world, vm).run(command)
        });
    }
}
