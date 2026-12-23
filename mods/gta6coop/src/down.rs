//! How somebody who is down lies there: a ragdoll, for this player and for
//! the partner's stand-in alike.
//!
//! `TASK_KNOCKED_OUT(ped, duration, permanent)` is the game's own way to
//! knock a ped out. Given again to one already out it only sets the time
//! left (read in the game's code, title+0x44e3090), so it is renewed while
//! they are down, and they would come round by themselves if the mod stopped.
//! When the ped does not go limp, they kneel instead, as before 0.4.1.

use std::time::{Duration, Instant};

use larp_mod_api::{Guid, Mod, Vector3};

use crate::debug::dlog;
use crate::world;

/// Knocked out (or kneeling) again this often.
const AGAIN: Duration = Duration::from_millis(1400);
/// For this long each time (ms).
const OUT_MS: i32 = 5000;
const KNEEL_MS: i32 = 2000;
/// Not limp by now: the game did not take it.
const LIMP_BY: Duration = Duration::from_millis(1500);

/// A standing ped's place is this far above the ground under it.
const STANDS_M: f32 = 1.0;
/// A limp ped's place was 0.87 m lower than standing (2026-12-23).
const LIMP_LOWER_M: f32 = 0.87;
/// Ground this much above a limp ped's place is a floor or roof overhead.
const OVERHEAD_M: f32 = 0.6;

/// The height to stand a ped up at, from its height lying there and the
/// ground found under it. None when it is high enough as it is. Stood up
/// from a limp body's height, it is half in the ground and falls through.
fn standing_z(z: f32, limp: bool, ground: Option<f32>) -> Option<f32> {
    match ground.filter(|g| *g <= z + OVERHEAD_M) {
        Some(g) => (z < g + STANDS_M - 0.2).then_some(g + STANDS_M),
        None => limp.then_some(z + LIMP_LOWER_M),
    }
}

/// Ends the knock-out of a ped held down on foot, standing on the ground.
pub fn stand_up(m: &Mod, ped: Guid, who: &str) {
    let (at, limp) = (world::coords(m, ped), world::is_ragdoll(m, ped));
    world::stop(m, ped);
    let Some(at) = at else { return };
    if let Some(z) = standing_z(at.z, limp, world::ground_z(m, at)) {
        dlog!(Info, "down", "{who}: stood up {:.2} m higher (limp {limp})", z - at.z);
        world::place(m, ped, Vector3::new(at.x, at.y, z), world::heading(m, ped).unwrap_or(0.0));
    }
}

/// What to do with the ped this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    KnockOut,
    Kneel,
}

/// One spell of being down.
#[derive(Clone, Copy, Debug)]
struct Spell {
    since: Instant,
    last: Option<Instant>,
    /// The ped was seen limp.
    limp: bool,
    /// It never went limp: kneeling instead.
    kneels: bool,
}

impl Spell {
    fn new(now: Instant) -> Self {
        Spell { since: now, last: None, limp: false, kneels: false }
    }

    /// One frame. Lying still, a ped may stop counting as a ragdoll, so
    /// having been one is enough.
    fn step(&mut self, limp: bool, now: Instant) -> Act {
        self.limp |= limp;
        if !self.limp && !self.kneels && now.saturating_duration_since(self.since) >= LIMP_BY {
            self.kneels = true;
            self.last = None;
        }
        if self.last.is_some_and(|t| now.saturating_duration_since(t) < AGAIN) {
            return Act::Nothing;
        }
        self.last = Some(now);
        if self.kneels { Act::Kneel } else { Act::KnockOut }
    }
}

/// Keeps one ped down.
#[derive(Default)]
pub struct Down {
    spell: Option<Spell>,
}

impl Down {
    /// Each frame while `ped` is down and on foot. `who` is for the log;
    /// `freeze`: hold them in place when kneeling (this player could walk).
    pub fn hold(&mut self, m: &Mod, ped: Guid, who: &str, freeze: bool) {
        let now = Instant::now();
        let s = self.spell.get_or_insert_with(|| {
            dlog!(Info, "down", "{who}: knocking out (TASK_KNOCKED_OUT)");
            Spell::new(now)
        });
        let (was_limp, knelt) = (s.limp, s.kneels);
        let act = s.step(!was_limp && !knelt && world::is_ragdoll(m, ped), now);
        if s.limp && !was_limp {
            dlog!(Info, "down", "{who}: limp after {:.2} s", now.duration_since(s.since).as_secs_f32());
        }
        if s.kneels && !knelt {
            dlog!(Warn, "down", "{who}: did not go limp in {:.1} s: kneeling instead", LIMP_BY.as_secs_f32());
            if freeze {
                world::freeze(m, ped, true);
            }
        }
        match act {
            Act::Nothing => {}
            Act::KnockOut => world::knock_out(m, ped, OUT_MS, false),
            Act::Kneel => world::duck(m, ped, KNEEL_MS),
        }
    }

    /// Whether it is being kept down already.
    pub fn held(&self) -> bool {
        self.spell.is_some()
    }

    /// The ped was put elsewhere, which ended its task: out again at once.
    pub fn moved(&mut self) {
        if let Some(s) = &mut self.spell {
            s.last = None;
        }
    }

    /// Up again, or gone. True when they were being held down.
    pub fn end(&mut self) -> bool {
        self.spell.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn knocked_out_at_once_and_renewed_before_it_ends() {
        let t0 = Instant::now();
        let mut s = Spell::new(t0);
        assert_eq!(s.step(false, t0), Act::KnockOut);
        assert_eq!(s.step(true, ms(t0, 100)), Act::Nothing);
        assert_eq!(s.step(true, ms(t0, 1400)), Act::KnockOut);
        assert!(AGAIN.as_millis() * 2 < OUT_MS as u128, "a missed renewal must not wake them");
    }

    #[test]
    fn stood_up_on_the_ground_not_in_it() {
        assert_eq!(standing_z(3.42, true, Some(3.4)), Some(4.4), "limp: lifted");
        assert_eq!(standing_z(3.42, false, Some(3.4)), Some(4.4), "still low, though no longer limp");
        assert_eq!(standing_z(4.4, false, Some(3.4)), None, "at standing height already");
        assert_eq!(standing_z(3.42, true, Some(6.0)), Some(3.42 + LIMP_LOWER_M), "a floor overhead is not the ground");
        assert_eq!(standing_z(3.42, true, None), Some(3.42 + LIMP_LOWER_M));
        assert_eq!(standing_z(3.42, false, None), None);
    }

    #[test]
    fn lying_still_is_not_a_failure() {
        let t0 = Instant::now();
        let mut s = Spell::new(t0);
        s.step(true, ms(t0, 50));
        assert_eq!(s.step(false, ms(t0, 30_000)), Act::KnockOut);
        assert!(!s.kneels);
    }

    #[test]
    fn kneels_when_the_game_does_not_take_it() {
        let t0 = Instant::now();
        let mut s = Spell::new(t0);
        assert_eq!(s.step(false, t0), Act::KnockOut);
        assert_eq!(s.step(false, ms(t0, 1500)), Act::Kneel);
        assert_eq!(s.step(false, ms(t0, 1600)), Act::Nothing);
        assert_eq!(s.step(false, ms(t0, 2900)), Act::Kneel);
    }
}
