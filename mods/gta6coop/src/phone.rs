//! The co-op menu as an app on the game's own phone.
//!
//! The app is the game's own way through: a tile on the phone's home
//! screen, and a screen of the phone's, whose rows send the phone's own
//! events. `host/phone` puts all of that in the game; here is what the app
//! says, and what its rows do. On another runner, or a game build that
//! isn't known, there is no app, and the menu key opens the menu as ever.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::Mod;

use crate::debug::dlog;
use crate::host;
use crate::host::phone::Happened;
use crate::phoneprobe::{self, PhoneProbe};

/// The app's icon, as raw RGBA: `assets/phone_icon.png`, made from it once
/// (the PNG is the one to edit).
static ICON: &[u8] = include_bytes!("../assets/phone_icon.rgba");
const ICON_SIZE: u32 = 256;

/// The app's labels, as its screen names them
/// (`tools/rpf/phone_picture_app.py`).
pub const MENU_LABELS: [&str; 5] = ["GTA6COOP_STATUS", "GTA6COOP_HOST", "GTA6COOP_JOIN", "GTA6COOP_PLAYERS", "GTA6COOP_INVITE"];

/// The labels' words for the session's short status (`status_short`), in
/// `MENU_LABELS`' order.
pub fn menu_words(status: &str) -> [String; 5] {
    let hosting = status.starts_with("hosting");
    let together = status == "hosting, connected" || status == "joined";
    let line = if status == "not in one" { "Not in a session".to_string() } else { status.to_string() };
    let mut first = line.chars();
    let line: String = first.next().map(|c| c.to_uppercase().chain(first).collect()).unwrap_or_default();
    [
        clean(&line),
        if hosting { "Hosting now".into() } else { "Host a session".into() },
        "Join a session".into(),
        if together { "You and your friend".into() } else { "Just you so far".into() },
        "Invite a friend".into(),
    ]
}

/// Words a row can hold: one line, not empty, not endless.
fn clean(words: &str) -> String {
    const AT_MOST: usize = 255;
    let mut out: String = words.chars().filter(|c| !c.is_control()).collect();
    while out.len() > AT_MOST {
        out.pop();
    }
    if out.is_empty() { "-".into() } else { out }
}

/// Words the probe puts in the status line instead of the session's, to
/// see whether an open screen takes new ones.
pub static PROBE_STATUS: Mutex<Option<String>> = Mutex::new(None);

