use crate::agentcli::{Cli, USAGE};
use crate::tests_agentctl::FakeGame;

fn run(args: &[&str], input: &str) -> (u8, String, String) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = Cli::run(&args, &mut input.as_bytes(), &mut out, &mut err);
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn bad_command_lines_print_the_usage() {
    for (args, why) in [
        (&[][..], "no command given"),
        (&["--frobnicate", "look"], "unknown option --frobnicate"),
        (&["--port", "many", "look"], "--port needs a whole number"),
        (&["--radius"], "--radius needs a whole number"),
        (&["--blockhead"], "--blockhead needs a name"),
        (&["go", "5"], "Y needs a whole number"),
        (&["go", "five", "6"], "X needs a whole number"),
        (&["select"], "SLOT needs a whole number"),
        (&["select", "3", "top"], "INSIDE needs a whole number"),
        (&["craft", "1", "2"], "ITEM needs a whole number"),
        (&["craft", "1", "2", "0", "lots"], "COUNT needs a whole number"),
        (&["recipes", "1"], "Y needs a whole number"),
        (&["chest", "1"], "Y needs a whole number"),
        (&["chest", "here"], "X needs a whole number"),
        (&["put"], "SLOT needs a whole number"),
        (&["put", "2", "all"], "COUNT needs a whole number"),
        (&["put", "2", "--inside"], "--inside needs a whole number"),
        (&["take", "2", "3", "4"], "unexpected \"4\""),
        (&["look", "around"], "unexpected \"around\""),
        (&["fly"], "unknown command \"fly\""),
        (&["do"], "do needs an action"),
    ] {
        let (code, out, err) = run(args, "");
        assert_eq!((code, out.as_str()), (2, ""), "{args:?}");
        assert!(err.contains(why) && err.contains(USAGE), "{args:?}: {err}");
    }
}

#[test]
fn commands_reach_the_game() {
    let game = FakeGame::start();
    let port = game.port.to_string();
    let (code, out, err) = run(&["--port", &port, "go", "3", "4"], "");
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("\"x\": 3") && out.contains("\"y\": 4"), "{out}");
    let (code, out, _) = run(&["--port", &port, "look", "--radius", "3", "-b", "JULIA"], "");
    assert!(code == 0 && out.contains("\n    20 a@a\n") && out.contains("note: \"radius 3\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "select", "2"], "");
    assert!(code == 0 && out.contains("\"selected_slot\": 2"), "{out}");
    let (code, out, _) = run(&["--port", &port, "select", "3", "1"], "");
    assert!(code == 0 && out.contains("\"inside\": 1"), "{out}");
    let (code, out, _) = run(&["--port", &port, "recipes", "7", "8"], "");
    assert!(code == 0 && out.contains("\"workbench\": \"portal\"") && out.contains("\"x\": 7"), "{out}");
    let (code, out, _) = run(&["--port", &port, "craft", "7", "8", "2"], "");
    assert!(code == 0 && out.contains("\"crafting\": \"item 2\"") && out.contains("\"times\": 1"), "{out}");
    let (code, out, _) = run(&["--port", &port, "craft", "7", "8", "2", "6"], "");
    assert!(code == 0 && out.contains("\"times\": 6"), "{out}");
    let (code, out, _) = run(&["--port", &port, "fuel", "7", "8", "1", "4"], "");
    assert!(code == 0 && out.contains("\"added\": 4") && out.contains("\"fuel\": \"item 1\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "ride", "7", "8"], "");
    assert!(code == 0 && out.contains("\"boarding\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "steer", "left", "5"], "");
    assert!(code == 0 && out.contains("\"steering\": \"left\"") && out.contains("\"seconds\": 5"), "{out}");
    let (code, out, _) = run(&["--port", &port, "steer", "stop"], "");
    assert!(code == 0 && out.contains("\"steering\": \"stop\"") && out.contains("\"seconds\": 3"), "{out}");
    let (code, _, err) = run(&["--port", &port, "steer"], "");
    assert!(code == 2 && err.contains("needs a direction"), "{err}");
    let (code, out, _) = run(&["--port", &port, "view", "7", "-8"], "");
    assert!(code == 0 && out.contains("\"viewing\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "do", "press", "NOT", "NOW"], "");
    assert!(code == 0 && out.contains("\"did\": \"press\"") && out.contains("\"NOW\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "chest"], "");
    assert!(code == 0 && out.contains("\"at\": \"None\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "chest", "7", "-8"], "");
    assert!(code == 0 && out.contains("\"at\": \"Some((7, -8))\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "put", "4"], "");
    assert!(code == 0 && out.contains("\"put\": \"4 None None\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "put", "3", "10", "--inside", "1"], "");
    assert!(code == 0 && out.contains("\"put\": \"3 Some(1) Some(10)\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "take", "0"], "");
    assert!(code == 0 && out.contains("\"took\": \"0 None\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "take", "5", "2"], "");
    assert!(code == 0 && out.contains("\"took\": \"5 Some(2)\""), "{out}");
    let (code, out, _) = run(&["--port", &port, "drop", "1", "2", "--inside", "3"], "");
    assert!(code == 0 && out.contains("\"dropped\": \"1 Some(3) Some(2)\""), "{out}");
    game.keep_busy(1);
    let (code, out, _) = run(&["--port", &port, "act", "3", "4", "--wait", "5"], "");
    assert!(code == 0 && out.contains("\"queued\": true") && out.contains("\"idle\": true"), "{out}");
    let (code, out, _) = run(&["--port", &port, "--wait", "stop"], "");
    assert!(code == 0 && out.matches("\"idle\": true").count() == 2, "{out}");
    let (code, out, _) = run(&["--port", &port, "wait"], "");
    assert!(code == 0 && out.contains("\"idle\": true"), "{out}");
    let (code, out, err) = run(&["--port", &port, "--blockhead", "NOBODY", "status"], "");
    assert_eq!((code, out.as_str(), err.as_str()), (1, "", "bhpc-run agent: no blockhead is called NOBODY\n"));
}

#[test]
fn the_mcp_command_serves_stdin() {
    let (code, out, err) = run(&["mcp"], "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n");
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, "{\"id\":1,\"jsonrpc\":\"2.0\",\"result\":{}}\n");
}
