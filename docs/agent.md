# AI control: steering blockheads from another program

With **Settings > Game & data > Let AI tools steer blockheads** on (`agent_control = true` in `launcher.toml`,
`bhpc-run --agent`), the running game listens on a loopback TCP port and takes commands for the player's own
blockheads: look around, walk, dig, chop, pick, place, hold an item, eat. A command line (`bhpc-run agent`) and an
MCP server (`bhpc-run agent mcp`) sit on top, so a coding agent such as Claude Code can play along:
"go mine that stone", "plant these seeds".

Off by default. Only programs on the same computer can connect (the socket is bound to 127.0.0.1), but any of them
can, so leave it off when that is not wanted. It steers blockheads; it does not read files or touch the save.

## Using it

```
bhpc-run agent blockheads                 # who can be steered, where they are, whether they are busy
bhpc-run agent look --radius 6            # a map of the tiles around the blockhead being played
bhpc-run agent go 14659 518 --wait        # walk there and wait until done
bhpc-run agent act 14658 518 --wait       # what a tap on that tile does with the held item: dig, chop, pick, place
bhpc-run agent inventory
bhpc-run agent select 1                   # hold the item of inventory slot 1
bhpc-run agent use                        # use the held item on the blockhead itself (eat)
bhpc-run agent stop
bhpc-run agent sleep                      # lie down and sleep on the spot; the blockhead wakes up rested
bhpc-run agent wake
bhpc-run agent follow                     # keep the game's camera on the blockhead
bhpc-run agent resume                     # leave the game's pause menu
bhpc-run agent close                      # close the panels the game has open on the screen
bhpc-run agent select 3 1                 # hold what lies in place 1 of the basket in slot 3
bhpc-run agent recipes 14430 518          # what the workbench (or the portal) at that tile makes
bhpc-run agent craft 14430 518 0 --wait   # make item 0 of that list; the blockhead walks there first
bhpc-run agent chest 14436 518            # what the chest at that tile holds
bhpc-run agent act 14436 518 --wait       # open that chest: the blockhead walks there and the chest panel opens
bhpc-run agent put 4                      # move everything in inventory slot 4 into the open chest
bhpc-run agent put 3 10 --inside 1        # move 10 items from place 1 of the basket in slot 3
bhpc-run agent take 0 5                   # move 5 items of chest slot 0 into the inventory
```

A blockhead gets tired: every dig, chop and placed block costs energy, and one whose `energy` (in `status`) is near 0
barely moves until it has slept. `sleep` works once the blockhead is tired (it was refused at energy 0.70 and
accepted at 0.59) and stands on the ground; the blockhead wakes up by itself when rested. Left alone at energy 0 it
lies down by itself. When a sleeper wakes the game shows that blockhead's own panel (health, hunger, Meditate), as
for a player who tapped the blockhead to send it to bed; for a blockhead that `sleep` put to bed the panel is
hidden again at once, since no command is the tap elsewhere that would close it.
`status` also gives what a player reads off the screen:

