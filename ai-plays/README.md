# AI plays The Blockheads

A harness that lets Claude play The Blockheads through Blockheads PC's AI control for hours on end, and records
what it thought and did. Made for the video "Can AI play Blockheads?".

## Run it

1. Install the Blockheads PC build with AI control (`bhpc-run agent` must know `recipes`, `craft` and `chest`).
2. In the launcher switch on "Let AI tools steer blockheads", start the game and open the world to play in.
3. Start the harness:

       cd ai-plays
       python3 -m aiplays --hours 12

   It prints the run folder and the address of the overlay page (http://127.0.0.1:47800/). Add that page to the
   recording as a browser source next to the game window; its background is transparent.
4. Ctrl-C stops it. `python3 -m aiplays --hours 12 --continue runs/<folder>` carries on with the same clock,
   the same Claude session and the same notebook.

Options: `--model` and `--effort` pick what plays (default: Claude Code's own), `--budget USD` ends the run when
that much API use is spent, `--port` is the game's AI control port, `--goal FILE` and `--rules FILE` replace the
prompts in `prompts/`. `python3 -m aiplays --help` lists the rest.

### From another Claude Code session, or from the phone

`python3 -m aiplays.control` runs the harness in a tmux session of its own (`aiplays`), so it outlives the terminal or
Claude Code session that started it, and any other session can ask about it:

    python3 -m aiplays.control start --hours 12 --goal prompts/new-world.md   # options are those of python3 -m aiplays
    python3 -m aiplays.control status      # running or not, time played, the blockhead, the AI's last thoughts
    python3 -m aiplays.control say build a lighthouse on the hill east of home
    python3 -m aiplays.control film        # joins the time-lapse filmed so far
    python3 -m aiplays.control stop        # ends the run cleanly; --continue carries it on

`say` cuts the AI's turn short and hands it the message within seconds; it shows in the overlay as an event. A Claude
Code session opened in this folder reads `CLAUDE.md` and knows these commands, so "start the 12 hour run", "how is it
going?" and "tell it to go mining" are enough.

### Films of a run

    python3 tools/thoughts_film.py runs/<folder>     # the whole time-lapse with the AI's thoughts beside the picture
    python3 tools/highlight_reel.py runs/<folder>    # chosen moments, slowed down, with captions
    python3 tools/smooth_clips.py runs/<folder>      # mends clips in which the camera got the same picture repeatedly

The highlight reel follows a storyboard, `runs/<folder>/highlights.json`: the moments by time played, each with the
captions to show (`examples/highlights.json` is the one of the first run). All three need `ffmpeg` with libass.

### On the phone

`python3 -m aiplays.control dashboard` serves a page for the phone on this computer's Tailscale address
(http://<tailscale address>:47810/, reachable only from devices in the same Tailscale network): the game as it looked a
few seconds ago, the clock, the blockhead's state, what the AI is doing and its last 15 thoughts. It only shows;
nothing can be steered from it. It runs in a tmux session of its own (`aiplays-dashboard`) and stays on between runs;
`tmux kill-session -t aiplays-dashboard` switches it off. The picture comes from the time-lapse, so it needs that on.

### When nobody is at the computer

The game can freeze, and a popup can cover it; with a locked screen the launcher cannot be clicked. `tools/` has
what keeps a run going then (all need the game's settings file of the launcher, nothing else of it):

- `python3 tools/restart_game.py NAME` stops the game and starts it again in a window of its own (tmux session
  `aiplays-game`, log in `~/.cache/aiplays-game/`), straight into the world played last. It checks that the green
  PLAY button is under its click before it clicks, and that the world it opened holds the blockhead NAME.
- `python3 tools/keep_game_alive.py NAME` (in a tmux session of its own) does that restart whenever the game has not
  answered for a minute while a run is going, and tells the playing AI. With `--popup-button 18,42,18,20` (the
  pause button's place in the time-lapse picture, see below) it also restarts a game that stays dimmed behind a
  popup for two minutes, at most once in half an hour.
- Both take `--runner PATH` for a game runner other than the installed `/usr/bin/bhpc-run`, such as a newer build
  that tells the AI more; the run's `mcp.json` must then name the same program, or `look` is printed by the old one.
- `python3 tools/watch_stalls.py` (in a tmux session of its own) prints a line when the playing AI stands still: a
  notice of the game that stays for three minutes (out of fuel, refuses to work), a journal with nothing new for
  ten minutes, the same refusal in most of the last answers, low health. A notice it knows the way out of (out of
  fuel) it also tells the playing AI.
- `python3 tools/watch_popups.py` prints a line when the screen stays dimmed behind a popup; `--button` is where
  the pause button is in the time-lapse picture (`6,82,38,36` inside the launcher, `18,42,18,20` for a 2560x1371
  window of its own). `python3 tools/press.py X Y` presses a button of a game shown inside the launcher; for a game
  in its own window on a locked screen the remedy is a restart.

### The time-lapse

While it runs, the harness photographs the game window every 2 s and makes `timelapse.mp4` in the run folder: the
run at 60 times its speed (12 hours in 12 minutes, 1920x1080, 30 pictures a second) with the time played in a
corner. `--timelapse 120` makes it twice as fast, `--timelapse 0` leaves it out. It needs `ffmpeg`, `xwd` and
`xdotool`, and a game window that is not minimized (it may be covered by other windows). Started from the launcher,
the game is shown inside the launcher's window, so the launcher's top bar is in the picture unless the game is
full screen.

For the video on a fresh world: make a new world in the game, enter it, click its welcome message away, then
`python3 -m aiplays --hours 12 --goal prompts/new-world.md`.

A shorter job instead of free play: `python3 -m aiplays --hours 1 --goal prompts/sort-chests.md` has the AI sort the
chests around the blockhead. Stand the blockhead in the base first, and make a backup of the world before
(`bhpc-run backups now`).

## What it does

- The player is a Claude Code session (`claude -p`) with no tools except the game's (`bhpc-run agent mcp`) and a
  notebook. Its system prompt is `prompts/rules.md` plus `prompts/goal.md`. When the AI ends its turn, the harness
  tells it the time and what it noticed, and the same session goes on; Claude Code shortens the session's memory
  when it grows. When the AI fails (usage limit, network), the harness waits 30 s, then longer, up to 10 minutes,
  and tries again. After two failures without a word it starts a new session from the notebook.
- The caretaker asks the game for the blockhead's state every 5 s, leaves the pause menu, keeps the camera on the
  blockhead, closes the panel a sleep leaves open, and tells the AI when the blockhead starves or is badly hurt.
- The overlay page shows the clock, the blockhead's state, what the AI is doing and its last thoughts.

## What a run leaves

In `runs/<start time>/`: `journal.jsonl` (every thought, action, result and event with the time played),
`stats.csv` (position and state every 5 s), `stream.jsonl` (Claude Code's full output), `notebook.md`,
`summary.json`, `state.json` (what `--continue` needs), `claude.log`, `timelapse.mp4` and `timelapse/` (its clips of
ten minutes of play each). The cost in `summary.json` is what Claude Code
reports when a turn ends; a turn the clock cuts off is not counted.

## Tests

    python3 -m unittest
