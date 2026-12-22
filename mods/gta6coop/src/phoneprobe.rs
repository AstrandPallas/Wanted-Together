//! The unattended phone probe: `tools\test.ps1 -PhoneProbe` writes
//! `phoneprobe.txt` into the mod's data folder and starts the game. Once
//! this player has stood in the world for a while, the mod takes the phone
//! out, opens the Co-op app's own screen (a native menu) and presses Select
//! on two of its rows (the mod must see their events), then Settings
//! and its Wallpaper grid, takes pictures on the way, and writes
//! `phoneprobe-result.txt` (each step and the log's path); the script then
//! closes the game. Whatever the UI research probes log (`uibind.rs`) is
//! logged on the way, as when a person does it by hand.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Mod};

use crate::debug::{self, dlog};
use crate::phone::joaat;

const ASK_FILE: &str = "phoneprobe.txt";
const RESULT_FILE: &str = "phoneprobe-result.txt";
/// The Settings app's id (the focus log, when its tile was opened).
pub const SETTINGS_APP: u32 = 2_768_156_407;
/// The picture app, whose screen is the Co-op app's (the vicerpf mod).
const PICTURE_APP: u32 = 302_610_546;
/// How long the player stands in the world before the probe starts.
const SETTLE: Duration = Duration::from_secs(20);
/// How long the game may take to put the player in the world.
const WORLD_WAIT: Duration = Duration::from_secs(12 * 60);

/// Seconds the probe waits after its last step before it ends the run.
const LINGER_SECS: u64 = 45;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Off,
    /// Waiting for the world; since when it has held.
    World(Option<Instant>),
    /// Holding the phone control; tries so far.
    PhoneOut(u32),
    /// The phone is out: the Co-op app's own screen, filled by the mod
    /// with no other app open first.
    Coop,
    /// After Co-op: Settings is asked for (it registers again only if
    /// Co-op let its name go).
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
    /// Send this CELLPHONE event (an app id).
    pub open_app: Option<u32>,
    /// Build and register the Co-op screen's object (true) or let it go
    /// (false).
    pub coop: Option<bool>,
    /// Announce the Co-op list to the open screen.
    pub coop_announce: bool,
    /// Tap this key in the game's window (a real key press).
    pub key: Option<Key>,
}

/// Keys the probe taps: the phone's Select and Down on a keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Down,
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
    chosen: Vec<crate::phone::CoopChoice>,
}

