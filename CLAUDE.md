# CLAUDE.md

blockheads-pc: run the user's own Blockheads Android build (ARM32 `.so` libs) on PC through a Rust loader,
an embedded ARM JIT (dynarmic) and host re-implementations of Android system libraries. GPL-3.0-or-later.
Architecture and milestones: `docs/feasibility/PLAN.md` (read first), `docs/feasibility/C-execution-strategy.md`.
Umbrella rules: `../AGENTS.md`.

## Rules
- Never commit or ship game files: no APKs, extracted `.so`, assets, decompiled code. Test APKs live in `~/Downloads`
  and are extracted only into the session scratchpad, never into the repo. Only our own fixtures are committed.
- Rust via rustup stable, Conventional Commits, branch `dev`. Do not push without being asked.
- 100% coverage for our own Rust crates (`cargo llvm-cov`); vendored `third_party/` and the C++ shim are excluded.
  Report real numbers and list what is not covered.
- `third_party/dynarmic` is a verbatim pinned copy (see `third_party/dynarmic/VENDORED.md`); do not edit it, patch in
  the shim instead.

## Test gates (agents: use these, not ad-hoc cargo commands)
- Every commit: `scripts/check-fast.sh` (changed crates only: fmt, clippy, coverage 100 % via `COVERAGE_PACKAGES`,
  doctests, tests of dependent crates, app vitest if `app/` changed; ~1 min). `--dry-run` shows the selection.
- Before merging into `dev`: `scripts/check-full.sh` (workspace fmt/clippy with `play`, `scripts/coverage.sh`, doctests,
  app check + vitest + Playwright in parallel, then `scripts/smoke-game.sh`, a ~35 s headless boot -> world -> menu run).
  Never merge with a red full gate; no multi-round benchmarks in gates.
- Headless game runs: `env -u WAYLAND_DISPLAY -u DISPLAY SDL_VIDEODRIVER=x11 GDK_BACKEND=x11 SDL_AUDIODRIVER=dummy`
  under `dbus-run-session` + `xvfb-run`, temp HOME. `SDL_VIDEODRIVER=x11` is required: without it SDL falls back to
  `$XDG_RUNTIME_DIR/wayland-0` and the window opens on the developer's desktop.