- `notice`: the message the game shows at the top of the screen (a tip, or why the selected blockhead is slow: "...
  is moving slowly because he can't see"); null when there is none. The game shows such a message only now and then.
- `light`: how well the blockhead sees where it stands, 0 to 1 (0.01 in an unlit mine, 0.35 outdoors at night, 1 by
  a lantern). Below 0.1 the game says it can't see, and it moves and works slowly.
- `daylight`: the game's `timeOfDayFraction` for the place the camera shows; 0.03 to 0.16 were read under a night sky.
- `temperature` in degrees where the blockhead stands (9 outdoors at night, 18 in a mine) and
  `environment_temperature`, 1 while that is comfortable.
- `environment_exposure`: 1 under a roof or underground, 0 was read in the open at night. `environment` is the
  blockhead's environment bar, which falls slowly while light, temperature or exposure are bad.
- `rain` (the game's `rainFraction`) and `drowning` (`drownFraction`); both read 0 in the dry.

`look` lists, under the map, `dropped` (the items lying loose in a tile, by name and count) and `creatures` (the
animals a tap would hit, by kind: `dodo`, `dropbear`, ...), next to `objects`. Animals far from the camera are
not loaded and do not show. `plants` lists what grows, at the tile it grows from: each tree with its `kind` ("pine
tree", "orange tree", ...) and `height`, each crop with its `kind` and whether it is `flowering`; the map itself
names a tree's tiles by what they give ("wood", "stick", the fruit). A tile of air that holds a ladder, a door, a
window, a torch or lantern, a fire, an egg, a rail or another placed thing is named by it ("ladder (not solid)").
`use` with a piece of clothing held puts it on (it moves to inventory slot 0).

Two entries of a portal's list are no craft. `blockhead` warps in another blockhead through the game's own panel,
with a name and look picked at random; its price changes with the number of blockheads (50 time crystals and 5 of a
food that grows nearby for the second), which `recipes` reads the way the game's menu does. The new one becomes the
one being played, so name the blockhead in each command from then on (`--blockhead NAME`, MCP `blockhead`);
`follow` with a name makes that one the one being played. `teleport here` brings the blockhead to that portal at
once from wherever it stands, for the crystals the list names. A recipe names only the things it really takes: the
game's list holds unused entries behind them.

With several blockheads the camera, and with it the one being played, moves by itself: an order (`go`, `act`,
`craft`, ...) brings it to that blockhead unless the one on screen is at work, and after about six seconds it
leaves a blockhead that sleeps or stands for one that does more (one on the move or at a task ranks above one that
waits at a workbench for its craft). A camera that `view` turned elsewhere stays there until the next order. So a caller with two blockheads names the
blockhead in each command.

The game keeps the world loaded only around blockheads and the camera, so a workbench or portal far from every
blockhead is not there for `recipes` and `craft`. `view X Y` pans the camera to a tile as a player's drag does;
a few seconds later the place answers, and `craft` of a portal's "teleport here" brings the blockhead there. The
game's own craft call sends whichever blockhead is being played, so `craft` makes the named one the played one first.

Riding: `ride X Y` boards the boat, hand car or train car the map shows at a tile, `status` then tells `riding`,
and `steer left|right|up|down [SECONDS]` leans the ride as a phone player tilts the device (`steer stop` ends a
lean, `steer off` gets the blockhead off). A hand car that runs off the end of its rails comes back as an item.
Steam trains need fuel of their own, which no command gives yet.

`inventory` tells the `condition` of a used tool or piece of clothing: what is left of it, 1 down to 0 (the game
counts wear up to 16384 in the item's `dataA`; of a stack the most used one is told).

A furnace, kiln, campfire or other burner uses up fuel while it crafts; at 0 the craft stops and the game says
"... IS OUT OF FUEL". `recipes` tells such a workbench's `fuel`: `left`, `most` (10) and `burns`, the things it
takes with a number each and how many the blockhead carries. `fuel X Y ITEM [COUNT]` puts them in, as the buttons of
the game's fuel panel do, when the blockhead stands within two tiles (one wood is 1 fuel, charcoal 2, coal 5 in a
furnace). A workbench that runs on electricity tells `electricity.available` there.
`status` also says `game_paused`: in the pause menu nothing that was queued happens until `resume`. While AI control
is on, the game does not open that menu by itself after a while without touches.

Workbenches: `look` lists them under `objects` (the portal is one). `recipes` numbers what a workbench makes at its
level, with what each item needs, how much of it the blockhead carries and the seconds it takes; `craft` takes that
number and an optional count. The blockhead walks to the workbench and stands there while it works (`crafting` in
`status`). A crafted workbench is an item: hold it and `act` on a free tile to put it down. `remove X Y` takes a placed
thing (a chest with what is in it, a bed, a workbench) up again, as the Remove button of the game's menu does; with a
full inventory it lies on the ground as a dropped item. `drop SLOT [COUNT] [--inside PLACE]` puts carried items on
the ground at the blockhead's feet, where they stay until `act` on their tile picks them up.

`look` names a rail as the game shapes it (`rail`, `rail sloping up to the east` or `west`, `rail at the foot of a
slope up to ...`) and lists the rails in view as `tracks`, each from its west end to its east end: rails in
neighbouring columns join when they lie level or one apart in height, so a line that shows as two tracks has a gap,
and a car that runs off a track's end falls off and lies there as an item. A rail is only laid on a tile with a
solid block under it. `look` marks air in front of a back wall with a comma and names the wall's blocks in the legend; a tree's tiles read
`leaves` and `tree trunk` with what they give. Its lists tell what the game shows on such things: a sign's `text`,
what a working bench is `making` (item, `left`, `done` from 0 to 1, `seconds_left`), a machine's `electricity` and
how much a flywheel has `stored`, an animal's `name`, whether it is `tame`, its `fullness`, its `breed` with the
`breed_number` the game keeps (a donkey's 12 and up are unicorns), its `age_minutes` and whether it `can_mate`
(grown up, 15 minutes for a donkey, and not just mated), a tree's `fruit`. A
door reads `wooden door (closed)` or `(open, not solid)`; shut, its tile holds the block behind it, which is what
`look` showed before. Blockheads open doors themselves on their way, but only walk through one whose bottom tile is
level with the floor on both sides. `status` gives
`world_width` (the tiles around the world, where x wraps), `making` for the blockhead's own craft, `meditating`, `jetpack` (fuel, `low_on_fuel`, `free_flight`; null without one), and `popup`: the alert the game shows over everything (title,
message and buttons, or only its `texts` when the game built it from views), null without one.

`do ACTION [WORDS...]` carries the rarer things a player does in panels and popups; `do help` lists what the running
game knows. `do popup` reads the alert and `do press CAPTION` presses its button; `do meditate`; `do hurry` finishes
the blockhead's craft for time crystals as the Complete button does, or its sleep when it is asleep (the sleep
panel's own button, so a blockhead that is not on screen is put there first and the order has to be given again);
`do jetfuel` and `do freeflight` are the jet pack panel's buttons (not tried in a world with a jet pack);
`do name X Y NAME` names the tame animal at a tile;
`do write X Y TEXT` writes a sign's text or a train station's name (`look` reads both back as `text`); the game
asks for a new sign's text at a prompt the agent does not see, which keeps the blockhead that put it down at that
action until `stop`;
`do paint X Y ITEM ROWS...` makes a painting at an easel: the game makes one of a photo the player picks, here the
picture is drawn in the order, each row a word of colour letters (`do help` lists the 26 colours), top row first,
or all rows in one word with `/` between them; it is stretched over the painting's pixels (32, 64 or 96 a side;
landscapes and portraits are 4 to 3). `craft` refuses a painting and names this;
`do trade` is the trade portal's panel, for a blockhead that stands at one (`act` on it): it lists what the portal
deals in (`count` items for `price` copper coins, a gold coin being 100; rows without a button are counted in
`not_offered`), `do trade buy` and `do trade sell` turn it to that side, `do trade buy ITEM [stack] [TIMES]` and
`do trade sell ITEM [TIMES]` press that row's button, and `do trade upgrade` raises the portal's level (the answer
names what is missing). A run of deals is made one at a time: the first at once, the next when it has settled, a
few a second and 100 a command at most; `status` tells `trading` until the run is done, another buy or sell is
refused until then, and `do trade stop` ends it. The tab that changes coins and the job listings are not steered; `do move FROM TO [COUNT]` moves carried items to
another slot, each side a slot number or `SLOT.PLACE` for a place inside the basket in that slot.

The game marks a tap green when the held item is the right tool for it and red when it is a wrong one. `act` answers
the same: `tool` is `right` or `wrong`, or `hand` for a dig with something that is no tool (the blockhead works
with its bare hand, the hand print over its head), and `status` repeats it under `work` for the action in progress
(`doing`, `with`, `tool`), where a tool that broke on the way shows as `bare hand`. When the held item is not the
right one `right_tools` lists the carried items the game would mark green, each with
its `slot` and, in a basket, its `inside` place, ready for `select`. A dig does not wait for that: when the
held item is not a right tool and one is carried, `act` queues the dig with that tool (`dug_with` names it) and
the blockhead holds what it held before, as a player does who changes tools between two taps.

`attack X Y` is a tap on an animal: the nearest one within 8 tiles of that tile (they move while a caller thinks) is
followed and struck once with the held item; `look` lists each animal's `health` (1 down to 0), so a caller sees the
hit land. A flint spear takes two strikes for a drop bear. With the animal's food or shears held the game feeds or
shears instead, as it does for a player, and the answer's `action` says which: `strike the donkey`, `feed the
donkey`, `ride`, `catch` (a cage held), `milk or shear`. Entries the game sells
for money are listed but cannot be made this way. A recipe that costs time crystals is paid from the player's own
count (the number in the corner of the screen, `time_crystals` in `status`), which is what the recipe shows as carried.

Baskets: what a blockhead digs up often lands in the basket it carries. `inventory` shows a basket's places under
`inside`; `select SLOT PLACE` holds one of them, and recipes count what is in baskets.

Chests: `look` lists them under `objects`, and `chest X Y` tells what one holds, slot by slot, without walking
there. Moving things needs the chest open, as in the game: `act` on its tile walks the blockhead there and opens
the chest panel (`chest_open` in `status`, and `idle` is true again so `--wait` returns). `put` moves items of an
inventory slot into the open chest, which stacks them with the same kind or uses a free slot; `take` moves items of
a chest slot into the inventory, where the game puts them as it does for anything picked up. Without a count both
move the whole stack. A full chest or inventory takes what fits and the answer says how many moved. `close`, `go`,
`craft` or `act` on another tile ends the visit and closes the panel. The portal chest is not steered.

`--blockhead NAME` picks a blockhead by name (default: the one being played, or the only one); `--port N` matches
the game's `--agent-port N` (default 47651). Exit code 1 and a message when the game refuses (tile out of reach,
nothing to do there, no such blockhead, no world open).

`look` prints one character per tile, the top row first, each row with its y, and a legend made from the game's own
item names: what the block is, what it holds (`dirt with flint`) and whether it can be walked through
(`wood (not solid)` is a tree trunk). Water and the block under the portal have no item, so the runner names them
itself (`water`, `portal base`); any other block without an item shows as `tile N`. x grows to the right, y upward; a blockhead stands in the tile at its x/y.

For Claude Code: `claude mcp add blockheads -- bhpc-run agent mcp`. The tools are the commands above plus `wait`;
`go` and `act` take `wait_seconds`. The MCP server connects for each call, so it can be started before the game.

## How it works

- `crates/bhpc-run/src/agentctl.rs` (protocol, covered without the game): one JSON object per line.
  `{"cmd":"go","blockhead":"JULIA","x":1,"y":2}` is answered with `{"ok":true,"result":...}` or
  `{"ok":false,"error":"..."}`. `Server` accepts connections on threads of its own and only queues `Command`s
  (`Inbox`); a command the game does not get to within 5 s is dropped, so nothing runs long after it was asked for.
  `Client`, `Session` (a command, then an optional wait until the blockhead is idle) and `Report` (the text form)
  are the other end; `agentcli.rs` is the command line and `agentmcp.rs` the MCP server (JSON-RPC 2.0 on
  stdin/stdout, tools only).
- `agent.rs` (play build) runs the queue from the frame hook, on the game's main thread, where the game's own taps
  run. A command ends where a tap ends: `-[Blockhead queueActionWithGoalPos:goalInteraction:pathType:...]` with the
  interaction `-[Blockhead currentInteractionTypeForTile:atPos:...]` chose (0 is a plain walk). The game does the
  path finding and applies its rules (tools, reach, protection); a refused action comes back as an error.
- The open world is the receiver of `-[World update:...]` (forgotten at `-[World dealloc]`); blockheads come from
  `-[DynamicWorld allBlockheadsIncludingNet]` without the net ones. Tiles are read through the game's
  `tileAtWorldPositionLoaded`, named through `itemTypeFromTileIsForegorund` and `NSStringFromItemType` (the copy
  `items.rs` knows, only on the build whose prologue matches; ids otherwise) and `tileIsSolid`.

## Limits

- Not steered: the trade portal's job listings and its coin tab, the trading post (it deals between players), paint
  mixing and paintings (the paint panel builds its pigment buttons only while the game draws it), the portal chest,
  and moving items between the slots of one chest. A blockhead does not open the game's menus.
- Not tried in a world that has them: elevators (blockheads ride them on their own way), the jet pack's two buttons,
  naming a pet and the trade portal's upgrade (its price is told).
- Tested in single-player worlds. On a server the game sends the same requests a tap would, and the server decides.
- Tile names depend on the game build (1.7.6); other builds show ids.
