use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};

use crate::agentctl::{
    port_from_args, Client, Command, Inbox, Report, Server, Session, DEFAULT_PORT, MAX_COUNT, MAX_RADIUS,
};

/// A stand-in for the game: answers the commands of a [`Server`] from a thread, as the frame hook does.
pub(crate) struct FakeGame {
    pub(crate) port: u16,
    busy: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeGame {
    pub(crate) fn start() -> FakeGame {
        let server = Server::start(0, Duration::from_secs(5)).unwrap();
        let port = server.port();
        let (busy, stop) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicBool::new(false)));
        let (busy_in, stop_in) = (busy.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !stop_in.load(Ordering::Relaxed) {
                server.inbox().serve(|command| FakeGame::answer(command, &busy_in));
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        FakeGame { port, busy, stop, thread: Some(thread) }
    }

    /// The next `polls` status answers say the blockhead is busy.
    pub(crate) fn keep_busy(&self, polls: u32) {
        self.busy.store(polls, Ordering::Relaxed);
    }

    fn answer(command: &Command, busy: &AtomicU32) -> Result<Value, String> {
        if let Some(who) = command.who().filter(|w| *w != "JULIA") {
            return Err(format!("no blockhead is called {who}"));
        }
        Ok(match command {
            Command::Blockheads => json!({ "blockheads": [{ "name": "JULIA" }] }),
            Command::Status { .. } => {
                let left = busy.load(Ordering::Relaxed);
                busy.store(left.saturating_sub(1), Ordering::Relaxed);
                json!({ "name": "JULIA", "idle": left == 0 })
            }
            Command::Look { radius, .. } => json!({
                "name": "JULIA", "x": 10, "y": 20, "left": 9, "top": 21, "note": format!("radius {radius}"),
                "rows": ["..a", "a@a", "bbb"],
                "legend": { ".": "air", "a": "dirt" },
                "objects": [{ "kind": "Chest", "x": 9, "y": 20 }],
            }),
            Command::Inventory { .. } => json!({ "slots": [] }),
            Command::Go { x, y, .. }
            | Command::Act { x, y, .. }
            | Command::Remove { x, y, .. }
            | Command::Attack { x, y, .. } => {
                json!({ "queued": true, "x": x, "y": y })
            }
            Command::Select { slot, inside, .. } => json!({ "selected_slot": slot, "inside": inside }),
            Command::Use { .. } | Command::Stop { .. } | Command::Wake { .. } => json!({ "idle": true }),
            Command::Sleep { .. } => json!({ "asleep": true }),
            Command::Follow { .. } | Command::Resume { .. } | Command::Close { .. } => json!({ "game_paused": false }),
            Command::Recipes { x, .. } => json!({ "workbench": "portal", "recipes": [], "x": x }),
            Command::Craft { item, count, .. } => json!({ "crafting": format!("item {item}"), "times": count }),
            Command::Fuel { item, count, .. } => json!({ "added": count, "fuel": format!("item {item}") }),
            Command::View { x, y, .. } => json!({ "viewing": [x, y] }),
            Command::Ride { x, y, .. } => json!({ "queued": true, "boarding": [x, y] }),
            Command::Steer { lean, seconds, .. } => json!({ "steering": lean.word(), "seconds": seconds }),
            Command::Chest { at, .. } => json!({ "chest": "chest", "at": format!("{at:?}"), "contents": [] }),
            Command::Put { slot, inside, count, .. } => json!({ "put": format!("{slot} {inside:?} {count:?}") }),
            Command::Take { slot, count, .. } => json!({ "took": format!("{slot} {count:?}") }),
            Command::Drop { slot, inside, count, .. } => json!({ "dropped": format!("{slot} {inside:?} {count:?}") }),
            Command::Do { action, args, .. } => json!({ "did": action, "with": args }),
        })
    }
}

impl Drop for FakeGame {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

/// A port where one connection gets `reply` (after its first line) and is then closed.
fn scripted(reply: &'static str) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
        stream.write_all(reply.as_bytes()).unwrap();
    });
    port
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port()
}