/// The game's hash of a name, whatever its case: Jenkins' one-at-a-time
/// hash of the name in lower case.
pub const fn joaat(name: &str) -> u32 {
    let b = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < b.len() {
        h = h.wrapping_add(b[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// A row of the app (`tools/rpf/phone_picture_app.py` names the event each
/// sends when it is selected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoopChoice {
    Host,
    Join,
    Players,
    Invite,
}

impl CoopChoice {
    /// The row this event is a select of, if it is one of ours.
    pub fn of_event(event: Happened) -> Option<CoopChoice> {
        let Happened::Selected(hash) = event else { return None };
        match hash {
            h if h == joaat("COOP_HOST") => Some(CoopChoice::Host),
            h if h == joaat("COOP_JOIN") => Some(CoopChoice::Join),
            h if h == joaat("COOP_PLAYER_1") => Some(CoopChoice::Players),
            h if h == joaat("COOP_INVITE") => Some(CoopChoice::Invite),
            _ => None,
        }
    }
}

/// The phone's event that opens our app, its EXIT, and the one its home
/// screen sends when it is back.
pub const OPEN_EVENT: u32 = host::phone::APP;
/// What selecting a tile sends: the phone opens the app that has the focus.
pub const LAUNCH_EVENT: u32 = 0xe15d_e0a1;
const EXIT_EVENT: u32 = joaat("exit");
const HOME_EVENT: u32 = 0xde4c_1007;
/// How long the screen stays closed while it is rebuilt for new words.
const REFRESH_GAP: Duration = Duration::from_millis(700);

/// Whether the app's screen is up after this event; `on_tile`: its tile has
/// the focus.
fn coop_up_after(up: bool, on_tile: bool, event: Happened) -> bool {
    match event {
        Happened::Selected(OPEN_EVENT) => true,
        Happened::Selected(LAUNCH_EVENT) => up || on_tile,
        Happened::Selected(EXIT_EVENT | HOME_EVENT) | Happened::Focus(_, HOME_EVENT) | Happened::Other(_, EXIT_EVENT | HOME_EVENT) => false,
        _ => up,
    }
}

/// The app, across ticks.
#[derive(Default)]
pub struct Phone {
    /// Its screen is up (its open event seen, no exit since).
    coop_up: bool,
    /// Its tile has the focus.
    on_tile: bool,
    /// The screen is being rebuilt for new words: closed at this time,
    /// opened again after `REFRESH_GAP`.
    refresh: Option<Instant>,
    /// Rows selected, for the mod to act on.
    choices: Vec<CoopChoice>,
    /// The words given out last (`MENU_LABELS`' order).
    served: Vec<String>,
    /// Why there is no app, as logged last (to log each reason once).
    said: String,
    /// The unattended probe (`phoneprobe.rs`), when asked for.
    auto: PhoneProbe,
}

impl Phone {
    /// The unattended probe, read at load.
    pub fn set_auto(&mut self, p: PhoneProbe) {
        self.auto = p;
    }

    /// The rows selected since the last call. The probe's own presses are
    /// kept to itself (they would host for real).
    pub fn take_choices(&mut self) -> Vec<CoopChoice> {
        std::mem::take(&mut self.choices)
    }

    /// Once a tick. `wanted`: the app is switched on; `status`: the
    /// session's, in short; `free`: this player stands in the world, free
    /// roaming (for the probe).
    pub fn tick(&mut self, m: &Mod, wanted: bool, status: &str, free: bool) {
        if !host::active() {
            return;
        }
        if let Err(why) = host::phone::tick(wanted || self.auto.active()) {
            if why != self.said {
                dlog!(Info, "phone", "no Co-op app on the phone: {why}; the menu key still opens the menu");
                self.said = why;
            }
            return;
        }
        let out = host::phone::is_out();
        if out {
            *in_hand() = Some(Instant::now());
        }
        let new_words = self.serve_words(status);
        let caught = host::phone::caught();
        let mut up = self.coop_up;
        for &e in &caught {
            up = coop_up_after(up, self.on_tile, e);
            if let Happened::Focus(_, app) = e {
                self.on_tile = app == OPEN_EVENT;
            }
        }
        up &= out;
        if up != self.coop_up {
            dlog!(Info, "phone", "{}", if up { "the Co-op app was opened" } else { "left the Co-op app" });
        }
        self.coop_up = up;
        if !out {
            self.refresh = None;
        }
        self.refresh_tick(new_words);
        for e in &caught {
            dlog!(Info, "phone", "phone event: {e:x?}");
        }
        if self.auto.active() {
            let want = self.auto.step(free, out, host::phone::settings_is_up(), &caught);
            self.do_for_probe(m, want);
        } else {
            self.choices.extend(caught.into_iter().filter_map(CoopChoice::of_event));
        }
    }

    fn do_for_probe(&mut self, m: &Mod, want: phoneprobe::Want) {
        if let Some(key) = want.key {
            phoneprobe::press_key(key);
        }
        for control in want.hold {
            phoneprobe::hold(m, control);
        }
        if let Some(event) = want.send {
            match host::phone::send(event) {
                Ok(()) => dlog!(Info, "phoneprobe", "sent the phone event {event:#010x}"),
                Err(e) => dlog!(Warn, "phoneprobe", "the phone event {event:#010x} can't be sent: {e}"),
            }
        }
    }

    /// Gives out the menu's words when they change. Whether they are new to
    /// a screen that may be up.
    fn serve_words(&mut self, status: &str) -> bool {
        let mut words = menu_words(status);
        if let Some(p) = PROBE_STATUS.lock().unwrap_or_else(PoisonError::into_inner).as_deref() {
            words[0] = clean(p);
        }
        if self.served == words {
            return false;
        }
        for (label, w) in MENU_LABELS.iter().zip(&words) {
            host::phone::set_words(joaat(label), w);
        }
        dlog!(Info, "phone", "the Co-op app's words: {words:?}");
        let first = self.served.is_empty();
        self.served = words.to_vec();
        !first
    }

    /// An open screen keeps the words it was built with, so for new ones it
    /// is closed and opened again.
    fn refresh_tick(&mut self, new_words: bool) {
        if new_words && self.coop_up && self.refresh.is_none() {
            match host::phone::send(EXIT_EVENT) {
                Ok(()) => self.refresh = Some(Instant::now()),
                Err(e) => dlog!(Warn, "phone", "the Co-op app can't be closed for its new words: {e}"),
            }
        } else if self.refresh.is_some_and(|at| at.elapsed() >= REFRESH_GAP) {
            self.refresh = None;
            if let Err(e) = host::phone::send(OPEN_EVENT) {
                dlog!(Warn, "phone", "the Co-op app can't be opened again: {e}");
            }
        }
    }
}

/// The app's icon: its side in pixels, and its RGBA bytes.
pub fn icon_pixels() -> (u32, &'static [u8]) {
    (ICON_SIZE, ICON)
}

fn in_hand() -> std::sync::MutexGuard<'static, Option<Instant>> {
    static IN_HAND: Mutex<Option<Instant>> = Mutex::new(None);
    IN_HAND.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the phone was out (in this player's hand) within `within`.
/// Copying the player (`CLONE_PED`) while it is crashed the game.
pub fn in_hand_within(within: Duration) -> bool {
    in_hand().is_some_and(|t| t.elapsed() < within)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_coop_screen_is_up_from_its_open_to_an_exit() {
        use Happened::{Focus, Selected};
        assert!(coop_up_after(false, false, Selected(OPEN_EVENT)));
        assert!(!coop_up_after(false, false, Focus(14, OPEN_EVENT)), "only its tile has the focus");
        assert!(coop_up_after(false, true, Selected(LAUNCH_EVENT)), "Enter on its tile");
        assert!(!coop_up_after(false, false, Selected(LAUNCH_EVENT)), "another tile's app");
        assert!(coop_up_after(true, false, Selected(joaat("COOP_HOST"))));
        assert!(!coop_up_after(true, true, Selected(joaat("EXIT"))));
        assert!(!coop_up_after(true, false, Focus(0, 0xde4c_1007)));
        assert!(!coop_up_after(false, false, Selected(2_768_156_407)));
        assert_eq!(LAUNCH_EVENT, joaat("LaunchFocusedApp"));
    }

    #[test]
    fn menu_words_follow_the_session() {
        let w = menu_words("not in one");
        assert_eq!(w[0], "Not in a session");
        assert_eq!(w[1], "Host a session");
        let w = menu_words("hosting, connected");
        assert_eq!(w[0], "Hosting, connected");
        assert_eq!(w[1], "Hosting now");
        assert_eq!(w[3], "You and your friend");
        assert_eq!(menu_words("joined")[3], "You and your friend");
        assert_eq!(clean("a\nb"), "ab");
        assert_eq!(clean(""), "-");
    }

    fn pixel(p: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [p[i], p[i + 1], p[i + 2], p[i + 3]]
    }

    #[test]
    fn the_icon_is_the_picture_with_clear_corners() {
        let (p, n) = (ICON, ICON_SIZE);
        assert_eq!(p.len(), (n * n * 4) as usize);
        assert_eq!(pixel(p, n, 0, 0)[3], 0, "clear in the corner");
        assert_eq!(pixel(p, n, n - 1, n - 1)[3], 0, "clear in the far corner");
        let mid = pixel(p, n, n / 2, n / 8);
        assert_eq!(mid[3], 255, "solid inside");
        assert!(mid[0] < 80 && mid[1] < 80, "the dark fill near the top: {mid:?}");
    }

    #[test]
    fn names_hash_as_the_game_does() {
        assert_eq!(joaat("INPUT_PHONE"), 0x4CF8_71D0);
        assert_eq!(joaat("INPUT_JUMP"), 0xD9D0_E1C0);
        assert_eq!(joaat("INPUT_FRONTEND_ACCEPT"), 0xC7B5_340A);
    }
}
