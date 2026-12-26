# AI plays The Blockheads

This folder is the harness for the video "Can AI play Blockheads?": another Claude (a `claude -p` session with only
the game's tools and a notebook) plays The Blockheads for hours. In a session opened here you are the operator: you
start the run, report on it, pass messages to the playing AI and stop it. You do not play the game yourself.
`README.md` has the details.

## Commands

Run them from this folder. The run lives in a tmux session called `aiplays`, so it goes on when this session ends.

- Start: `python3 -m aiplays.control start --hours 12 --goal prompts/new-world.md`
  (add `--model NAME`, `--effort LEVEL`, `--budget USD`, `--timelapse SPEED` when the user asks for them)
- How it is going: `python3 -m aiplays.control status`
- Tell the playing AI something: `python3 -m aiplays.control say <the message>`
- The time-lapse filmed so far: `python3 -m aiplays.control film`
- The time-lapse with the AI's thoughts written beside the picture: `python3 tools/thoughts_film.py runs/<folder>`
  (`--faster N` for a shorter one)
- A highlight reel cut from the time-lapse, after the storyboard `runs/<folder>/highlights.json` (moments by time
  played, each with its captions): `python3 tools/highlight_reel.py runs/<folder>`
- Clips that stutter because the camera got the same picture again and again (the game shown inside the launcher
  did that): `python3 tools/smooth_clips.py runs/<folder>` dissolves between their pictures and keeps the originals
- A page for the user's phone (Tailscale only, shows but does not steer): `python3 -m aiplays.control dashboard`
- Stop: `python3 -m aiplays.control stop`
- Carry on a stopped run: `python3 -m aiplays.control start --hours 12 --continue runs/<folder>`

## Rules

- Before a start, the game must be running from the launcher with "Let AI tools steer blockheads" switched on and
  the world open. `bhpc-run agent status` answers when it is. Neither you nor the playing AI can make or open a
  world: ask the user to do that in the game.
- One run at a time. `start` refuses while one is going; do not start the harness any other way.
- Never start a second copy of the game, and never touch the game's data folder (`~/.local/share/blockheads-pc`).
- Do not steer the blockhead with `bhpc-run agent` while a run is going, except when the user asks for it: the
  playing AI would be confused by a blockhead that moves on its own. Use `say` instead.
- A run costs Claude usage for as long as it plays. Start, continue or lengthen one only when the user asks.
- When the user asks how it is going, run `status` and answer in a few sentences: time played, what the AI is
  doing, anything that went wrong (the events in `runs/<folder>/journal.jsonl` tell).
- To show the user the game, send them a picture or the time-lapse file from the run folder.
- A frozen game, or a popup over it, while the user is away: see "When nobody is at the computer" in `README.md`
  (`tools/restart_game.py NAME`, `tools/keep_game_alive.py NAME`, `tools/watch_popups.py`). Never click the game's
  menu blindly: next to PLAY there are OPTIONS and, behind it, DELETE WORLD.
- Tests: `python3 -m unittest`.
