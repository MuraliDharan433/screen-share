//! Remote input. Commands are validated, rate limited, and executed only while the session is
//! CONNECTED, not stopped, and the matching grant (keyboard / mouse) exists. When the session
//! ends, the executor thread exits and releases anything still held down.

use crate::device::{control_allowed, perm, InputKind, SessionCtl, Shared, ACCESSIBILITY_PERMISSION_MSG};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_CMDS_PER_SEC: u32 = 400;
const MAX_TEXT_CHARS: usize = 256;
const MAX_SCROLL: i64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    MouseMove { x: i32, y: i32 },
    MouseDown { b: Btn, at: Option<(i32, i32)> },
    MouseUp { b: Btn, at: Option<(i32, i32)> },
    MouseClick { b: Btn, at: Option<(i32, i32)> },
    MouseDoubleClick { b: Btn, at: Option<(i32, i32)> },
    MouseScroll { dx: i32, dy: i32 },
    KeyDown(String),
    KeyUp(String),
    KeyPress(String),
    Text(String),
}

impl Command {
    pub fn kind(&self) -> InputKind {
        match self {
            Command::KeyDown(_) | Command::KeyUp(_) | Command::KeyPress(_) | Command::Text(_) => InputKind::Keyboard,
            _ => InputKind::Mouse,
        }
    }
}

const NAMED_KEYS: &[&str] = &[
    "ENTER", "TAB", "ESCAPE", "BACKSPACE", "DELETE", "SPACE", "UP", "DOWN", "LEFT", "RIGHT", "HOME", "END",
    "PAGEUP", "PAGEDOWN", "SHIFT", "CONTROL", "ALT", "META", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8",
    "F9", "F10", "F11", "F12",
];

/// Named keys (case-insensitive) or exactly one printable character.
fn normalize_key(k: &str) -> Option<String> {
    let up = k.to_ascii_uppercase();
    if NAMED_KEYS.contains(&up.as_str()) {
        return Some(up);
    }
    let mut it = k.chars();
    match (it.next(), it.next()) {
        (Some(c), None) if !c.is_control() => Some(k.to_string()),
        _ => None,
    }
}

fn coord(v: &Value, k: &str, max: u32) -> Result<i32, &'static str> {
    let n = v[k].as_i64().ok_or("invalid_coordinate")?;
    if n < 0 || n > max as i64 {
        return Err("coordinate_out_of_range");
    }
    Ok(n as i32)
}

fn at(v: &Value, w: u32, h: u32) -> Result<Option<(i32, i32)>, &'static str> {
    if v.get("x").is_none() && v.get("y").is_none() {
        return Ok(None);
    }
    Ok(Some((coord(v, "x", w)?, coord(v, "y", h)?)))
}

fn button(v: &Value) -> Result<Btn, &'static str> {
    match v["button"].as_str().unwrap_or("left") {
        "left" => Ok(Btn::Left),
        "right" => Ok(Btn::Right),
        "middle" => Ok(Btn::Middle),
        _ => Err("invalid_button"),
    }
}

/// Validate one JSON command against the current display size (w x h, in display pixels).
pub fn parse(v: &Value, w: u32, h: u32) -> Result<Command, &'static str> {
    let key = |v: &Value| normalize_key(v["key"].as_str().ok_or("invalid_key")?).ok_or("invalid_key");
    match v["type"].as_str().ok_or("invalid_command")? {
        "mouse_move" => Ok(Command::MouseMove { x: coord(v, "x", w)?, y: coord(v, "y", h)? }),
        "mouse_down" => Ok(Command::MouseDown { b: button(v)?, at: at(v, w, h)? }),
        "mouse_up" => Ok(Command::MouseUp { b: button(v)?, at: at(v, w, h)? }),
        "mouse_click" => Ok(Command::MouseClick { b: button(v)?, at: at(v, w, h)? }),
        "mouse_double_click" => Ok(Command::MouseDoubleClick { b: button(v)?, at: at(v, w, h)? }),
        "mouse_scroll" => {
            let dx = v["dx"].as_i64().unwrap_or(0);
            let dy = v["dy"].as_i64().unwrap_or(0);
            if dx.abs() > MAX_SCROLL || dy.abs() > MAX_SCROLL {
                return Err("scroll_out_of_range");
            }
            Ok(Command::MouseScroll { dx: dx as i32, dy: dy as i32 })
        }
        "key_down" => Ok(Command::KeyDown(key(v)?)),
        "key_up" => Ok(Command::KeyUp(key(v)?)),
        "key_press" => Ok(Command::KeyPress(key(v)?)),
        "text_input" => {
            let t = v["text"].as_str().ok_or("invalid_text")?;
            if t.is_empty() || t.chars().count() > MAX_TEXT_CHARS {
                return Err("invalid_text");
            }
            Ok(Command::Text(t.to_string()))
        }
        _ => Err("unknown_command"),
    }
}