- Worktrees share build caches: dynarmic archives in `~/.cache/bhpc/dynarmic-<hash>` (reused by every profile and
  checkout, `BHPC_DYNARMIC_CACHE=0` off) and sccache for crates.io deps when installed. Keep one `target/` per
  worktree (no shared `CARGO_TARGET_DIR`: cargo's lock would serialise agents). Run the scripts with `TMPDIR` on a disk
  with space if `/tmp` (tmpfs) is full.
- Playwright: `PW_PORT` picks the preview port (check-full uses a free one) so parallel worktrees do not collide.

## Gotchas learned in M0
- dynarmic forbids nested `Run()` on one `Jit`; host functions that must call guest code use `Cpu::tail_call`
  (thunk stubs return through `r12`).
- The JIT calls back into Rust through a raw pointer: always pass the owner to the FFI `run`/`step` (`escape`
  argument) so rustc does not cache fields across the call (this once made stops invisible in release builds).
- `strex` needs the `MemoryWriteExclusive*` callbacks; without them every store-exclusive fails and ARM spinlock
  loops (libc++abi refcounts) hang forever.
- Debug aids: `--trace-thunks`, `--watchdog CYCLES` (reports pc on expiry), `--trace-pc FILE` (single-step trace).

## Gotchas learned in M1 bring-up
- `bhpc-run --apk <apk> --init-only [--data-dir D] [--force] [-v] [--trace-thunks] [--trace-fs] [--trace-jni]
  [--trace-pc FILE] [--watchdog CYCLES]` loads the 25 libs, runs every constructor and prints the thunk histogram;
  see `docs/m1/bringup-round1.md`. The real-APK smoke test is ignored by default:
  `BHPC_APK=... cargo test -p bhpc-run --test smoke -- --ignored --nocapture`.
- Stop registers (`Cpu::stop_regs`) are only exact for stops at block boundaries (thunks, exceptions). For a
  guest fault mid-block use `--trace-pc` (single-step) and read the last lines.
- dynarmic translates a *block* per entry and rescans it for every conditional instruction: a long run of
  conditional instructions is quadratic. The shim therefore stops a block after 256 instructions and turns an
  all-zero instruction word (`andeq r0,r0,r0`, i.e. a jump into zeroed memory) into an undefined-instruction
  stop. Without that, a jump into bss hangs the host in the translator instead of stopping.
- Cycle counting makes `b .` uninterruptible by `HaltExecution` (LinkBlock only checks the cycle budget):
  use the per-call cycle budget (`--watchdog`) as the way to stop runaway guests.
- A panic inside a thunk cannot unwind through the JIT frames: it aborts the process ("failed to initiate
  panic"). Thunks must not `unwrap()` on guest-controlled values; tests that need a failing worker request a stop.
- Guest threads are real host threads but run one at a time (baton in `bhpc-bionic/src/sched.rs`); every host
  function must be a *shared* thunk (they all are via `bhpc_bionic::builtin`). Blocking calls go through
  `sched::block`, never through `std::sync` waits while holding the State lock.
- The Java-side loader is emulated in `bhpc-run/src/apkrun.rs`: environment variables come from
  `bhpc_vfs::GuestPaths::env`, and after each library's constructors `JNI_OnLoad(vm)` and (libv only) `libv_init` run.
- File layer: `bhpc-vfs` owns paths, mounts, `/proc` `/dev` content and the Android path map; `bhpc-bionic/src/vfs.rs`
  is only the guest fd table over `Arc<dyn FileSystem>` (`Config::fs`). `--data-dir D` is a `bhpc_vfs::DataDirs`
  root (home/, cache/, sdcard/, ...); without it the per-user default is used. The fake JVM is `bhpc-jni`
  (`bhpc_jni::install`): lenient, so unknown Java classes/members are invented and counted, calls answer 0/NULL.
- Never `lock(st)` twice in one expression/`match` scrutinee (the fake JNI deadlocked once that way).
- libv's `__wrap_opendir` does not call our `opendir`: it `open`s the directory (O_DIRECTORY), builds a bionic-layout
  `DIR` (fd in word 0, entry buffer at +16) in its own memory and calls the libc `readdir`/`readdir_r` on it. Our
  `readdir` must therefore accept any `DIR` by its first word; when it did not, the world list (Foundation's
  `contentsOfDirectoryAtPath:` on `Library/Application Support/saves`) came back empty and no saved world showed.
  `BHPC_APK=... cargo test -p bhpc-run --test saves_apk -- --ignored` checks it on the real libv.

## Gotchas learned in M3 (play mode)
- `bhpc-run --apk X` without `--init-only` needs `--features play` (SDL window); notes and flags in
  `docs/m3/play-bringup.md`. Everything with logic lives in modules that are covered without a display (`dl`, `vfd`,
  `mmapio`, `tracks`, `input`, `png`); only `play.rs` (SDL, threads) is excluded by the feature.
- The game's main thread is the guest main thread (libv records it for `pthread_main_thread_np`); the Android UI
  thread is a guest thread. Lifecycle natives queue blocks on the main run loop, so never call them on the main thread.
- Thunks pre-registered before linking win over bionic's (`Hle::resolve` looks at `cpu.thunk_addr` first): that is how
  GL/EGL, OpenSL ES, `dlopen`, pipes/epoll, `pread`/`pwrite`/`mmap(MAP_SHARED)`, `getrlimit`
  are provided without touching `bhpc-bionic`.
- `sched::sleep`/`sched::block` give the baton to other guest threads; never use `std::thread::sleep` in a thunk that
  other guest threads depend on.
- The fake VM allocator must return zeroed memory; `BHPC_JNI_CALLS`-style tracing is `--trace-jni --trace-jni-calls`.

## Gotchas learned fixing the click freeze and window scaling
- Native touches (`Window.nativeTouchesBegin/...`) take landscape screen pixels like the window; only the Java view
  layer (`Vm::ui_touch`, `control_screen_pos`) uses the portrait space centred on the window (`screen_to_ui`, `ui_offset`).
- libSystem's kqueue/dispatch go through `syscall(351/350/353/354)`; `vfd` answers them. A thunk registered later under
  the same name (`mmapio`'s `write` watcher) replaces the earlier one: wrappers must forward to the table's own fds.
- The game chooses its content size once; the window letterboxes it (`vsurface.rs`); `Geometry` maps the mouse.
- Focus loss must not send `WillResignActive` (the game pauses). Debug with `--trace-fn` on libSystem exports such as
  `dispatch_after`, `_dispatch_mgr_wakeup`, `linux_evfilt_user_knote_modify`.

## Gotchas learned in M2 (G1 fixes)
- Guest threads run one at a time under the scheduler baton and only hand it over when they block. A spinning
  thread therefore needs the cycle time slice: `Cpu::set_slice` / `sched::enable_time_slice` (the CPU must count
  cycles and have a budget). Whoever builds the main CPU (`bhpc-run`) has to call it for the main thread; threads
  made with `pthread_create` inherit it. `sched::set_wall_deadline` is the host watchdog checked at slice ends.
- `pthread_once` is IN_PROGRESS while the initialiser runs; other threads block in `sched::block` until it returns.
- Waits are keyed (`sched::block_on(addr)` / `notify_key(addr)`; `block`/`notify` = anything): a waker only wakes
  the waiters of its object. Guest threads run in parallel by default (`docs/perf/parallel-guest-threads.md`;
  `--serial-guest` / `BHPC_PARALLEL_GUEST=0` / the launcher's "Run game threads in parallel" off bring back the
  baton): the baton becomes a host lock held only in host code; thunks listed in `bhpc_bionic::gate_free` run
  without it, so they must do each check-and-update in one `lock(st)` section and wait with `Sched::key_seq` + `block_seq`.
  `__futex_wait/__futex_wake` use the same ticket queues as condition variables, keyed by the futex word address.
- Parallel threads expose guest races the baton hid. Apportable's mk_timer receive slept until a re-armed deadline
  (seconds of input lag on the UI thread); `bhpc-run/src/mktimer.rs` patches it. To find such stalls, time the
  blocking thunks (`watch_blocking` in play.rs) per thread and look at the caller's stack for `usleep`/cond waits.
- `localtime`/`mktime`/`tzset` use the host zone via `HostClock::local_zone` (libc `localtime_r` on unix, the CRT's
  `localtime_s` on Windows); `TZ=UTC` in the guest environment forces UTC.

## Gotchas learned in M7 (networking)
- Guest sockets live in `bhpc-run/src/vfd/net.rs` over non-blocking host sockets on every host; details and the
  online join recipe in `docs/m7/net-bringup.md`. `BHPC_TRACE_NET=1` logs socket calls and datagram heads. The guest
  speaks the Linux ABI: never pass its numbers to the host directly, translate through `vfd/net/abi.rs` (tables for
  Linux, macOS and Windows, tested on every host); `net/sys_unix.rs` / `net/sys_windows.rs` are the only host calls.
- Anything that rebinds `read`/`poll`/`select` after `vfd::install` silently bypasses the descriptor table
  (`watch_blocking` did): register wrappers first, the table last.
- The game runs input handlers on the Android UI guest thread; its CFRunLoop is only serviced by the UI loop's
  `CFRunLoopRunInMode(..., 0, true)` call, so `performSelector:afterDelay:` from a button works.

## Launcher (app/, crates/bhpc-launcher)
- `app/` is a Tauri 2 + SvelteKit app (bun); `app/src-tauri` is its own cargo workspace and a thin layer over
  `crates/bhpc-launcher`, where all logic lives and is covered at 100 % by `scripts/coverage.sh`. See `docs/launcher.md`.
- Interface: `bun run check`, `bun run test` (vitest, 100 % statements/branches/functions/lines), `bun run test:e2e`
  (Playwright against the mock backend in `app/e2e/mock.ts`). Svelte compiles `text {x}` mixes into `x ?? ''`:
  write `{`text ${x}`}` when `x` is never nullish, or the branch stays uncovered.
- JSON between Rust and TS is snake_case (serde defaults); `LaunchConfig` is the same struct as `launcher.toml`.
- `bhpc-run --embed|--progress` prints `@progress <phase> <done> <total>` / `@ready` lines on stdout (protocol and
  loading screen in `docs/launcher.md`, code in `bhpc_launcher::progress`); the launcher keeps them out of the log.
  `tauri dev/build` run `scripts/ensure-sidecar.mjs` first so the bundled sidecar is never stale.
- The sidecar `bhpc-run` is built by `scripts/build-sidecar.sh` (static SDL2, separate target dir) into
  `app/src-tauri/binaries/` (gitignored); never put game files in a bundle (`scripts/check-bundle.sh`).

## Gotchas learned: input thread and the "frozen" world
- Touch, key and text natives (`Window.nativeTouches*`, `nativeKey*`, `TextField.*`) must run on the guest main thread
  (t0, the only one with a GL context: shader/texture creation from `tap:`/`updatePreviewView` fails elsewhere). The UI
  thread posts them to `bhpc-run/src/mainq.rs`; `Gles::set_frame_hook` drains the queue inside `eglSwapBuffers` on t0.
  Lifecycle/surface/focus natives stay on the UI thread. Java control events (`Control.event`, button presses) and alert
  answers (`nativeOnClick`) run the game's UIKit actions, so they go through the same queue; before the first frame a
  waiting poster kicks the main run loop (`dispatch_async_f` on the main queue). On the UI thread the start-up alert's
  `loadGameView` raced `initOpenGL` (NaN projection, black world; `docs/perf/parallel-guest-threads.md`).
- A world that looks frozen headlessly is usually the game's modal tutorial popup ("WELCOME TO THE BLOCKHEADS", built
  from `com.apportable.ui` Java views that the port does not draw): it calls `setPaused:`, hides the HUD and stops the
  simulation. `--script` `clicktext OK` dismisses it; use `dumpviews` to see such invisible views.

## Gotchas learned: drawing the Java views
- The `com.apportable.ui` views (popups, dialogs) are rendered by `Vm::render_ui` (`bhpc-jni/src/render.rs`): software
  rasteriser (fills, bitmaps, text via `ab_glyph`) into a window-sized premultiplied RGBA frame, cached by item list
  (`UiFrame::serial`). `Hooks::before_swap` (play.rs) hands it to the window through `OverlayFeed` and
  `GlWindow::set_overlay`; `vsurface.rs` blends it over the letterboxed game surface inside `compose` (so screenshots
  include it) and restores all GL state it touches. Nothing visible (menus, HUD) means no overlay and no cost.
- Java `Bitmap`s are fake objects whose pixels (premultiplied RGBA) live in guest memory (`jlib/graphics.rs`); the
  native side fills them through `AndroidBitmap_lockPixels` (thunks registered by `Vm::install`) or
  `copyPixelsFromBuffer`. They are never freed (small, a few per popup).
- The views stay upright: nothing tells the game the device turned, so Apportable never rotates the portrait
  768x1024 space; `Vm::ui_offset` centres it on the 1024x768 window (offset (128, -128)) for drawing and for
  `ui_touch`, and a fill that covers the whole space (the dimmer) is stretched over the window.
- Text: labels use `TextStyle` (font asset `BlockheadsFont-Regular.otf` from the APK, size in px, colour, alignment,
  lines, shadow); missing/unparsable fonts fall back to the bundled Liberation Sans. `dumpviews` shows bg colour, clip,
  bitmaps (`WxH:opaque-pixels`) and the text style.

## Gotchas learned: JIT tuning and guest HLE (perf/jit-hle)
- `CpuOptions::fastmem_exclusive` (ldrex/strex inline through fastmem, the global monitor still arbitrates) and
  `fast_fp` (dynarmic `Unsafe_InaccurateNaN | Unsafe_IgnoreStandardFPCRValue`: NaN payloads may differ, NEON honours
  the guest FPSCR instead of forcing flush-to-zero/default-NaN) are on by default; `BHPC_JIT_SAFE=1` turns both off.
  Never enable `Unsafe_IgnoreGlobalMonitor` (guest threads share the monitor).
- Thunk dispatch (`tramp::svc`) reads the handler from a lock-free slot array (`ThunkTable::slots`): no RwLock or
  `Arc` clone per call, which matters once guest threads run in parallel. Rebound handlers stay alive in the table.
- libgcc's integer division helpers in `libv.so` (`__aeabi_uidiv`, `__aeabi_idivmod`, `__modsi3`, ...) are redirected
  to `udiv`/`sdiv` routines (`bhpc-run/src/fastdiv.rs`) after linking; zero divisors still take the helper's own path.
  `BHPC_GUEST_HLE=0` disables it. Differential check against the real libv:
  `BHPC_APK=... cargo test -p bhpc-run --test fastdiv_apk -- --ignored`.
- Profiling: `PERF_BUILDID_DIR=DIR` makes dynarmic write `DIR/perf-PID.map` (one line per translated block,
  `a32_a<PC>_...`), usable with `perf report` or any sampler that records host RIPs. libc/libm/malloc are already host
  thunks; guest-side hot spots are diffuse (objc_msgSend ~3%, zlib/png/Skia during loading), and a thunk round trip
  (~25 ns) costs more than objc_msgSend's cache-hit path, so it stays guest code.

## Gotchas learned porting to Windows (and every non-Linux host)
- CI for the other five targets is `.github/workflows/ci-crossplat.yml` (whole workspace, JIT tests serially first);
  nothing local runs Windows. `BHPC_SKIP_NATIVE=1 cargo check --workspace --all-targets --target
  x86_64-pc-windows-msvc` (or `aarch64-apple-darwin`) type-checks the foreign `cfg` code without its C++ toolchain.
- dynarmic's own Windows fastmem handler crashes (no x64 shadow space before its C++ call); the shim builds
  `shim/exception_handler_windows.cpp` (a vectored handler, x64 + arm64) into dynarmic instead (cmake/CMakeLists.txt).
- Page protection is `GuestMemory::protect` (mprotect / VirtualProtect); never call `libc::mprotect` elsewhere.
- No OpenGL ES on the host (macOS, some Windows drivers): `bhpc-app/src/sdl.rs` falls back to a desktop
  compatibility context and `bhpc_gles::glsl::to_desktop` translates the shaders. `BHPC_GL=desktop` forces that path
  on Linux too (the headless smoke run passes with it).
- Intel's Windows driver offers ES contexts, but `glDrawArrays` in them can spin forever (frozen game, one core busy,
  #2); `bhpc-app/src/glpick.rs` makes Windows + Intel use desktop GL (`BHPC_GL=es` forces ES back). The chosen
  context's driver is logged as `[sdl] OpenGL ES 2.0|desktop OpenGL: <renderer> (<vendor>), <version>`.
- dynarmic on MSVC: the cmake crate replaces `CMAKE_<LANG>_FLAGS_RELEASE` (Visual Studio generator) with flags that
  have no `/O2`, so `buildcfg::cmake_defines` sets them itself; without that the JIT translator ran at /Od and the game
  started ~5x slower. Check `CMakeCache.txt` (`CMAKE_CXX_FLAGS_RELEASE`) or look for `fmtd.lib` in the dynarmic cache.
- In-window game on Windows (`app/src-tauri/src/embed_win.rs`, details in `docs/launcher.md`): the runner renders into
  a hidden SDL window (the offscreen driver needs EGL); the launcher's child window presents through D3D11/DXGI from a
  render thread of its own. GDI paints under WebView2's DirectComposition content (black stage), layered child windows
  fail to create, and a `WM_TIMER` frame pump stalls while the mouse moves. Tauri hands the keyboard to the webview on
  every activation, and tao's fullscreen of a maximized window keeps the work area: both are handled there.
- Game windows that grow: the key `UIWindow` must be resized with the screen mode (`ScreenModeCalls::apply`), or its hit
  test drops touches in the new part. Selectors for `objc_msgSend` come from `sel_registerName` (`objchook::Runtime`),
  not from method lists (`unrecognized selector`).
- Tests must not assume Linux paths or layouts: `/proc`, `/bin/sh` (Git's `sh` is on the Windows runners' PATH),
  `file:///C:/...` URLs, host pointers above the guest window, `\` separators in displayed paths.

## ObjC method hooks from the host (mod system foundation)
- `bhpc-run/src/objchook.rs`: `ObjcHooks::hook(Target, Option<Sig>, handler)` + `install(cpu, &Runtime)` swizzle a
  guest method through Apportable's own runtime exports (`method_setImplementation` with a host thunk as the IMP):
  no code patch, no JIT flush, ARM and Thumb IMPs alike. Handlers run under `catch_unwind` (a panic falls back to the
  original) and hold the host gate like any thunk. Before hooks tail-call the original; `call_original` (after /
  result changes) runs it on the nested child JIT. Signatures are ObjC type encodings checked against the runtime's.
- Install after the constructors; `class_getInstanceMethod` realises a class without `+initialize`. Unknown classes
  or methods stay waiting until a later `install`. Module docs list the limits.
- Dev proof: `BHPC_DEV_OBJC_HOOKS=1` (play build) logs `-[BHClient match:didReceiveData:fromPlayer:]` packets, times
  `-[WorldUI render:...]` (after hook) and samples `-[World update:...]` (before hook); `BHPC_THUNK_STATS=1` adds
  per-thunk host time. Overhead: `cargo test --release -p bhpc-run --lib objchook_overhead -- --ignored --nocapture`.

## Client mod loader (mod system M6, `docs/mods.md`)
- Logic in `crates/bhpc-mods` (join flow = mod-sdk's `bhmod_client::Session` wrapped for the prompt, session folder,
  mod host, in-game UI; 100 % covered); the guest glue is `bhpc-run/src/modglue.rs` and the world-event hooks
  `modevents.rs` (play build). Everything mod-related runs on the game's main thread (t0): the network
  poll, the world update, chat and the frame hook; the window thread only posts `UiCmd`s through `modglue::Shared`.
- Never wait for the player on the game thread: the 0x1f is held (the send hook answers YES) and sent later.
- The game's chat messages are dictionaries (`message`, `alias`), not strings; a client's `livePlayerInfos` may hold
  peer ids. Wrong guesses show up as millions of `unrecognized selector` lines that slow the game to a crawl.
- `scripts/e2e-mods.sh` needs a blockheads-server with mods (`BHPC_SERVER_BIN`); the server stops when its last
  player leaves. The in-game chat is a `UITextView` (Java `TextView`, natives `textShouldChange`/`textDidChange`; Enter presses the
  SEND button, `Vm::return_button`) in a full-screen landscape view that is not shifted into the portrait space
  (`ui::Landscape`); its hidden `TextField` sits off screen on purpose. The e2e says a `/command` through
  the runner's control channel (`--control`, stdin line `mods-chat TEXT`, also `mods-reload`), which calls the game's
  own `-[BHClient sendChatMessage:sendToClients:]`; the typed path above that is unit-tested.
- Finding game methods: `BHPC_DEV_OBJC_DUMP=FILE` prints the methods of the named classes; class names come from the
  `OBJC_CLASS_$_*` exports of libApplication.so. `BHPC_MODS_TRACE=1` logs every world event the hooks report.

## Native client mods (mod system M10, `docs/mods.md`)
- `bhpc-run/src/native.rs` (not play-gated, 100 % covered with the fixtures in `fixtures/native`) is the libbhmod host
  over the guest; `weapons.rs` (play build) is the weapon-skin hook. The engine is mod-sdk's `bhmod-native`.
- The game's code pages are patched through `GuestMemory::protect` (read/write/exec for the write, then back) and
  `Cpu::invalidate`; a thunk replacement answers or `tail_call`s the trampoline (the original runs with the caller's
  registers and `lr`). A hook replacement that is a host thunk sees the caller in `Cpu::lr()`.
- Weapon skins hook `texCoordsForItemType` (exported), not a `renderSpriteItem` (there is none: the sprite code is inline
  in the blockhead drawing function at `libApplication.so + 0xc00780`, 1.7.6). Held items are only drawn while used.
  e2e: `scripts/e2e-native.sh` (the world is random: the script digs on four sides and checks the skin by pixels).

## Agent control (`docs/agent.md`)
- `bhpc-run --agent` (launcher: "Let AI tools steer blockheads") opens a loopback JSON-lines port; `bhpc-run agent
  ...` is its CLI and `bhpc-run agent mcp` its MCP server. Protocol, server, client, CLI and MCP live in
  `agentctl.rs`/`agentcli.rs`/`agentmcp.rs` (covered); `agent.rs` (play build) runs the commands on t0 from the frame hook.
- Steer through the methods a tap uses (`queueActionWithGoalPos:...` with the interaction
  `currentInteractionTypeForTile:...` chose). `-[World queueBlockheadAIActionToTile:...]` is the game's own idle AI:
  called from the host it queued nothing (its `isAI` actions were refused for the player's blockhead).
- Try it headless: start a scratch world with `--agent --agent-port N`, then `bhpc-run agent --port N look`.
- A workbench level's item array ends with the upgrade to the next level (an item no name is known for); the menu
  leaves out the upgrades of the levels below the bench's own, and so must `recipe_list`: ordering a used one is
  dropped silently, which looked like "benches cannot pass level 2".
- Crafting: a workbench's `craftableItems` is one array of `CraftableItem` (`ii[8i][8i]iiiSSi[8i]`, 124 bytes: item,
  count, 8 source items, 8 source counts, ..., seconds at word 19) per level, each ended by a zero item;
  `numberOfCraftableItemsUpToCurrentLevel` is the total. `craft` wraps one in a `CraftableItemObject` and calls
  `-[World craftItem:atWorkbench:withBlockhead:count:]`, which walks the blockhead there and shows the progress panel
  like the game's own menu. Baskets are `InventoryItem.subItems`; `countOfInventoryItemsOfType:includeActions:` counts
  through them. `-[UIManager hideAnyHideableUI]` closes panels (`close`).
- Chests: a tap on a chest queues the tile's interaction (5) with the chest's `uniqueID` as `interactionObjectID`
  (`-[World useDynamicObjectTappedAtDynamicObject:selectedOption:]`), so `act` passes the id of whatever
  `interactionObjectAtPos:` finds; on arrival `Blockhead.interactionObject` is the chest and the game shows its panel.
  `put` and `take` do what the panel's drags do: `-[Chest moveInventoryItemsFromArray:toIndex:count:]` (index -1 lets
  the chest choose; it takes from the end of the offered array) then
  `-[Blockhead removeInventoryItemsFromIndex:fromSubIndex:count:]` (sub index -1 outside a basket), and
  `-[Blockhead addItemToInventory:flash:]` (-1 when full) per item; then `contentsDidChange` and
  `-[UIManager updateChestUI]`. `hideAnyHideableUI` hides the panel but leaves the blockhead at the chest:
  `stopAllActions` ends the visit, and a new action queued in the frame of a bare `stopInteracting` was refused.
- The game opens its pause menu after less than a minute without touches (`World.pauseIdleTimer`); agent commands are
  not touches, so `Agent::frame` calls `resetPauseIdleTimer` every 120 frames. `Blockhead.paused` is true in that menu
  (`game_paused` in `status`); `pauseResumeButtonTapped` leaves it.
- Remove (the menu's button, `-[World removeDynamicObjectTappedAtDynamicObject:withBlockhead:]`) is a queued dig
  (interaction 1) that names the object in `interactionObjectID`; boats, train cars, signs and paintings have numbers
  of their own there (18, 22, 23, 7), which `remove` does not use yet.
- A tap on an animal queues `-[Blockhead goalInteractionForNPCChaseForNPC:withItemType:]`'s interaction (10 = strike)
  at the animal's tile with its `uniqueID` as `interactionObjectID`; the blockhead then follows it, also up a tree.
  `-[NPC healthFraction]` is its health. `dropInventoryItemsAtIndex:subIndex:count:ignoreFreeblocks:` needs the last
  argument set, or the blockhead picks the items up again at once.
- Ladders, doors, windows, torches, fire, eggs, rails, trees and plants are dynamic objects, not tile data: the tile
  reads as air. `-[DynamicWorld objectOfType:atPos:]` finds one by its `objectType` number (the tables `PLACED` and
  `GROWING` in `agent.rs`; read from each class's `objectType` method); trees and plants sit at the tile they grow
  from. `freeblockCreationItemType` is the item a placed thing gives back. Clothing is put on by
  `useCurrentItemIfPossible` (the Wear button calls it), which moves it into slot 0's sub items.
- A `CraftableItem`'s word 18 is how many of its 8 source slots count; the rest is left over (expert mode's gems).
  The portal's `blockhead` entry is priced by `-[CraftUI updateBlockheadCraftableItem]`, which writes into the
  portal's own list (`CraftUI.craftableItems` is that pointer; `price_blockhead` lends it for the call). The warp
  itself is `-[NewBlockheadUI setWorkbench:blockhead:craftableItemObject:]` (picks name and look) then
  `craftButton:` on `[uiManager addBlockheadUI]`; the game refuses by itself when the price is not carried and
  makes the new blockhead the active one. `teleport here` is `-[World teleportToWorkbench:withBlockhead:
  craftableItemObject:]`; `-[WorldUI setActiveBlockhead:dontFollow:]` switches the played blockhead. A portal's
  `type` is 1.
- A level's item array has no end mark but its upgrade entry (item 132): the portal's levels follow each other in
  memory, so a walk to the next zero item read the next level too (two "amethyst pickaxe", no sapphire upgrade).
- Wear is `InventoryItem.dataA`, 0 to 16384 (`-[Blockhead usageMultiplierForFirstItemOfType:]` = 1 - dataA/16384);
  food uses `dataA`/`dataB` for other things. The camera rules for several blockheads are `aim_camera`.
- `-[World craftItem:atWorkbench:withBlockhead:count:]` queues the action on `[dynamicWorld activeBlockhead]`,
  not on the blockhead it is given: `craft` switches the played blockhead first. Dynamic objects exist only in
  loaded macro blocks (around blockheads and the camera): `view` = `setFollowingBlockhead:0` + `-[World
  setTranslation:]` (a `Vector2` in tiles) makes a far portal answer `workbenchAtPos:` a few seconds later.
- Boats and train cars are in no tile: `-[DynamicWorld checkForBoatUnderTap:]` / `checkForTrainCarUnderTap:` (a
  `Vector2`, tile + 0.5) find them. A tap boards with a queued action (interaction 17 boat, 21 train car, path
  type 4, the vehicle's id). The ride is steered by `World.moveLeftRightFraction`/`moveUpDownFraction` (-1..1,
  what `acceleration:` makes of the accelerometer), read for the played blockhead: `steer` writes them every
  frame until its time is up (`Agent::keep_tilt`), after any other accelerometer feed of that frame.
- Fuel: `-[Workbench requiresFuel]`, `fuelCount` (the panel stops at 10), `fuelItems`/`fuelItemCount` (an int
  array). The panel's buttons (`-[AddFuelUI fuelButton:]`) call `addToFuelForItem:` and the blockhead's
  `subtractItemsFromInventoryOfType:count:`; `fuel` does the same. An empty burner leaves the craft waiting
  (`crafting` stays true) with the notice "... IS OUT OF FUEL.".
- The green or red of a tap's highlight is `-[Blockhead goodOrBadInteractionForAction:]`: it returns a struct
  (`{InteractionTestResult=iiSS}`, first word 1 right tool, -1 wrong, 0 no difference), so its code is called with
  the place for the answer first (`methodForSelector:`, then out, self, selector, action). The `Action` to ask about
  another item comes from `initWithGoalPos:...interactionItem:itemIndex:itemSubIndex:interactionObjectID:...`; its
  64-bit object id sits at an even stack word, so one word of padding goes before it.
- An action keeps the item held when it was queued (the last object of its stack, `interactionItemIndex`,
  `interactionItemSubIndex`) and the blockhead takes it up for that action. `dig` therefore holds the right
  carried tool, queues and holds the old item again. Setting the three on a queued action by hand made the game
  drop the action when its turn came.
- A tile's byte 1 is its back wall's block (0 or 2: none); naming it is `itemTypeFromTile...` on a tile that holds
  only that byte. `tileIsTree`/`tileIsTreeTrunk` tell leaves and trunks, whose items are what they drop.
- A crafting blockhead's bench is `Blockhead.interactionWorkbench`; `-[Workbench currentlyCraftingItemType]`,
  `fractionComplete`, `totalItemsLeftToCraft` are its progress bar and `craftingItemObject`'s `craftableItem` (a
  struct return) the recipe. The Complete button is `[workbench hurryCompletion:cost]` with the cost of
  `hurryCostForCraftTimeRemaining:totalCraftTime:` (the Blockhead methods of those names are for trade missions).
- Popups are Java views: a `UIAlertView` is `Vm::dialog_alert`, the tutorial kind is built from plain views
  (`Vm::shown_texts`). `Vm::control_screen_pos` + `ui_touch` (begin, end) press a button from the frame hook.
  `-[Blockhead moveInventoryItemsFromIndex:fromSubIndex:toIndex:toSubIndex:count:]` is the inventory drag (sub
  index -1 outside a basket; its answer is no count), `meditateIfPossible` the Meditate button.
- A door is a dynamic object (type 20) at its bottom tile; both its tiles carry 70 (trapdoor 75) in byte 0xc and,
  while it is shut, the back wall's block as their block. The sleep panel's Complete button is
  `[[uiManager sleepProgressUI] completeButton:]`: it prices and pays by itself, for the blockhead on screen.
- Trade portal: the panel is `[uiManager tradePortalUI]` (`tradePortal` set while a blockhead uses one). Its
  `scrollingList` holds only the rows (`TradePortalItem`) of the tab `updateCategory:` chose, rebuilt after every
  deal; a row's `buySellButton`/`buyStackButton` (nil = not offered) carry `itemType`, `listedCount`,
  `listedPrice`, and `-[ScrollingListTradePortal buySellButton:]` is the tap. Buying takes the coins at once and
  gives the items a moment later, selling the other way round. `setWorkbenchChoiceUIOption:1` then
  `setTradePortal:blockhead:` turns the panel to Sell. Upgrade = `takeItemsFromBlockheadForUpgradeToNextLevel`
  then `upgradeToNextLevel`. Presses on top of a deal that has not settled crashed the game ("Error trying to
  subtract items to sell", then a write to 0x1000): `keep_dealing` presses one deal a frame at most, once the coins
  and the items have both changed (1,230 deals in seven minutes then cost about 40 MB and no crash).
- `-[Sign setText:]` and `-[TrainStation setText:]` are what the text prompt ends in (they redraw and tell the
  world). The prompt of a new sign (`-[UIManager displaySignUIForSign:]`, a `BlockTextPromptAlertView`) is no
  alert `popup` sees; the blockhead's placing action waits for it until `stopAllActions`.
- Paintings: the game's menu scales a picked photo to the painting's pixels (items 212 to 220: 96, 64 or 32 a
  side, the short side of a landscape or portrait three quarters of that) and orders a
  `PaintingCraftableItemObject` (`initWithCraftableItem:imageData:outputImageData:`, both PNG data). The painting
  shows `outputImageData`, which the menu leaves nil (a painting ordered that way is blank), so `paint` fills both
  with the picture of `picture.rs`. A recipe's "pigment" is item 106: `countOfInventoryItemsOfType:` counts any
  pigment for it, but the workbench's `subtractItemsFromInventoryOfType:count:dataB:` takes only the very item, so
  the order names the carried pigment's own item; otherwise the workbench drops the other sources and gives up.
- A rail's `currentConfiguration` is its shape (`-[Rail updateRailConfiguration]`): 5/2 a slope up to the east/west
  (the next tile that way is solid, or a rail lies one up), 7/4 the same with a level rail on the other side, the
  rest level. Tile byte 0xb is 98 where a rail lies. A car that leaves a track's end becomes a dropped item.
- `-[UIManager hideSleepUIForBlockhead:]` (a sleeper woke) puts `blockheadUI` on the screen with that blockhead;
  it stayed over the picture until a `close`. `Scene::hide_panels_of_the_woken` hides it (`setDisplayed:`) for
  the blockheads `sleep` put to bed, for two seconds of frames after each woke.
- Time crystals are no inventory item: `[[CrystalManager instance] amount]` is the count on the screen, and
  `-[World craftItem:atWorkbench:withBlockhead:count:]` takes a recipe's crystals from it by itself.
- What the screen tells a player: `-[World currentTipText]` is the line at the top (`[TipManager instance]`'s
  `currentTip`; `updateTipForBlockhead:severityLevel:` writes the "moving slowly because ..." messages from the worst
  of `environmentLight`/`environmentTemperature`/`environmentExposure`, light below 0.1 = "can't see").
  `-[World timeOfDayFraction]` is low at night. `freeBlocksAtPos:` gives the dropped items of a tile and
  `checkForHarmableDynamicObjectUnderTap:ignoreLocalBlockheads:ignoreAllBlockheads:` (tile x+0.5, y+0.5) the animal there.

## Frame watchdog (hang reports)
- Play mode logs `[hang]` lines when no frame was presented for 10 s (`bhpc-run/src/hang.rs`): every guest thread's
  last place from `bhpc_bionic::spots` (waiting in a scheduler wait, left one = host code, or running guest code at a
  slice boundary after a request), each with a symbolised backtrace; repeated every 20 s up to 3 times, then
  `[hang] frames came back` if they do. Minimised windows and loading do not count. `BHPC_HANG_WATCH=0` turns it off.
- A thread stuck in host code shows as "not seen since it left ...", followed by `now in host function X (call N)`
  (`bhpc_cpu::hostspot`, set by every thunk call; the same N in two reports = the same call) and, in the frame path,
  `step: ...` from `hostspot::note`. A driver call there (`glDrawArrays`, `eglSwapBuffers`) means the driver spins.
