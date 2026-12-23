//! The Co-op app on the game's own phone.
//!
//! The phone is the game's all the way: a script fills its home screen with
//! tiles, an app is a screen in the game's UI files, and what is pressed
//! goes around as events. The game has one app nobody uses, which only
//! shows a picture. That one becomes ours:
//!
//! - its screen is a menu of ours ([`files`] puts it in as the game loads it),
//! - its tile is put on the home screen with the others ([`home`]),
//! - its words and pictures are given out by us ([`words`], [`pictures`]),
//! - what is pressed on it is heard, and it can be opened or closed, through
//!   the phone's events ([`events`]).
//!
//! Everything is at a fixed place of the game build it was read from. The
//! code at each is looked at before anything is changed: on another build
//! there is no app, and the game is left alone.
//!
//! Much of what is known here about the phone was worked out by VISE (MIT,
//! https://github.com/letilav0/VISE); see ATTRIBUTION.md.

mod events;
mod files;
mod home;
mod pictures;
mod words;

use std::sync::OnceLock;

pub use events::{Happened, caught, send};
pub use home::{is_out, settings_is_up};
pub use words::set as set_words;

use super::{game_base, guard, say, thread};
use crate::phone::joaat;

/// The id of the game's picture app, which its tile and the event that
/// opens it both go by.
pub const APP: u32 = 302_610_546;
/// The label under its tile, and the name of its icon.
const TILE_LABEL: u32 = joaat("GTA6COOP_APP");
const ICON: &str = "gta6coop_phone_icon";
/// The picture at the top of its screen, as our screen file names it.
const SCREEN_PICTURE: &str = "gta6coop_screen";

/// A function of the game: its place, and how it starts.
struct Fun(usize, &'static [u8]);

impl Fun {
    /// Its address, when the code there is what it should be.
    fn find(&self, base: usize) -> Result<usize, String> {
        let at = base + self.0;
        if thread::starts_with(at, self.1) { Ok(at) } else { Err(format!("the game's code at {:#x} is not the one known", self.0)) }
    }
}

/// Whether the app can be there: set once, by [`start`].
static STARTED: OnceLock<Result<(), String>> = OnceLock::new();

/// Whether all the game's code used here is what is known, before any of it
/// is touched.
fn check(base: usize) -> Result<(), String> {
    [files::check, words::check, pictures::check, events::check, home::check].iter().try_for_each(|check| check(base))
}

/// Puts everything in place, as soon as the game's code is there (before it
/// loads the phone's files).
pub fn start() {
    let done = game_base().ok_or_else(|| "no game".to_string()).and_then(|base| {
        check(base)?;
        for start in [files::start, words::start, pictures::start, events::start, home::start] {
            start(base)?;
        }
        Ok(())
    });
    match &done {
        Ok(()) => say("phone: ready for the Co-op app"),
        Err(why) => say(&format!("phone: no Co-op app: {why}")),
    }
    let _ = STARTED.set(done);
}

/// Whether the Co-op app can be on the phone; if not, why.
pub fn ready() -> Result<(), String> {
    STARTED.get().cloned().unwrap_or_else(|| Err("the mod runs under another host".into()))
}

/// Once a tick: has the app's tile on the home screen (from the next time
/// the phone is taken out) or not.
pub fn tick(wanted: bool) -> Result<(), String> {
    ready()?;
    if wanted {
        files::fetch();
        let (side, icon) = crate::phone::icon_pixels();
        words::set(TILE_LABEL, "Co-op");
        pictures::add(SCREEN_PICTURE, side, side, icon)?;
        home::want(Some(pictures::add(ICON, side, side, icon)?));
    } else {
        home::want(None);
    }
    Ok(())
}

/// Runs `f`, which calls into the game. A fault in it comes back as an
/// error, with the game's lock as it was before.
fn guarded<T, F: FnOnce() -> T>(f: F) -> Result<T, String> {
    struct Job<F, T> {
        f: Option<F>,
        out: Option<T>,
    }
    extern "C" fn run<F: FnOnce() -> T, T>(job: &mut Job<F, T>, _: usize) {
        if let Some(f) = job.f.take() {
            job.out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok();
        }
    }
    let lock = thread::game_lock().ok_or("the game's lock isn't known")?;
    let held = lock.held();
    let mut job = Job { f: Some(f), out: None };
    // SAFETY: `run` with its own argument.
    match unsafe { guard::call(run::<F, T> as *const () as usize, &raw mut job as usize, 0) } {
        Ok(()) => job.out.ok_or_else(|| "it failed".into()),
        Err(fault) => {
            lock.back_to(held);
            Err(format!("a fault: {}", super::run::describe(&fault)))
        }
    }
}

/// Runs `f` holding the lock the game's UI works under. Only on a thread
/// that runs the game's scripts, inside [`guarded`].
fn locked<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    let lock = thread::game_lock().ok_or("the game's lock isn't known")?;
    if !thread::runs_scripts() {
        return Err("not on a thread that runs scripts".into());
    }
    lock.take();
    let out = f();
    lock.release();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::image::tests::cached_image;

    /// Against the real game (see [`cached_image`]).
    #[test]
    fn the_games_code_is_the_one_known() {
        let Some(image) = cached_image() else { return };
        check(image.as_ptr() as usize).unwrap();
        for f in [files::HOOKED, words::HOOKED, pictures::HOOKED, events::HOOKED].concat() {
            assert!(super::super::detour::steal(&image[f..f + 64]).is_some(), "{f:#x} can be hooked");
        }
        assert!(check(image.as_ptr() as usize + 0x1000).is_err());
    }
}