impl Default for PhoneProbe {
    fn default() -> Self {
        let now = Instant::now();
        PhoneProbe { step: Step::Off, started: now, since: now, asked: false, notes: Vec::new(), result: PathBuf::new(), shots: 0, marks: 0, chosen: Vec::new() }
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
        self.chosen.clear();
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
    /// `phone_open`: VISE says the phone is out; `settings_up`: the
    /// Settings app's UI object is registered; `chosen`: Co-op menu rows
    /// the mod saw selected this tick.
    pub fn step(&mut self, free: bool, phone_open: bool, settings_up: bool, chosen: &[crate::phone::CoopChoice]) -> Want {
        use crate::phone::CoopChoice;
        let mut want = Want::default();
        self.chosen.extend_from_slice(chosen);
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
                    self.go(Step::Coop);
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
            Step::OpenSettings => {
                if settings_up {
                    self.note("ok Settings is up (its UI object is registered)".into());
                    self.go(Step::Ringtone);
                } else if held >= Duration::from_secs(2) && !self.asked {
                    self.asked = true;
                    want.open_app = Some(SETTINGS_APP);
                } else if held >= Duration::from_secs(10) {
                    self.note(format!("FAIL Settings didn't come up in 8 s of asking for app {SETTINGS_APP} (phone open: {phone_open})"));
                    self.finish();
                }
            }
            Step::Ringtone => {
                // Pictures (taken by test.ps1 on these log lines): Settings,
                // Ringtone, and Ringtone after Test 51 changes row 0 (6 s
                // after the rows came).
                if held >= Duration::from_secs(2) && self.shots == 1 {
                    self.shot("settings");
                }
                if held >= Duration::from_secs(3) && !self.asked {
                    self.asked = true;
                    self.note("ok asked for Wallpaper (the row event called RINGTONE)".into());
                    want.open_app = Some(joaat("RINGTONE"));
                } else if held >= Duration::from_secs(7) && self.shots == 2 {
                    self.shot("wallpaper");
                } else if held >= Duration::from_secs(8) && self.marks == 0 {
                    // Back out of Settings before Co-op (Test 63: does
                    // Co-op fill only once Settings has been opened?).
                    self.marks = 1;
                    want.open_app = Some(joaat("EXIT"));
                } else if held >= Duration::from_secs(12) {
                    self.go(Step::Linger);
                }
            }
            Step::Coop => {
                // The Co-op screen (the picture app, showing our native
                // menu) opens and is pictured; Select on its first row and
                // then on the second must reach the mod as COOP_HOST and
                // COOP_JOIN; Back closes it.
                let at = held.as_millis();
                if at >= 2000 && self.marks == 0 {
                    self.marks = 1;
                    self.note("ok asked for the Co-op screen (the picture app)".into());
                    want.open_app = Some(PICTURE_APP);
                } else if at >= 5000 && self.marks == 1 {
                    self.marks = 2;
                    self.shot("coop");
                } else if at >= 6000 && self.marks == 2 {
                    self.marks = 3;
                    want.key = Some(Key::Enter);
                } else if at >= 8000 && self.marks == 3 {
                    self.marks = 4;
                    self.said(CoopChoice::Host);
                    want.key = Some(Key::Down);
                } else if at >= 9000 && self.marks == 4 {
                    self.marks = 5;
                    want.key = Some(Key::Enter);
                } else if at >= 11000 && self.marks == 5 {
                    self.marks = 6;
                    self.said(CoopChoice::Join);
                    self.shot("coop-after");
                } else if at >= 11500 && self.marks == 6 {
                    self.marks = 7;
                    want.open_app = Some(joaat("EXIT"));
                } else if at >= 13000 && self.marks == 7 {
                    self.go(Step::OpenSettings);
                }
            }
            Step::Linger => {
                // Long enough for the research probes' slower searches
                // (Test 47's memory search runs on its own thread).
                if held >= Duration::from_secs(LINGER_SECS) {
                    self.note("ok done".into());
                    self.finish();
                }
            }
        }
        want
    }

    /// Notes whether the mod saw `row` selected since the last check.
    fn said(&mut self, row: crate::phone::CoopChoice) {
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
    use crate::phone::CoopChoice;

    #[test]
    fn a_row_seen_selected_is_noted_ok() {
        let mut p = PhoneProbe::default();
        p.step(true, true, false, &[CoopChoice::Host]);
        p.said(CoopChoice::Host);
        p.said(CoopChoice::Join);
        assert!(p.notes[0].starts_with("ok "));
        assert!(p.notes[1].starts_with("FAIL "));
    }

    #[test]
    fn the_rows_events_are_ours() {
        assert_eq!(CoopChoice::of_event(joaat("COOP_HOST")), Some(CoopChoice::Host));
        assert_eq!(CoopChoice::of_event(joaat("coop_invite")), Some(CoopChoice::Invite));
        assert_eq!(CoopChoice::of_event(joaat("RINGTONE")), None);
    }

    #[test]
    fn nothing_happens_unless_asked() {
        let mut p = PhoneProbe::default();
        assert!(!p.active());
        let w = p.step(true, true, true, &[]);
        assert!(w.hold.is_empty() && w.open_app.is_none());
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
    fn the_phone_control_is_held_then_coop_then_settings() {
        let mut p = PhoneProbe { step: Step::PhoneOut(1), ..PhoneProbe::default() };
        let w = p.step(true, false, false, &[]);
        assert_eq!(w.hold, vec![joaat("INPUT_PHONE")]);
        p.step(true, true, false, &[]);
        assert_eq!(p.step, Step::Coop);
        // Nothing is asked of Co-op in its first two seconds.
        let w = p.step(true, true, false, &[]);
        assert!(w.open_app.is_none() && w.key.is_none());
        p.go(Step::OpenSettings);
        p.step(true, true, true, &[]);
        assert_eq!(p.step, Step::Ringtone);
        // Wallpaper is asked for only after Settings has had 3 s.
        let w = p.step(true, true, true, &[]);
        assert!(w.open_app.is_none());
    }
}