/// Where commands finally land. The real one drives the OS; tests use a recorder.
pub trait Sink {
    fn exec(&mut self, c: &Command, disp: (u32, u32));
    fn release_all(&mut self);
}

/// Executor loop: re-checks the gate for every command and exits when the session stops.
pub fn run_loop<S: Sink>(sink: &mut S, rx: Receiver<Command>, ctl: &SessionCtl, state: &Shared) {
    loop {
        if ctl.is_stopped() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(cmd) => {
                let st = *state.lock().unwrap();
                if control_allowed(st, ctl, cmd.kind()) {
                    sink.exec(&cmd, (ctl.disp_w.load(Ordering::Relaxed), ctl.disp_h.load(Ordering::Relaxed)));
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    sink.release_all();
}

pub struct InputHandle {
    tx: SyncSender<Command>,
    ctl: Arc<SessionCtl>,
    state: Shared,
    rate: Mutex<(Instant, u32)>,
}

impl InputHandle {
    /// Validate and queue one command from the controller. Err(code) is reported back to it.
    pub fn submit(&self, v: &Value) -> Result<(), &'static str> {
        if self.ctl.is_stopped() {
            return Err("session_not_active");
        }
        let (w, h) = (self.ctl.disp_w.load(Ordering::Relaxed), self.ctl.disp_h.load(Ordering::Relaxed));
        if w == 0 || h == 0 {
            return Err("no_display");
        }
        let cmd = parse(v, w, h)?;
        if !control_allowed(*self.state.lock().unwrap(), &self.ctl, cmd.kind()) {
            return Err("not_permitted");
        }
        // Coordinates map to the primary display only (display 0).
        if self.ctl.display.load(Ordering::Relaxed) != 0 {
            return Err("control_only_on_primary_display");
        }
        {
            let mut r = self.rate.lock().unwrap();
            if r.0.elapsed() >= Duration::from_secs(1) {
                *r = (Instant::now(), 0);
            }
            r.1 += 1;
            if r.1 > MAX_CMDS_PER_SEC {
                return Err("rate_limited");
            }
        }
        self.tx.try_send(cmd).map_err(|_| "busy")
    }
}

/// Create the executor for a session. Ok(None) when neither keyboard nor mouse was granted;
/// Err(message) when the OS permission (macOS Accessibility) is missing.
pub fn spawn(ctl: Arc<SessionCtl>, state: Shared) -> Result<Option<Arc<InputHandle>>, String> {
    if !(ctl.grants.keyboard || ctl.grants.mouse) {
        return Ok(None);
    }
    if !perm::accessibility_ok() {
        eprintln!("{ACCESSIBILITY_PERMISSION_MSG}");
        return Err(ACCESSIBILITY_PERMISSION_MSG.to_string());
    }
    let (tx, rx) = sync_channel::<Command>(512);
    let (c2, s2) = (ctl.clone(), state.clone());
    std::thread::spawn(move || match EnigoSink::new() {
        Ok(mut sink) => run_loop(&mut sink, rx, &c2, &s2),
        Err(e) => eprintln!("Input backend failed to start: {e}"),
    });
    Ok(Some(Arc::new(InputHandle { tx, ctl, state, rate: Mutex::new((Instant::now(), 0)) })))
}

struct EnigoSink {
    enigo: Enigo,
    keys: Vec<String>,
    buttons: Vec<Btn>,
}

fn to_button(b: Btn) -> Button {
    match b {
        Btn::Left => Button::Left,
        Btn::Right => Button::Right,
        Btn::Middle => Button::Middle,
    }
}

fn to_key(name: &str) -> Option<Key> {
    Some(match name {
        "ENTER" => Key::Return,
        "TAB" => Key::Tab,
        "ESCAPE" => Key::Escape,
        "BACKSPACE" => Key::Backspace,
        "DELETE" => Key::Delete,
        "SPACE" => Key::Space,
        "UP" => Key::UpArrow,
        "DOWN" => Key::DownArrow,
        "LEFT" => Key::LeftArrow,
        "RIGHT" => Key::RightArrow,
        "HOME" => Key::Home,
        "END" => Key::End,
        "PAGEUP" => Key::PageUp,
        "PAGEDOWN" => Key::PageDown,
        "SHIFT" => Key::Shift,
        "CONTROL" => Key::Control,
        "ALT" => Key::Alt,
        "META" => Key::Meta,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        s => {
            let mut it = s.chars();
            match (it.next(), it.next()) {
                (Some(c), None) => Key::Unicode(c),
                _ => return None,
            }
        }
    })
}

impl EnigoSink {
    fn new() -> Result<Self, String> {
        Ok(EnigoSink {
            enigo: Enigo::new(&Settings::default()).map_err(|e| e.to_string())?,
            keys: vec![],
            buttons: vec![],
        })
    }

    fn move_to(&mut self, p: (i32, i32), disp: (u32, u32)) {
        // Display pixels -> the OS input coordinate space (differs on scaled/Retina displays).
        let (mw, mh) = self.enigo.main_display().unwrap_or((disp.0 as i32, disp.1 as i32));
        let sx = if disp.0 > 0 { mw as f64 / disp.0 as f64 } else { 1.0 };
        let sy = if disp.1 > 0 { mh as f64 / disp.1 as f64 } else { 1.0 };
        let _ = self.enigo.move_mouse((p.0 as f64 * sx).round() as i32, (p.1 as f64 * sy).round() as i32, Coordinate::Abs);
    }

    fn press_key(&mut self, name: &str, dir: Direction) {
        if let Some(k) = to_key(name) {
            let _ = self.enigo.key(k, dir);
        }
    }
}

impl Sink for EnigoSink {
    fn exec(&mut self, c: &Command, disp: (u32, u32)) {
        match c {
            Command::MouseMove { x, y } => self.move_to((*x, *y), disp),
            Command::MouseDown { b, at } => {
                if let Some(p) = at { self.move_to(*p, disp); }
                let _ = self.enigo.button(to_button(*b), Direction::Press);
                if !self.buttons.contains(b) { self.buttons.push(*b); }
            }
            Command::MouseUp { b, at } => {
                if let Some(p) = at { self.move_to(*p, disp); }
                let _ = self.enigo.button(to_button(*b), Direction::Release);
                self.buttons.retain(|x| x != b);
            }
            Command::MouseClick { b, at } => {
                if let Some(p) = at { self.move_to(*p, disp); }
                let _ = self.enigo.button(to_button(*b), Direction::Click);
            }
            Command::MouseDoubleClick { b, at } => {
                if let Some(p) = at { self.move_to(*p, disp); }
                let _ = self.enigo.button(to_button(*b), Direction::Click);
                let _ = self.enigo.button(to_button(*b), Direction::Click);
            }
            Command::MouseScroll { dx, dy } => {
                if *dy != 0 { let _ = self.enigo.scroll(*dy, Axis::Vertical); }
                if *dx != 0 { let _ = self.enigo.scroll(*dx, Axis::Horizontal); }
            }
            Command::KeyDown(k) => {
                self.press_key(k, Direction::Press);
                if !self.keys.contains(k) { self.keys.push(k.clone()); }
            }
            Command::KeyUp(k) => {
                self.press_key(k, Direction::Release);
                self.keys.retain(|x| x != k);
            }
            Command::KeyPress(k) => self.press_key(k, Direction::Click),
            Command::Text(t) => { let _ = self.enigo.text(t); }
        }
    }

    /// Never leave a modifier or mouse button stuck on the local machine.
    fn release_all(&mut self) {
        for k in std::mem::take(&mut self.keys) {
            self.press_key(&k, Direction::Release);
        }
        for b in std::mem::take(&mut self.buttons) {
            let _ = self.enigo.button(to_button(b), Direction::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Grants, SessionState};
    use serde_json::json;

    const W: u32 = 1920;
    const H: u32 = 1080;

    #[test]
    fn parses_spec_examples() {
        assert_eq!(
            parse(&json!({"type":"mouse_click","button":"left","x":500,"y":300}), W, H),
            Ok(Command::MouseClick { b: Btn::Left, at: Some((500, 300)) })
        );
        assert_eq!(parse(&json!({"type":"key_press","key":"ENTER"}), W, H), Ok(Command::KeyPress("ENTER".into())));
        assert_eq!(parse(&json!({"type":"key_press","key":"enter"}), W, H), Ok(Command::KeyPress("ENTER".into())));
        assert_eq!(parse(&json!({"type":"text_input","text":"Hello World"}), W, H), Ok(Command::Text("Hello World".into())));
        assert_eq!(parse(&json!({"type":"mouse_scroll","dy":-3}), W, H), Ok(Command::MouseScroll { dx: 0, dy: -3 }));
        assert!(parse(&json!({"type":"mouse_move","x":0,"y":0}), W, H).is_ok());
    }

    #[test]
    fn rejects_invalid_commands() {
        let bad = [
            json!({"type":"mouse_click","x":5000,"y":10}),            // out of range
            json!({"type":"mouse_move","x":-1,"y":10}),
            json!({"type":"mouse_move","x":"a","y":10}),
            json!({"type":"mouse_move","x":1.5,"y":10}),
            json!({"type":"mouse_click","button":"back","x":1,"y":1}),
            json!({"type":"key_press","key":"NOPE"}),
            json!({"type":"key_press"}),
            json!({"type":"text_input","text":""}),
            json!({"type":"text_input","text":"x".repeat(257)}),
            json!({"type":"mouse_scroll","dy":1000}),
            json!({"type":"format_disk"}),
            json!({"nope":1}),
        ];
        for b in bad {
            assert!(parse(&b, W, H).is_err(), "should reject {b}");
        }
    }

    #[derive(Default)]
    struct Recorder {
        cmds: Vec<Command>,
        released: bool,
    }
    impl Sink for Recorder {
        fn exec(&mut self, c: &Command, _: (u32, u32)) {
            self.cmds.push(c.clone());
        }
        fn release_all(&mut self) {
            self.released = true;
        }
    }

    fn run(state: SessionState, grants: Grants, stop_first: bool) -> Recorder {
        let ctl = SessionCtl::new(grants);
        let shared: Shared = Arc::new(Mutex::new(state));
        let (tx, rx) = sync_channel(8);
        tx.send(Command::MouseMove { x: 1, y: 1 }).unwrap();
        tx.send(Command::KeyPress("A".into())).unwrap();
        drop(tx);
        if stop_first {
            ctl.stop();
        }
        let mut rec = Recorder::default();
        run_loop(&mut rec, rx, &ctl, &shared);
        rec
    }

    #[test]
    fn executes_only_when_connected_and_granted() {
        let all = Grants { mouse: true, keyboard: true, ..Default::default() };
        let r = run(SessionState::Connected, all, false);
        assert_eq!(r.cmds.len(), 2);
        assert!(r.released);

        // only the mouse grant: keyboard command is dropped
        let r = run(SessionState::Connected, Grants { mouse: true, ..Default::default() }, false);
        assert_eq!(r.cmds, vec![Command::MouseMove { x: 1, y: 1 }]);

        for s in [SessionState::Offline, SessionState::Online, SessionState::Connecting,
                  SessionState::AwaitingAuthorization, SessionState::Disconnecting, SessionState::Error] {
            assert!(run(s, all, false).cmds.is_empty(), "{s:?} must not execute input");
        }
    }

    #[test]
    fn nothing_executes_after_stop_and_held_inputs_are_released() {
        let all = Grants { mouse: true, keyboard: true, ..Default::default() };
        let r = run(SessionState::Connected, all, true);
        assert!(r.cmds.is_empty());
        assert!(r.released);
    }

    #[test]
    fn submit_enforces_gate_and_rate_limit() {
        let ctl = SessionCtl::new(Grants { mouse: true, ..Default::default() });
        ctl.disp_w.store(W, Ordering::Relaxed);
        ctl.disp_h.store(H, Ordering::Relaxed);
        let state: Shared = Arc::new(Mutex::new(SessionState::Connected));
        let (tx, _rx) = sync_channel(1024);
        let h = InputHandle { tx, ctl: ctl.clone(), state: state.clone(), rate: Mutex::new((Instant::now(), 0)) };

        assert_eq!(h.submit(&json!({"type":"mouse_move","x":10,"y":10})), Ok(()));
        assert_eq!(h.submit(&json!({"type":"key_press","key":"A"})), Err("not_permitted")); // no keyboard grant
        assert_eq!(h.submit(&json!({"type":"mouse_move","x":99999,"y":1})), Err("coordinate_out_of_range"));
        *state.lock().unwrap() = SessionState::AwaitingAuthorization;
        assert_eq!(h.submit(&json!({"type":"mouse_move","x":10,"y":10})), Err("not_permitted"));
        *state.lock().unwrap() = SessionState::Connected;
        let mut limited = false;
        for _ in 0..(MAX_CMDS_PER_SEC + 10) {
            if h.submit(&json!({"type":"mouse_move","x":1,"y":1})) == Err("rate_limited") {
                limited = true;
                break;
            }
        }
        assert!(limited);
        ctl.stop();
        assert_eq!(h.submit(&json!({"type":"mouse_move","x":1,"y":1})), Err("session_not_active"));
    }
}
