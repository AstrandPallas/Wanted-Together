//! The unattended phone probe: `tools\test.ps1 -PhoneProbe` writes
//! `phoneprobe.txt` into the mod's data folder and starts the game. Once
//! this player has stood in the world for a while, the mod takes the phone
//! out, goes to the Co-op app's tile with the arrow keys and opens it with
//! Enter, as a player would. It selects a row (the mod must hear of it),
//! gives the menu new words, closes and opens it again, then opens the
//! game's own Settings to see that it still works. Pictures are taken on
//! the way. `phoneprobe-result.txt` gets each step and the log's path; the
//! script then closes the game.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Mod};

use crate::debug::{self, dlog};
use crate::host::phone::Happened;
use crate::phone::{CoopChoice, LAUNCH_EVENT, OPEN_EVENT, joaat};

const ASK_FILE: &str = "phoneprobe.txt";
const RESULT_FILE: &str = "phoneprobe-result.txt";
/// The id of the phone's Settings app.
const SETTINGS_APP: u32 = 2_768_156_407;
/// The place of the Co-op app's tile: the home screen has 14 of its own.
const TILE_PLACE: u32 = 14;
/// How long the player stands in the world before the probe starts.
const SETTLE: Duration = Duration::from_secs(20);
/// How long the game may take to put the player in the world.
const WORLD_WAIT: Duration = Duration::from_secs(12 * 60);

/// The phone's EXIT event (Back in an app; on the home screen it puts the
/// phone away).
const EXIT: u32 = joaat("EXIT");

/// One action of the Co-op step.
#[derive(Debug, Clone, Copy)]
enum Act {
    /// Send this event of the phone's, named for the notes.
    Send(u32, &'static str),
    Press(Key),
    Shot(&'static str),
    /// The mod must have heard of this row's select since the last check.
    Saw(CoopChoice),
    /// The menu's status line reads these words (None: the session's).
    Words(Option<&'static str>),
}

/// The Co-op step, once the app is up. Each action waits its milliseconds
/// after the one before. New words while the menu is open rebuild it (the
/// mod closes and opens it); Select must still work on the rebuilt one.
const COOP_TIMELINE: &[(u64, Act)] = &[
    (3000, Act::Shot("coop")),
    (2500, Act::Words(Some("Live words test"))),
    (3000, Act::Shot("coop-live")),
    (2500, Act::Press(Key::Enter)),
    (2000, Act::Saw(CoopChoice::Host)),
    (0, Act::Press(Key::Down)),
    (1000, Act::Words(None)),
    (3000, Act::Shot("coop-back")),
    (2500, Act::Send(EXIT, "EXIT")),
    (3000, Act::Send(OPEN_EVENT, "the Co-op app a second time")),
    (2500, Act::Shot("coop-again")),
    (2500, Act::Send(EXIT, "EXIT")),
    (2000, Act::Shot("home-again")),
];

/// Seconds the probe waits after its last step before it ends the run.
const LINGER_SECS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Off,
    /// Waiting for the world; since when it has held.
    World(Option<Instant>),
    /// Holding the phone control; tries so far.
    PhoneOut(u32),
    /// The phone is out: to the Co-op app's tile; keys pressed so far.
    Tile(u32),
    /// The app is up.
    Coop,
    /// After Co-op: Settings is asked for.
    OpenSettings,
    /// Settings is up: Ringtone is asked for by the event its row sends
    /// (`CELLPHONE`, HashParameter `RINGTONE`), so its list fills.
    Ringtone,
    /// Waiting a little so the last changes are logged.
    Linger,
    Done,
}

/// What the probe asks of this tick's input.
#[derive(Debug, Default)]
pub struct Want {
    /// Hold these controls down this frame.
    pub hold: Vec<u32>,
    /// Send this event of the phone's (an app's id opens that app).
    pub send: Option<u32>,
    /// Tap this key in the game's window (a real key press).
    pub key: Option<Key>,
}

/// Keys the probe taps, as a player uses the phone with a keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Down,
    Right,
}

pub struct PhoneProbe {
    step: Step,
    started: Instant,
    /// When the current step began.
    since: Instant,
    /// Settings was asked for already this step.
    asked: bool,
    notes: Vec<String>,
    result: PathBuf,
    /// Pictures asked for so far.
    shots: u32,
    /// How far the current step has got.
    marks: u32,
    /// Co-op menu rows the mod saw selected during this step.
    chosen: Vec<CoopChoice>,
    /// The tile that has the phone's focus: its place, and its app.
    focus: Option<(u32, u32)>,
    /// The Co-op app's tile was selected during this step.
    opened: bool,
    /// When the Co-op timeline's last action was taken.
    mark_at: Option<Instant>,
}

impl Default for PhoneProbe {
    fn default() -> Self {
        let now = Instant::now();
        PhoneProbe { step: Step::Off, started: now, since: now, asked: false, notes: Vec::new(), result: PathBuf::new(), shots: 0, marks: 0, chosen: Vec::new(), focus: None, opened: false, mark_at: None }
    }
}

impl PhoneProbe {
    /// Reads and deletes `phoneprobe.txt`, if there is one.
    pub fn load(m: &Mod) -> PhoneProbe {
        let dir = m.data_dir();
        let ask = dir.join(ASK_FILE);
        let mut p = PhoneProbe { result: dir.join(RESULT_FILE), ..PhoneProbe::default() };
        if !ask.exists() {
            return p;
        }
        if let Err(e) = std::fs::remove_file(&ask) {
            dlog!(Warn, "phoneprobe", "can't delete {}: {e} (the next game would probe again)", ask.display());
        }
        let _ = std::fs::remove_file(&p.result);
        p.step = Step::World(None);
        dlog!(Info, "phoneprobe", "asked for by {}: waiting for this player to stand in the world", ask.display());
        p
    }