fn s(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

#[test]
fn the_port_is_the_default_unless_given() {
    assert_eq!(port_from_args(&s(&["--agent"])), DEFAULT_PORT);
    assert_eq!(port_from_args(&s(&["--agent", "--agent-port", "5000"])), 5000);
    assert_eq!(port_from_args(&s(&["--agent-port", "nope"])), DEFAULT_PORT);
    assert_eq!(port_from_args(&s(&["--agent-port"])), DEFAULT_PORT);
}

#[test]
fn commands_survive_the_trip_through_json() {
    let who = Some("JULIA".to_string());
    let all = [
        Command::Blockheads,
        Command::Status { who: None },
        Command::Look { who: who.clone(), radius: 5 },
        Command::Inventory { who: who.clone() },
        Command::Go { who: None, x: 11325, y: 521 },
        Command::Act { who: who.clone(), x: -3, y: 4 },
        Command::Remove { who: who.clone(), x: 7, y: -2 },
        Command::Attack { who: None, x: 8, y: 9 },
        Command::Select { who: who.clone(), slot: 2, inside: None },
        Command::Select { who: None, slot: 3, inside: Some(1) },
        Command::Use { who: who.clone() },
        Command::Stop { who: who.clone() },
        Command::Sleep { who: who.clone() },
        Command::Wake { who: None },
        Command::Follow { who: who.clone() },
        Command::Resume { who: None },
        Command::Close { who: who.clone() },
        Command::Recipes { who: None, x: 5, y: 6 },
        Command::Craft { who: who.clone(), x: 5, y: 6, item: 2, count: 4 },
        Command::Fuel { who: None, x: 5, y: 6, item: 1, count: 3 },
        Command::View { who: None, x: 5, y: -6 },
        Command::Ride { who: who.clone(), x: 5, y: 6 },
        Command::Steer { who: None, lean: crate::agentctl::Lean::Down, seconds: 4 },
        Command::Chest { who: who.clone(), at: None },
        Command::Chest { who: None, at: Some((5, -6)) },
        Command::Put { who: who.clone(), slot: 4, inside: None, count: None },
        Command::Put { who: None, slot: 3, inside: Some(1), count: Some(10) },
        Command::Take { who: None, slot: 0, count: None },
        Command::Take { who: who.clone(), slot: 15, count: Some(2) },
        Command::Drop { who: None, slot: 6, inside: None, count: None },
        Command::Drop { who: who.clone(), slot: 1, inside: Some(3), count: Some(2) },
        Command::Do { who: None, action: "popup".to_string(), args: Vec::new() },
        Command::Do { who: who.clone(), action: "press".to_string(), args: vec!["NOT NOW".to_string()] },
    ];
    for command in all {
        let json = command.to_json();
        assert_eq!(Command::from_json(&json), Ok(command.clone()), "{json}");
        assert_eq!(command.who(), json.get("blockhead").and_then(Value::as_str));
    }
}

#[test]
fn bad_requests_say_what_is_wrong() {
    let err = |v: Value| Command::from_json(&v).unwrap_err();
    assert!(err(json!({})).contains("no \"cmd\""));
    assert!(err(json!({ "cmd": "fly" })).contains("unknown command \"fly\""));
    assert!(err(json!({ "cmd": "go", "x": 1 })).contains("whole number \"y\""));
    assert!(err(json!({ "cmd": "go", "x": 1.5, "y": 2 })).contains("whole number \"x\""));
    assert!(err(json!({ "cmd": "go", "x": 5_000_000_000_i64, "y": 2 })).contains("\"x\""));
    assert!(err(json!({ "cmd": "select", "slot": -1 })).contains("\"slot\""));
    assert!(err(json!({ "cmd": "craft", "x": 1, "y": 2 })).contains("\"item\""));
    assert!(err(json!({ "cmd": "recipes", "x": 1 })).contains("\"y\""));
    assert!(err(json!({ "cmd": "chest", "x": 1 })).contains("\"y\""));
    assert!(err(json!({ "cmd": "chest", "y": 1 })).contains("\"x\""));
    assert!(err(json!({ "cmd": "put" })).contains("\"slot\""));
    assert!(err(json!({ "cmd": "take", "slot": "first" })).contains("\"slot\""));
    assert!(err(json!({ "cmd": "do" })).contains("\"action\""));
    assert!(err(json!({ "cmd": "do", "action": "" })).contains("\"action\""));
    let numbered = Command::from_json(&json!({ "cmd": "do", "action": "move", "args": [3, "to", 5] })).unwrap();
    let words = vec!["3".to_string(), "to".to_string(), "5".to_string()];
    assert_eq!(numbered, Command::Do { who: None, action: "move".to_string(), args: words });
}

#[test]
fn steering_needs_a_direction_and_limits_its_time() {
    use crate::agentctl::Lean;
    let command = |v: Value| Command::from_json(&v);
    let left = command(json!({ "cmd": "steer", "direction": "left" })).unwrap();
    assert_eq!(left, Command::Steer { who: None, lean: Lean::Left, seconds: 3 });
    let off = command(json!({ "cmd": "steer", "direction": "off", "seconds": 500 })).unwrap();
    assert_eq!(off, Command::Steer { who: None, lean: Lean::Off, seconds: 30 });
    assert!(command(json!({ "cmd": "steer", "direction": "north" })).unwrap_err().contains("left, right"));
    assert!(command(json!({ "cmd": "steer" })).is_err());
    assert!(left.orders());
}

#[test]
fn only_orders_move_the_camera() {
    let command = |v: Value| Command::from_json(&v).unwrap();
    assert!(command(json!({ "cmd": "go", "x": 1, "y": 2 })).orders());
    assert!(command(json!({ "cmd": "drop", "slot": 1 })).orders());
    assert!(!command(json!({ "cmd": "status" })).orders());
    assert!(!command(json!({ "cmd": "sleep" })).orders());
}

#[test]
fn craft_counts_and_basket_places_have_limits() {
    let craft = |v: Value| Command::from_json(&v).unwrap();
    let one = craft(json!({ "cmd": "craft", "x": 1, "y": 2, "item": 0 }));
    assert_eq!(one, Command::Craft { who: None, x: 1, y: 2, item: 0, count: 1 });
    let many = craft(json!({ "cmd": "craft", "x": 1, "y": 2, "item": 0, "count": 5000 }));
    assert_eq!(many, Command::Craft { who: None, x: 1, y: 2, item: 0, count: MAX_COUNT });
    let fed = craft(json!({ "cmd": "fuel", "x": 1, "y": 2, "item": 2 }));
    assert_eq!(fed, Command::Fuel { who: None, x: 1, y: 2, item: 2, count: 1 });
    let far = craft(json!({ "cmd": "select", "slot": 3, "inside": 9000 }));
    assert_eq!(far, Command::Select { who: None, slot: 3, inside: Some(255) });
    let all = craft(json!({ "cmd": "put", "slot": 2 }));
    assert_eq!(all, Command::Put { who: None, slot: 2, inside: None, count: None });
    let lots = craft(json!({ "cmd": "take", "slot": 2, "count": 5000 }));
    assert_eq!(lots, Command::Take { who: None, slot: 2, count: Some(MAX_COUNT) });
    let none = craft(json!({ "cmd": "put", "slot": 2, "count": 0, "inside": 1 }));
    assert_eq!(none, Command::Put { who: None, slot: 2, inside: Some(1), count: Some(1) });
}

#[test]
fn the_look_radius_has_a_default_and_limits() {
    let radius = |v: Value| match Command::from_json(&v) {
        Ok(Command::Look { radius, .. }) => radius,
        other => panic!("{other:?}"),
    };
    assert_eq!(radius(json!({ "cmd": "look" })), 8);
    assert_eq!(radius(json!({ "cmd": "look", "radius": 0 })), 1);
    assert_eq!(radius(json!({ "cmd": "look", "radius": 1000 })), MAX_RADIUS);
}

#[test]
fn a_command_nobody_serves_in_time_is_dropped() {
    let inbox = Inbox::default();
    let late = inbox.submit(Command::Blockheads, Duration::from_millis(20)).unwrap_err();
    assert!(late.contains("did not answer"), "{late}");
    let mut ran = 0;
    inbox.serve(|_| {
        ran += 1;
        Ok(Value::Null)
    });
    assert_eq!(ran, 0, "an expired command must not run later");
}

#[test]
fn the_game_answers_over_the_socket() {
    let game = FakeGame::start();
    let mut client = Client::connect(game.port).unwrap();
    let went = client.request(&Command::Go { who: None, x: 3, y: 4 }).unwrap();
    assert_eq!(went, json!({ "queued": true, "x": 3, "y": 4 }));
    let refused = client.request(&Command::Status { who: Some("NOBODY".into()) }).unwrap_err();
    assert_eq!(refused, "no blockhead is called NOBODY");

    let mut raw = TcpStream::connect((Ipv4Addr::LOCALHOST, game.port)).unwrap();
    raw.write_all(b"this is not json\n{\"cmd\":\"fly\"}\n").unwrap();
    let mut lines = BufReader::new(raw).lines();
    let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(first["ok"], false);
    assert!(first["error"].as_str().unwrap().contains("not JSON"), "{first}");
    let second: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert!(second["error"].as_str().unwrap().contains("unknown command"), "{second}");
}

#[test]
fn a_client_without_a_game_says_so() {
    let port = free_port();
    let Err(e) = Client::connect(port) else { panic!("connected to nothing") };
    assert!(e.contains(&format!("port {port}")) && e.contains("AI control"), "{e}");
    let Err(e) = Session::open(port) else { panic!("opened a session with nothing") };
    assert!(e.contains("no game is listening"), "{e}");
}

#[test]
fn odd_answers_are_errors_or_empty() {
    let mut closed = Client::connect(scripted("")).unwrap();
    assert_eq!(closed.request(&Command::Blockheads).unwrap_err(), "the game closed the connection");
    let mut vague = Client::connect(scripted("{\"ok\":false}\n")).unwrap();
    assert_eq!(vague.request(&Command::Blockheads).unwrap_err(), "refused");
    let mut bare = Client::connect(scripted("{\"ok\":true}\n")).unwrap();
    assert_eq!(bare.request(&Command::Blockheads).unwrap(), Value::Null);
}

#[test]
fn waiting_ends_when_the_blockhead_is_idle_or_time_is_up() {
    let game = FakeGame::start();
    let mut client = Client::connect(game.port).unwrap();
    game.keep_busy(3);
    let done = client.wait_idle(Some("JULIA"), Duration::from_secs(10), Duration::from_millis(1)).unwrap();
    assert_eq!(done["idle"], true);
    game.keep_busy(u32::MAX);
    let still = client.wait_idle(None, Duration::from_millis(30), Duration::from_millis(5)).unwrap();
    assert_eq!(still["idle"], false);
    assert!(client.wait_idle(Some("NOBODY"), Duration::from_secs(1), Duration::from_millis(1)).is_err());
}

#[test]
fn a_look_is_reported_as_a_map() {
    let look = json!({
        "name": "JULIA", "x": 10, "y": 20, "left": 9, "top": 21,
        "rows": ["..a", "a@a", "bbb"],
        "legend": { ".": "air", "a": "dirt" },
        "objects": [{ "kind": "Chest", "x": 9, "y": 20 }],
        "dropped": [{ "item": "flint", "count": 2, "x": 11, "y": 19 }],
        "creatures": [{ "kind": "dodo", "x": 11, "y": 21 }],
        "plants": [{ "kind": "pine tree", "x": 12, "y": 20, "height": 7 }],
        "tracks": [{ "west_end": { "x": 9, "y": 19 }, "east_end": { "x": 11, "y": 19 }, "rails": 3 }],
    });
    let text = Report(&look).text();
    assert!(text.starts_with("JULIA is at x=10 y=20. Columns run from x=9 to x=11;"), "{text}");
    assert!(text.contains("\n    21 ..a\n    20 a@a\n    19 bbb\n"), "{text}");
    assert!(text.contains("Legend: . = air, a = dirt\n"), "{text}");
    assert!(text.contains("objects: [{\"kind\":\"Chest\""), "{text}");
    assert!(text.contains("dropped: [{\"count\":2,\"item\":\"flint\""), "{text}");
    assert!(text.contains("creatures: [{\"kind\":\"dodo\""), "{text}");
    assert!(text.contains("plants: [{\"height\":7,\"kind\":\"pine tree\""), "{text}");
    assert!(text.contains("tracks: [{\"east_end\":{\"x\":11,\"y\":19},\"rails\":3"), "{text}");
    let bare = Report(&json!({ "rows": [] })).text();
    assert!(bare.starts_with("? is at x=0 y=0.") && bare.contains("Legend: \n"), "{bare}");
    assert_eq!(Report(&json!({ "queued": true })).text(), "{\n  \"queued\": true\n}\n");
}

#[test]
fn a_session_runs_a_command_and_waits_when_asked() {
    let game = FakeGame::start();
    let mut session = Session::open(game.port).unwrap().with_pause(Duration::from_millis(1));
    let plain = session.perform(&json!({ "cmd": "go", "x": 1, "y": 2 })).unwrap();
    assert!(plain.contains("\"queued\": true") && !plain.contains("idle"), "{plain}");
    game.keep_busy(2);
    let waited = session.perform(&json!({ "cmd": "act", "x": 1, "y": 2, "wait_seconds": 10 })).unwrap();
    assert!(waited.contains("\"queued\": true") && waited.contains("\"idle\": true"), "{waited}");
    let only = session.perform(&json!({ "cmd": "wait", "blockhead": "JULIA" })).unwrap();
    assert!(only.contains("\"idle\": true") && !only.contains("queued"), "{only}");
    assert!(session.perform(&json!({ "cmd": "fly" })).unwrap_err().contains("unknown command"));
    assert!(session.perform(&json!({ "cmd": "look" })).unwrap().contains("Legend:"));
}
