//! Agent control: a local command channel through which another program (the `bhpc-run agent` CLI, an MCP client)
//! steers a blockhead of the running game.
//!
//! The game listens on a loopback TCP port ([`Server`]) and speaks one JSON object per line. A request is
//! `{"cmd": "go", "blockhead": "JULIA", "x": 11325, "y": 521}`; the answer is `{"ok": true, "result": ...}` or
//! `{"ok": false, "error": "..."}`. Connection threads only queue the [`Command`]s ([`Inbox`]): the game runs them
//! on its main thread, once per frame, where its own taps run too.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

pub const DEFAULT_PORT: u16 = 47651;
pub const DEFAULT_RADIUS: u32 = 8;
pub const MAX_RADIUS: u32 = 24;
pub const MAX_COUNT: u32 = 99;
const MAX_WAIT: u64 = 600;

/// The port of `--agent-port N`, else the default one.
pub fn port_from_args(args: &[String]) -> u16 {
    let given = args.iter().position(|a| a == "--agent-port").and_then(|i| args.get(i + 1));
    given.and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT)
}

/// One thing the game is asked to do or tell. `who` names a blockhead; without it the one being played is meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Blockheads,
    Status {
        who: Option<String>,
    },
    Look {
        who: Option<String>,
        radius: u32,
    },
    Inventory {
        who: Option<String>,
    },
    Go {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Act {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Remove {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Attack {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Select {
        who: Option<String>,
        slot: u32,
        inside: Option<u32>,
    },
    Use {
        who: Option<String>,
    },
    Stop {
        who: Option<String>,
    },
    Sleep {
        who: Option<String>,
    },
    Wake {
        who: Option<String>,
    },
    Follow {
        who: Option<String>,
    },
    Resume {
        who: Option<String>,
    },
    Close {
        who: Option<String>,
    },
    Recipes {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Craft {
        who: Option<String>,
        x: i32,
        y: i32,
        item: u32,
        count: u32,
    },
    Fuel {
        who: Option<String>,
        x: i32,
        y: i32,
        item: u32,
        count: u32,
    },
    View {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Ride {
        who: Option<String>,
        x: i32,
        y: i32,
    },
    Steer {
        who: Option<String>,
        lean: Lean,
        seconds: u32,
    },
    Chest {
        who: Option<String>,
        at: Option<(i32, i32)>,
    },
    Put {
        who: Option<String>,
        slot: u32,
        inside: Option<u32>,
        count: Option<u32>,
    },
    Take {
        who: Option<String>,
        slot: u32,
        count: Option<u32>,
    },
    Drop {
        who: Option<String>,
        slot: u32,
        inside: Option<u32>,
        count: Option<u32>,
    },
    /// One of the rarer things a player does in panels and popups, by name, with its words.
    Do {
        who: Option<String>,
        action: String,
        args: Vec<String>,
    },
}

struct Fields<'a> {
    name: &'a str,
    object: &'a Value,
}

impl Fields<'_> {
    fn who(&self) -> Option<String> {
        self.object.get("blockhead").and_then(Value::as_str).map(str::to_string)
    }

    fn number<T: TryFrom<i64>>(&self, key: &str) -> Result<T, String> {
        let n = self.object.get(key).and_then(Value::as_i64);
        n.and_then(|n| T::try_from(n).ok()).ok_or(format!("\"{}\" needs a whole number \"{key}\"", self.name))
    }

    fn inside(&self) -> Option<u32> {
        self.object.get("inside").and_then(Value::as_u64).map(|place| place.min(u64::from(u8::MAX)) as u32)
    }

    fn amount(&self) -> Option<u32> {
        self.object.get("count").and_then(Value::as_u64).map(|n| n.clamp(1, u64::from(MAX_COUNT)) as u32)
    }

    fn action(&self) -> Result<String, String> {
        let word = self.object.get("action").and_then(Value::as_str).filter(|word| !word.is_empty());
        word.map(str::to_string).ok_or(format!("\"{}\" needs an \"action\"", self.name))
    }

    fn args(&self) -> Vec<String> {
        let given = self.object.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
        given.iter().map(|word| word.as_str().map_or(word.to_string(), str::to_string)).collect()
    }

    fn tile(&self) -> Result<Option<(i32, i32)>, String> {
        if self.object.get("x").is_none() && self.object.get("y").is_none() {
            return Ok(None);
        }
        Ok(Some((self.number("x")?, self.number("y")?)))
    }

    fn lean(&self) -> Result<Lean, String> {
        let word = self.object.get("direction").and_then(Value::as_str).unwrap_or_default();
        Lean::parse(word).ok_or(format!("{} needs a \"direction\": left, right, up, down, stop or off", self.name))
    }

    fn seconds(&self) -> u32 {
        let seconds = self.object.get("seconds").and_then(Value::as_u64).unwrap_or(u64::from(STEER_SECONDS));
        seconds.clamp(1, u64::from(MOST_STEER_SECONDS)) as u32
    }

    fn radius(&self) -> u32 {
        let r = self.object.get("radius").and_then(Value::as_u64).unwrap_or(u64::from(DEFAULT_RADIUS));
        r.clamp(1, u64::from(MAX_RADIUS)) as u32
    }
}

/// Which way a riding blockhead leans its boat, car or mount (a phone player tilts the device), or `Off` to get off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lean {
    Left,
    Right,
    Up,
    Down,
    Stop,
    Off,
}

impl Lean {
    const WORDS: [&'static str; 6] = ["left", "right", "up", "down", "stop", "off"];
    const ALL: [Lean; 6] = [Lean::Left, Lean::Right, Lean::Up, Lean::Down, Lean::Stop, Lean::Off];

    pub fn parse(word: &str) -> Option<Lean> {
        Self::WORDS.iter().position(|known| *known == word).map(|at| Self::ALL[at])
    }

    pub fn word(self) -> &'static str {
        Self::WORDS[self as usize]
    }
}

/// How long a lean is held when the caller names no time, and the longest it may ask for.
const STEER_SECONDS: u32 = 3;
const MOST_STEER_SECONDS: u32 = 30;

impl Command {
    pub fn from_json(object: &Value) -> Result<Command, String> {
        let name = object.get("cmd").and_then(Value::as_str).ok_or("the request has no \"cmd\"")?;
        let f = Fields { name, object };
        Ok(match name {
            "blockheads" => Command::Blockheads,
            "status" => Command::Status { who: f.who() },
            "look" => Command::Look { who: f.who(), radius: f.radius() },
            "inventory" => Command::Inventory { who: f.who() },
            "go" => Command::Go { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "view" => Command::View { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "ride" => Command::Ride { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "steer" => Command::Steer { who: f.who(), lean: f.lean()?, seconds: f.seconds() },
            "act" => Command::Act { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "remove" => Command::Remove { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "attack" => Command::Attack { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "select" => Command::Select { who: f.who(), slot: f.number("slot")?, inside: f.inside() },
            "use" => Command::Use { who: f.who() },
            "stop" => Command::Stop { who: f.who() },
            "sleep" => Command::Sleep { who: f.who() },
            "wake" => Command::Wake { who: f.who() },
            "follow" => Command::Follow { who: f.who() },
            "resume" => Command::Resume { who: f.who() },
            "close" => Command::Close { who: f.who() },
            "recipes" => Command::Recipes { who: f.who(), x: f.number("x")?, y: f.number("y")? },
            "craft" => Command::Craft {
                who: f.who(),
                x: f.number("x")?,
                y: f.number("y")?,
                item: f.number("item")?,
                count: f.amount().unwrap_or(1),
            },
            "fuel" => Command::Fuel {
                who: f.who(),
                x: f.number("x")?,
                y: f.number("y")?,
                item: f.number("item")?,
                count: f.amount().unwrap_or(1),
            },
            "chest" => Command::Chest { who: f.who(), at: f.tile()? },
            "put" => Command::Put { who: f.who(), slot: f.number("slot")?, inside: f.inside(), count: f.amount() },
            "take" => Command::Take { who: f.who(), slot: f.number("slot")?, count: f.amount() },
            "drop" => Command::Drop { who: f.who(), slot: f.number("slot")?, inside: f.inside(), count: f.amount() },
            "do" => Command::Do { who: f.who(), action: f.action()?, args: f.args() },
            other => return Err(format!("unknown command \"{other}\"")),
        })
    }

    pub fn to_json(&self) -> Value {
        let (name, who, mut object) = match self {
            Command::Blockheads => ("blockheads", &None, json!({})),
            Command::Status { who } => ("status", who, json!({})),
            Command::Look { who, radius } => ("look", who, json!({ "radius": radius })),
            Command::Inventory { who } => ("inventory", who, json!({})),
            Command::Go { who, x, y } => ("go", who, json!({ "x": x, "y": y })),
            Command::View { who, x, y } => ("view", who, json!({ "x": x, "y": y })),
            Command::Ride { who, x, y } => ("ride", who, json!({ "x": x, "y": y })),
            Command::Steer { who, lean, seconds } => {
                ("steer", who, json!({ "direction": lean.word(), "seconds": seconds }))
            }
            Command::Act { who, x, y } => ("act", who, json!({ "x": x, "y": y })),
            Command::Remove { who, x, y } => ("remove", who, json!({ "x": x, "y": y })),
            Command::Attack { who, x, y } => ("attack", who, json!({ "x": x, "y": y })),
            Command::Select { who, slot, inside: None } => ("select", who, json!({ "slot": slot })),
            Command::Select { who, slot, inside: Some(place) } => {
                ("select", who, json!({ "slot": slot, "inside": place }))
            }
            Command::Use { who } => ("use", who, json!({})),
            Command::Stop { who } => ("stop", who, json!({})),
            Command::Sleep { who } => ("sleep", who, json!({})),
            Command::Wake { who } => ("wake", who, json!({})),
            Command::Follow { who } => ("follow", who, json!({})),
            Command::Resume { who } => ("resume", who, json!({})),
            Command::Close { who } => ("close", who, json!({})),
            Command::Recipes { who, x, y } => ("recipes", who, json!({ "x": x, "y": y })),
            Command::Craft { who, x, y, item, count } => {
                ("craft", who, json!({ "x": x, "y": y, "item": item, "count": count }))
            }
            Command::Fuel { who, x, y, item, count } => {
                ("fuel", who, json!({ "x": x, "y": y, "item": item, "count": count }))
            }
            Command::Chest { who, at: None } => ("chest", who, json!({})),
            Command::Chest { who, at: Some((x, y)) } => ("chest", who, json!({ "x": x, "y": y })),
            Command::Put { who, slot, inside, count } => {
                ("put", who, json!({ "slot": slot, "inside": inside, "count": count }))
            }
            Command::Take { who, slot, count } => ("take", who, json!({ "slot": slot, "count": count })),
            Command::Drop { who, slot, inside, count } => {
                ("drop", who, json!({ "slot": slot, "inside": inside, "count": count }))
            }
            Command::Do { who, action, args } => ("do", who, json!({ "action": action, "args": args })),
        };
        object["cmd"] = json!(name);
        if let Some(who) = who {
            object["blockhead"] = json!(who);
        }
        object
    }

    /// Whether the command gives the blockhead something to do: what a camera should then show.
    pub fn orders(&self) -> bool {
        matches!(
            self,
            Command::Go { .. }
                | Command::Act { .. }
                | Command::Remove { .. }
                | Command::Attack { .. }
                | Command::Use { .. }
                | Command::Craft { .. }
                | Command::Fuel { .. }
                | Command::Ride { .. }
                | Command::Steer { .. }
                | Command::Put { .. }
                | Command::Take { .. }
                | Command::Drop { .. }
        )
    }

    pub fn who(&self) -> Option<&str> {
        match self {
            Command::Blockheads => None,
            Command::Status { who }
            | Command::Look { who, .. }
            | Command::Inventory { who }
            | Command::Go { who, .. }
            | Command::Act { who, .. }
            | Command::Remove { who, .. }
            | Command::Attack { who, .. }
            | Command::Select { who, .. }
            | Command::Use { who }
            | Command::Stop { who }
            | Command::Sleep { who }
            | Command::Wake { who }
            | Command::Follow { who }
            | Command::Resume { who }
            | Command::Close { who }
            | Command::Recipes { who, .. }
            | Command::Craft { who, .. }
            | Command::Fuel { who, .. }
            | Command::View { who, .. }
            | Command::Ride { who, .. }
            | Command::Steer { who, .. }
            | Command::Chest { who, .. }
            | Command::Put { who, .. }
            | Command::Take { who, .. }
            | Command::Drop { who, .. }
            | Command::Do { who, .. } => who.as_deref(),
        }
    }
}

struct Job {
    command: Command,
    expires: Instant,
    reply: Sender<Result<Value, String>>,
}

/// The commands waiting for the game's main thread.
#[derive(Default)]
pub struct Inbox {
    jobs: Mutex<VecDeque<Job>>,
}

impl Inbox {
    /// Queues a command and waits for the game's answer. A command the game did not get to in time is dropped, so
    /// nothing runs long after it was asked for.
    pub fn submit(&self, command: Command, patience: Duration) -> Result<Value, String> {
        let (reply, answer) = mpsc::channel();
        let job = Job { command, expires: Instant::now() + patience, reply };
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner).push_back(job);
        let late = Err("the game did not answer in time (is it still loading?)".to_string());
        answer.recv_timeout(patience).unwrap_or(late)
    }

    /// Runs the waiting commands (the game calls this once per frame on its main thread).
    pub fn serve(&self, mut game: impl FnMut(&Command) -> Result<Value, String>) {
        let jobs: Vec<Job> = self.jobs.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
        let now = Instant::now();
        for job in jobs.into_iter().filter(|j| j.expires > now) {
            let _ = job.reply.send(game(&job.command));
        }
    }
}

struct Connection {
    inbox: Arc<Inbox>,
    patience: Duration,
}

impl Connection {
    fn answer(&self, line: &str) -> Value {
        let request = serde_json::from_str::<Value>(line).map_err(|e| format!("the request is not JSON: {e}"));
        let result = request.and_then(|r| Command::from_json(&r)).and_then(|c| self.inbox.submit(c, self.patience));
        match result {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(error) => json!({ "ok": false, "error": error }),
        }
    }

    fn run(&self, stream: TcpStream) {
        let Ok(mut out) = stream.try_clone() else { return };
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let _ = writeln!(out, "{}", self.answer(&line));
        }
    }
}

/// The game's end of the channel: accepts local connections and fills the [`Inbox`].
pub struct Server {
    port: u16,
    inbox: Arc<Inbox>,
}

impl Server {
    /// Listens on the loopback interface only (`port` 0 picks a free one). `patience` is how long a command may
    /// wait for the game.
    pub fn start(port: u16, patience: Duration) -> std::io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        let inbox = Arc::new(Inbox::default());
        let shared = inbox.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let connection = Connection { inbox: shared.clone(), patience };
                std::thread::spawn(move || connection.run(stream));
            }
        });
        Ok(Server { port, inbox })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn inbox(&self) -> &Inbox {
        &self.inbox
    }
}

/// The other end: sends commands to a running game.
pub struct Client {
    stream: BufReader<TcpStream>,
}

impl Client {
    pub fn connect(port: u16) -> Result<Client, String> {
        match TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
            Ok(stream) => Ok(Client { stream: BufReader::new(stream) }),
            Err(e) => Err(format!(
                "no game is listening on port {port} ({e}): start the game with \"AI control\" switched on"
            )),
        }
    }

    pub fn request(&mut self, command: &Command) -> Result<Value, String> {
        let mut line = String::new();
        let sent = writeln!(self.stream.get_mut(), "{}", command.to_json());
        let exchanged = sent.and_then(|()| self.stream.read_line(&mut line));
        let reply = serde_json::from_str::<Value>(&line).unwrap_or(Value::Null);
        match (exchanged, reply.get("ok").and_then(Value::as_bool)) {
            (Ok(_), Some(true)) => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
            (Ok(_), Some(false)) => Err(reply.get("error").and_then(Value::as_str).unwrap_or("refused").to_string()),
            _ => Err("the game closed the connection".to_string()),
        }
    }

    /// Asks for the blockhead's status until it has nothing left to do or `patience` is over; the last status either
    /// way (its `idle` tells which).
    pub fn wait_idle(&mut self, who: Option<&str>, patience: Duration, pause: Duration) -> Result<Value, String> {
        let until = Instant::now() + patience;
        loop {
            let status = self.request(&Command::Status { who: who.map(str::to_string) })?;
            if status.get("idle").and_then(Value::as_bool) != Some(false) || Instant::now() >= until {
                return Ok(status);
            }
            std::thread::sleep(pause);
        }
    }
}

/// An answer of the game as text for a person or a model: a `look` becomes a map, anything else indented JSON.
pub struct Report<'a>(pub &'a Value);

impl Report<'_> {
    fn map(&self, rows: &[Value]) -> String {
        let field = |key: &str| self.0.get(key).and_then(Value::as_i64).unwrap_or(0);
        let (left, top) = (field("left"), field("top"));
        let mut text = format!(
            "{} is at x={} y={}. Columns run from x={left} to x={}; each row starts with its y.\n",
            self.0.get("name").and_then(Value::as_str).unwrap_or("?"),
            field("x"),
            field("y"),
            left + rows.first().and_then(Value::as_str).map_or(0, |r| r.chars().count() as i64) - 1,
        );
        for (i, row) in rows.iter().enumerate() {
            text += &format!("{:>6} {}\n", top - i as i64, row.as_str().unwrap_or(""));
        }
        let empty = Map::new();
        let legend = self.0.get("legend").and_then(Value::as_object).unwrap_or(&empty);
        let keys: Vec<String> = legend.iter().map(|(k, v)| format!("{k} = {}", v.as_str().unwrap_or("?"))).collect();
        text += &format!("Legend: {}\n", keys.join(", "));
        for extra in ["objects", "plants", "tracks", "dropped", "creatures", "note"] {
            if let Some(v) = self.0.get(extra) {
                text += &format!("{extra}: {v}\n");
            }
        }
        text
    }

    pub fn text(&self) -> String {
        match self.0.get("rows").and_then(Value::as_array) {
            Some(rows) => self.map(rows),
            None => format!("{:#}\n", self.0),
        }
    }
}

/// One conversation with the game in the words of the CLI and the MCP tools: a request is a command object, which
/// may also say `"wait_seconds": N` (wait until the blockhead is done), or just `{"cmd": "wait"}`.
pub struct Session {
    client: Client,
    pause: Duration,
}

impl Session {
    pub fn open(port: u16) -> Result<Session, String> {
        Ok(Session { client: Client::connect(port)?, pause: Duration::from_millis(250) })
    }

    pub fn with_pause(mut self, pause: Duration) -> Session {
        self.pause = pause;
        self
    }

    pub fn perform(&mut self, request: &Value) -> Result<String, String> {
        let waiting_only = request.get("cmd").and_then(Value::as_str) == Some("wait");
        let who = request.get("blockhead").and_then(Value::as_str);
        let mut text = String::new();
        if !waiting_only {
            let command = Command::from_json(request)?;
            text += &Report(&self.client.request(&command)?).text();
        }
        let wait = request.get("wait_seconds").and_then(Value::as_u64).or(waiting_only.then_some(60));
        if let Some(seconds) = wait {
            let patience = Duration::from_secs(seconds.min(MAX_WAIT));
            text += &Report(&self.client.wait_idle(who, patience, self.pause)?).text();
        }
        Ok(text)
    }
}