    pub fn active(&self) -> bool {
        !matches!(self.step, Step::Off | Step::Done)
    }

    fn go(&mut self, step: Step) {
        dlog!(Info, "phoneprobe", "step: {step:?}");
        self.step = step;
        self.since = Instant::now();
        self.asked = false;
        self.marks = 0;
        self.mark_at = None;
        self.chosen.clear();
        self.opened = false;
    }

    /// Asks test.ps1 for a picture of the game window, named `name`.
    fn shot(&mut self, name: &str) {
        self.shots += 1;
        dlog!(Info, "phoneprobe", "shot {name}");
    }

    fn note(&mut self, text: String) {
        dlog!(Info, "phoneprobe", "{text}");
        self.notes.push(text);
    }

    /// One tick. `free`: this player stands in the world, free roaming;
    /// `phone_open`: the phone is out; `settings_up`: so is its Settings
    /// app; `events`: the phone's since the last tick.
    pub fn step(&mut self, free: bool, phone_open: bool, settings_up: bool, events: &[Happened]) -> Want {
        let mut want = Want::default();
        for &e in events {
            match e {
                Happened::Focus(place, app) => self.focus = Some((place, app)),
                Happened::Selected(LAUNCH_EVENT) if self.focus.is_some_and(|f| f.1 == OPEN_EVENT) => self.opened = true,
                _ => {}
            }
            self.chosen.extend(CoopChoice::of_event(e));
        }
        let now = Instant::now();
        let held = now.duration_since(self.since);
        match self.step {
            Step::Off | Step::Done => {}
            Step::World(since) => match (since, free) {
                (_, false) => {
                    self.step = Step::World(None);
                    if self.started.elapsed() >= WORLD_WAIT {
                        self.note(format!("FAIL this player never stood in the world in {} min", WORLD_WAIT.as_secs() / 60));
                        self.finish();
                    }
                }
                (None, true) => {
                    dlog!(Info, "phoneprobe", "the player is in the world: the probe starts in {} s if it stays so", SETTLE.as_secs());
                    self.step = Step::World(Some(now));
                }
                (Some(at), true) if now.duration_since(at) >= SETTLE => {
                    self.note("ok the player stood in the world".into());
                    self.go(Step::PhoneOut(1));
                }
                _ => {}
            },
            Step::PhoneOut(tries) => {
                if phone_open {
                    self.note(format!("ok the phone came out (try {tries})"));
                    self.go(Step::Tile(0));
                } else if held < Duration::from_millis(400) {
                    want.hold.push(joaat("INPUT_PHONE"));
                } else if held >= Duration::from_secs(4) {
                    if tries >= 3 {
                        self.note("FAIL the phone didn't come out for INPUT_PHONE held from the mod (3 tries)".into());
                        self.finish();
                    } else {
                        self.go(Step::PhoneOut(tries + 1));
                    }
                }
            }
            Step::Tile(keys) => {
                /// More than it takes from the first tile to the last.
                const KEYS: u32 = 16;
                const BETWEEN: Duration = Duration::from_millis(700);
                const OPENING: Duration = Duration::from_secs(4);
                if self.opened {
                    self.note("ok Enter on the Co-op tile asked for the app".into());
                    self.go(Step::Coop);
                } else if keys == 0 {
                    // The phone comes up first.
                    if held >= Duration::from_secs(3) {
                        self.shot("home");
                        self.step = Step::Tile(1);
                        self.mark_at = Some(now);
                    }
                } else if self.asked && self.mark_at.is_some_and(|t| now.duration_since(t) >= OPENING) || keys > KEYS {
                    self.note(format!("FAIL the Co-op tile wasn't opened with the keys (the focus: {:x?}, {keys} keys)", self.focus));
                    want.send = Some(OPEN_EVENT);
                    self.go(Step::Coop);
                } else if !self.asked && self.mark_at.is_none_or(|t| now.duration_since(t) >= BETWEEN) {
                    self.mark_at = Some(now);
                    self.step = Step::Tile(keys + 1);
                    let on_ours = self.focus.is_some_and(|f| f.1 == OPEN_EVENT);
                    if on_ours && self.marks == 0 {
                        self.note(format!("ok the Co-op tile has the focus after {} keys", keys - 1));
                        self.shot("tile");
                        self.marks = 1;
                    } else if on_ours {
                        want.key = Some(Key::Enter);
                        self.asked = true;
                    } else {
                        want.key = Some(way_to_tile(self.focus.map_or(0, |f| f.0)));
                    }
                }
            }
            Step::OpenSettings => {
                if settings_up {
                    self.note("ok Settings is up".into());
                    self.go(Step::Ringtone);
                } else if held >= Duration::from_secs(2) && !self.asked {
                    self.asked = true;
                    want.send = Some(SETTINGS_APP);
                } else if held >= Duration::from_secs(10) {
                    self.note(format!("FAIL Settings didn't come up in 8 s of asking for app {SETTINGS_APP} (phone open: {phone_open})"));
                    self.finish();
                }
            }
            Step::Ringtone => {
                if held >= Duration::from_secs(2) && self.marks == 0 {
                    self.marks = 1;
                    self.shot("settings");
                } else if held >= Duration::from_secs(3) && !self.asked {
                    self.asked = true;
                    self.note("ok asked for Wallpaper (its row's event is called RINGTONE)".into());
                    want.send = Some(joaat("RINGTONE"));
                } else if held >= Duration::from_secs(7) && self.marks == 1 {
                    self.marks = 2;
                    self.shot("wallpaper");
                } else if held >= Duration::from_secs(8) && self.marks == 2 {
                    self.marks = 3;
                    want.send = Some(EXIT);
                } else if held >= Duration::from_secs(12) {
                    self.go(Step::Linger);
                }
            }
            Step::Coop => {
                // Co-op's timeline (`COOP_TIMELINE`): one action at a time,
                // each after its wait since the one before.
                let i = self.marks as usize;
                let Some(&(wait, act)) = COOP_TIMELINE.get(i) else {
                    self.go(Step::OpenSettings);
                    return want;
                };
                let since = self.mark_at.map_or(held, |t| now.duration_since(t));
                if since < Duration::from_millis(wait) {
                    return want;
                }
                match act {
                    Act::Send(event, what) => {
                        self.note(format!("ok asked for {what}"));
                        want.send = Some(event);
                    }
                    Act::Press(key) => want.key = Some(key),
                    Act::Shot(name) => self.shot(name),
                    Act::Saw(row) => self.said(row),
                    Act::Words(w) => {
                        *crate::phone::PROBE_STATUS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = w.map(str::to_string);
                        self.note(format!("ok the status line now asks for {w:?}"));
                    }
                }
                self.marks += 1;
                self.mark_at = Some(now);
            }
            Step::Linger => {
                if held >= Duration::from_secs(LINGER_SECS) {
                    self.note("ok done".into());
                    self.finish();
                }
            }
        }
        want
    }

