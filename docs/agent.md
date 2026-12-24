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
```

`--blockhead NAME` picks a blockhead by name (default: the one being played, or the only one); `--port N` matches
the game's `--agent-port N` (default 47651). Exit code 1 and a message when the game refuses (tile out of reach,
nothing to do there, no such blockhead, no world open).

`look` prints one character per tile, the top row first, each row with its y, and a legend made from the game's own
item names: what the block is, what it holds (`dirt with flint`) and whether it can be walked through
(`wood (not solid)` is a tree trunk). x grows to the right, y upward; a blockhead stands in the tile at its x/y.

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

- Chests, crafting at workbenches and trading are not steered yet. A blockhead does not open the game's menus.
- Tested in single-player worlds. On a server the game sends the same requests a tap would, and the server decides.
- Tile names depend on the game build (1.7.6); other builds show ids.
