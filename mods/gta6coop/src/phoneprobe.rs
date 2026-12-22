//! The unattended phone probe: `tools\test.ps1 -PhoneProbe` writes
//! `phoneprobe.txt` into the mod's data folder and starts the game. Once
//! this player has stood in the world for a while, the mod takes the phone
//! out, opens Settings and its Wallpaper grid (changing a tile), then the
//! Co-op app's own screen, takes pictures on the way, and writes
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
    /// The phone is out: Settings is asked for.
    OpenSettings,
    /// Settings is up: Ringtone is asked for by the event its row sends
    /// (`CELLPHONE`, HashParameter `RINGTONE`), so its list fills.
    Ringtone,
    /// Out of Settings and into the Co-op app's own screen.
    Coop,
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
}

impl Default for PhoneProbe {
    fn default() -> Self {
        let now = Instant::now();
        PhoneProbe { step: Step::Off, started: now, since: now, asked: false, notes: Vec::new(), result: PathBuf::new(), shots: 0 }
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
    /// Settings app's UI object is registered.
    pub fn step(&mut self, free: bool, phone_open: bool, settings_up: bool) -> Want {
        let mut want = Want::default();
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
                    self.go(Step::OpenSettings);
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
                if held >= Duration::from_secs(2) && self.shots == 0 {
                    self.shot("settings");
                }
                if held >= Duration::from_secs(3) && !self.asked {
                    self.asked = true;
                    self.note("ok asked for Ringtone (its row's CELLPHONE event)".into());
                    want.open_app = Some(joaat("RINGTONE"));
                } else if held >= Duration::from_secs(7) && self.shots == 1 {
                    self.shot("ringtone");
                } else if held >= Duration::from_secs(13) && self.shots == 2 {
                    self.shot("swapped");
                } else if held >= Duration::from_secs(16) {
                    self.go(Step::Coop);
                }
            }
            Step::Coop => {
                // Back out of Wallpaper and Settings (their Back sends
                // CELLPHONE EXIT), then open the Co-op app's screen (the
                // picture app), which reads our UiCoopApp object.
                let at = held.as_millis();
                if at >= 500 && self.shots == 3 {
                    self.shots = 4;
                    want.open_app = Some(joaat("EXIT"));
                } else if at >= 2500 && self.shots == 4 {
                    self.shots = 5;
                    want.open_app = Some(joaat("EXIT"));
                } else if at >= 6500 && self.shots == 5 {
                    self.shots = 6;
                    self.note("ok asked for the Co-op screen (the picture app)".into());
                    want.open_app = Some(PICTURE_APP);
                } else if at >= 11000 && self.shots == 6 {
                    self.shot("coop");
                } else if at >= 13000 {
                    self.go(Step::Linger);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happens_unless_asked() {
        let mut p = PhoneProbe::default();
        assert!(!p.active());
        let w = p.step(true, true, true);
        assert!(w.hold.is_empty() && w.open_app.is_none());
    }

    #[test]
    fn it_waits_for_the_world_before_the_phone() {
        let mut p = PhoneProbe { step: Step::World(None), ..PhoneProbe::default() };
        let w = p.step(false, false, false);
        assert!(w.hold.is_empty());
        p.step(true, false, false);
        assert!(matches!(p.step, Step::World(Some(_))));
        // Not settled yet: still waiting.
        let w = p.step(true, false, false);
        assert!(w.hold.is_empty() && matches!(p.step, Step::World(Some(_))));
    }

    #[test]
    fn the_phone_control_is_held_then_settings_is_asked_for() {
        let mut p = PhoneProbe { step: Step::PhoneOut(1), ..PhoneProbe::default() };
        let w = p.step(true, false, false);
        assert_eq!(w.hold, vec![joaat("INPUT_PHONE")]);
        p.step(true, true, false);
        assert_eq!(p.step, Step::OpenSettings);
        p.step(true, true, true);
        assert_eq!(p.step, Step::Ringtone);
        // Ringtone is asked for only after Settings has had 3 s.
        let w = p.step(true, true, true);
        assert!(w.open_app.is_none());
    }
}