    /// Notes whether the mod saw `row` selected since the last check.
    fn said(&mut self, row: CoopChoice) {
        let seen = std::mem::take(&mut self.chosen);
        if seen.contains(&row) {
            self.note(format!("ok Select on the Co-op menu reached the mod as {row:?}"));
        } else {
            self.note(format!("FAIL Select on the Co-op menu didn't reach the mod as {row:?} (saw {seen:?})"));
        }
    }

    fn finish(&mut self) {
        self.step = Step::Done;
        let mut text = String::new();
        for n in &self.notes {
            text.push_str(&format!("note {n}\n"));
        }
        text.push_str(&format!("log {}\n", debug::path().map_or_else(String::new, |p| p.display().to_string())));
        match std::fs::write(&self.result, text) {
            Ok(()) => dlog!(Info, "phoneprobe", "wrote {}", self.result.display()),
            Err(e) => dlog!(Warn, "phoneprobe", "can't write {}: {e}", self.result.display()),
        }
    }
}

/// The key that goes from the tile at `place` towards ours, on a grid of 3
/// to 5 across: down while a row further is still one of the tiles.
fn way_to_tile(place: u32) -> Key {
    const WIDEST: u32 = 5;
    if place + WIDEST <= TILE_PLACE { Key::Down } else { Key::Right }
}

/// Holds `control` down for this frame, as a press of it.
pub fn hold(m: &Mod, control: u32) {
    m.call(n::SET_CONTROL_VALUE_NEXT_FRAME, &Args::new().int(0).uint(control).float(1.0));
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> *mut std::ffi::c_void;
    fn GetWindowThreadProcessId(window: *mut std::ffi::c_void, process: *mut u32) -> u32;
    fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}

/// Taps `key` as a real key press (the game reads the keyboard itself),
/// only while the game's own window is in front: a press anywhere else
/// would go to another program.
pub fn press_key(key: Key) {
    const KEYUP: u32 = 2;
    const EXTENDED: u32 = 1;
    let (vk, scan, extended) = match key {
        Key::Enter => (0x0D, 0x1C, 0),
        Key::Down => (0x28, 0x50, EXTENDED),
        Key::Right => (0x27, 0x4D, EXTENDED),
    };
    let mut pid = 0;
    // SAFETY: plain user32 calls; a null window gives pid 0.
    let ours = unsafe {
        let w = GetForegroundWindow();
        !w.is_null() && GetWindowThreadProcessId(w, &mut pid) != 0 && pid == GetCurrentProcessId()
    };
    if !ours {
        dlog!(Warn, "phoneprobe", "{key:?} not pressed: the game's window isn't in front (process {pid})");
        return;
    }
    dlog!(Info, "phoneprobe", "pressing {key:?}");
    let _ = std::thread::Builder::new().name("probekey".into()).spawn(move || {
        // SAFETY: keybd_event only queues input.
        unsafe { keybd_event(vk, scan, extended, 0) };
        std::thread::sleep(Duration::from_millis(120));
        // SAFETY: as above.
        unsafe { keybd_event(vk, scan, extended | KEYUP, 0) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_seen_selected_is_noted_ok() {
        let mut p = PhoneProbe::default();
        p.step(true, true, false, &[Happened::Selected(joaat("COOP_HOST"))]);
        p.said(CoopChoice::Host);
        p.said(CoopChoice::Join);
        assert!(p.notes[0].starts_with("ok "));
        assert!(p.notes[1].starts_with("FAIL "));
    }

    #[test]
    fn the_rows_events_are_ours() {
        assert_eq!(CoopChoice::of_event(Happened::Selected(joaat("COOP_HOST"))), Some(CoopChoice::Host));
        assert_eq!(CoopChoice::of_event(Happened::Selected(joaat("coop_invite"))), Some(CoopChoice::Invite));
        assert_eq!(CoopChoice::of_event(Happened::Focus(0, joaat("COOP_HOST"))), None);
        assert_eq!(CoopChoice::of_event(Happened::Selected(joaat("RINGTONE"))), None);
    }

    #[test]
    fn the_keys_reach_the_tile_on_any_grid() {
        for across in 3..=5 {
            let mut place = 0;
            let mut keys = 0;
            while place != TILE_PLACE {
                place += if way_to_tile(place) == Key::Down { across } else { 1 };
                keys += 1;
                assert!(place <= TILE_PLACE && keys < 14, "{across} across: at {place} after {keys}");
            }
        }
    }

    #[test]
    fn nothing_happens_unless_asked() {
        let mut p = PhoneProbe::default();
        assert!(!p.active());
        let w = p.step(true, true, true, &[]);
        assert!(w.hold.is_empty() && w.send.is_none());
    }

    #[test]
    fn it_waits_for_the_world_before_the_phone() {
        let mut p = PhoneProbe { step: Step::World(None), ..PhoneProbe::default() };
        let w = p.step(false, false, false, &[]);
        assert!(w.hold.is_empty());
        p.step(true, false, false, &[]);
        assert!(matches!(p.step, Step::World(Some(_))));
        // Not settled yet: still waiting.
        let w = p.step(true, false, false, &[]);
        assert!(w.hold.is_empty() && matches!(p.step, Step::World(Some(_))));
    }

    #[test]
    fn the_phone_control_is_held_then_the_tile_then_settings() {
        let mut p = PhoneProbe { step: Step::PhoneOut(1), ..PhoneProbe::default() };
        let w = p.step(true, false, false, &[]);
        assert_eq!(w.hold, vec![joaat("INPUT_PHONE")]);
        p.step(true, true, false, &[]);
        assert_eq!(p.step, Step::Tile(0));
        // Nothing is pressed before the phone is up.
        let w = p.step(true, true, false, &[Happened::Focus(3, 7)]);
        assert!(w.send.is_none() && w.key.is_none());
        p.step = Step::Tile(1);
        assert_eq!(p.step(true, true, false, &[]).key, Some(Key::Down));
        p.step(true, true, false, &[Happened::Selected(LAUNCH_EVENT)]);
        assert_eq!(p.step, Step::Tile(2), "another tile has the focus");
        p.step(true, true, false, &[Happened::Focus(TILE_PLACE, OPEN_EVENT), Happened::Selected(LAUNCH_EVENT)]);
        assert_eq!(p.step, Step::Coop);
        p.go(Step::OpenSettings);
        p.step(true, true, true, &[]);
        assert_eq!(p.step, Step::Ringtone);
        // Wallpaper is asked for only after Settings has had 3 s.
        let w = p.step(true, true, true, &[]);
        assert!(w.send.is_none());
    }
}
