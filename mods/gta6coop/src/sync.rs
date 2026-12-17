//! What this game tells the other one, and the host's world on the guest.
//!
//! The clock and weather follow SixM's way (`mods/sixm/src/combat.rs`,
//! `world.rs`, GPL-3.0-or-later): stop the guest's clock and set it to the
//! host's once a second, and hold the weather at the host's blend.

use std::time::{Duration, Instant};

use coop_net::{PlayerState, Role, Rules, Session, Vehicle, WorldState};
use larp_mod_api::{Guid, Mod, Vector3};

use crate::debug::dlog;
use crate::world;

/// How often the host sends, and the guest applies, the world.
const WORLD_EVERY: Duration = Duration::from_secs(1);

fn arr(v: Vector3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// What only a frame-by-frame look catches: shots (the game says so only on
/// the frame one leaves) and the last aim point.
#[derive(Default)]
pub struct Latch {
    shots: u32,
    aim: Option<Vector3>,
}

impl Latch {
    /// Every frame.
    pub fn frame(&mut self, m: &Mod, me: Guid) {
        let shot = world::shooting(m, me);
        if shot {
            self.shots += 1;
        }
        if shot || world::free_aiming(m) {
            self.aim = world::aim_point(m).or(self.aim);
        }
    }

    /// The shots since the last take, and starts again.
    fn take(&mut self) -> (u8, Option<Vector3>) {
        let shots = std::mem::take(&mut self.shots).min(u32::from(u8::MAX)) as u8;
        (shots, self.aim.take())
    }
}

/// This player's state now; `None` until the game has a player in the world.
pub fn sample(m: &Mod, me: Guid, latch: &mut Latch) -> Option<PlayerState> {
    use coop_net::flags as f;
    let pos = world::coords(m, me)?;
    let vehicle = world::vehicle_of(m, me).and_then(|car| {
        let seat = world::seat_of(m, me, car).unwrap_or(-1);
        let driver = seat == -1;
        Some(Vehicle {
            model: world::model_of(m, car)?,
            seat,
            pos: arr(world::coords(m, car)?),
            rot: arr(world::rotation(m, car)?),
            vel: arr(world::velocity(m, car).unwrap_or(Vector3::new(0.0, 0.0, 0.0))),
            // The car's own details only from its driver.
            doors: if driver { world::open_doors(m, car) } else { 0 },
            engine: driver && world::engine_running(m, car),
            body: if driver { world::body(m, car) } else { None },
            siren: driver && world::siren_on(m, car),
        })
    });
    let (shots, aim) = latch.take();
    let mut flags = world::body_flags(m, me);
    let aiming = world::free_aiming(m);
    if aiming {
        flags |= f::AIMING;
    }
    if shots > 0 {
        flags |= f::SHOOTING;
    }
    let aim = if aiming || shots > 0 { aim.or_else(|| world::aim_point(m)).map(arr) } else { None };
    let scene = world::watching_scene(m);
    Some(PlayerState {
        pos: arr(pos),
        vel: arr(world::velocity(m, me).unwrap_or(Vector3::new(0.0, 0.0, 0.0))),
        heading: world::heading(m, me).unwrap_or(0.0),
        model: world::model_of(m, me).unwrap_or(0),
        vehicle,
        scene,
        dead: world::is_dead(m, me),
        flags,
        weapon: world::weapon(m, me),
        aim,
        shots,
        health: world::health(m, me).unwrap_or(0),
        max_health: world::max_health(m, me).unwrap_or(0),
        wanted: world::wanted(m, me).unwrap_or(0),
        waypoint: world::waypoint(m).map(arr),
        // Loading, paused, cutscene or mission: see `story.rs`.
        activity: crate::story::activity(m, scene),
        // This build has no native to read armour (no GET_PED_ARMOUR in the
        // catalogue), so none is sent.
        armour: 0,
    })
}

/// The protagonist this player's model is, if it is one.
pub fn role_of_model(model: u64) -> Option<Role> {
    match model {
        world::JASON => Some(Role::Jason),
        world::LUCIA => Some(Role::Lucia),
        _ => None,
    }
}

/// The host's clock and weather on the guest's game.
#[derive(Default)]
pub struct WorldSync {
    /// Whether this game's clock and weather are held by us now.
    held: bool,
    last: Option<Instant>,
    /// What was last applied (guest) or sent (host), to log changes.
    applied: Option<WorldState>,
}

/// Seconds between two times of day, the short way round.
fn clock_gap(a: &WorldState, b: &WorldState) -> u32 {
    let s = |w: &WorldState| u32::from(w.hour) * 3600 + u32::from(w.minute) * 60 + u32::from(w.second);
    let d = s(a).abs_diff(s(b));
    d.min(86_400 - d)
}

/// The two weathers of a (from, to, how far) transition, without how far:
/// it moves every second.
fn kinds(w: Option<(u32, u32, f32)>) -> Option<(u32, u32)> {
    w.map(|(from, to, _)| (from, to))
}

impl WorldSync {
    /// On the host: sends the world and the rules once a second.
    pub fn host_tick(&mut self, m: &Mod, session: &Session, rules: Rules) {
        if self.last.is_some_and(|t| t.elapsed() < WORLD_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        match world::clock(m) {
            Some((hour, minute, second)) => {
                let w = WorldState { hour, minute, second, weather: world::weather(m), rules };
                // Only a change of weather, not each step of a transition between two.
                if self.applied.is_none_or(|was| kinds(was.weather) != kinds(w.weather)) {
                    dlog!(Info, "world", "host weather now {:?} at {hour:02}:{minute:02}:{second:02}", w.weather);
                }
                dlog!(Trace, "world", "sending {w:?}");
                session.send_world(&w);
                self.applied = Some(w);
            }
            None => dlog!(Debug, "world", "could not read this game's clock to send"),
        }
    }

    /// On the guest: applies the host's world once a second, unless this
    /// game shows a cutscene (the story sets its own time for those).
    pub fn guest_tick(&mut self, m: &Mod, host: Option<&WorldState>, local_scene: bool) {
        let Some(w) = host else { return };
        if local_scene || self.last.is_some_and(|t| t.elapsed() < WORLD_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        let mine = world::clock(m).map(|(hour, minute, second)| WorldState { hour, minute, second, weather: world::weather(m), rules: w.rules });
        world::pause_clock(m, true);
        world::set_clock(m, w.hour, w.minute, w.second);
        if let Some((a, b, f)) = w.weather
            && !world::set_weather(m, a, b, f)
        {
            dlog!(Debug, "world", "SET_CURR_WEATHER_STATE refused {:?}", w.weather);
        }
        if !self.held {
            self.held = true;
            dlog!(Info, "world", "following the host's time and weather: {w:?}; this game had {mine:?}");
            m.log("sync: following the host's time and weather");
        } else {
            if let Some(mine) = mine {
                // A paused clock should still read what was set a second ago.
                let gap = clock_gap(&mine, w);
                if gap > 120 {
                    dlog!(Info, "world", "this game's clock had drifted {gap} s from the host's (the story set it?): {mine:?} -> {w:?}");
                }
            }
            if self.applied.is_some_and(|was| kinds(was.weather) != kinds(w.weather)) {
                dlog!(Info, "world", "host weather changed to {:?}", w.weather);
            }
        }
        dlog!(Trace, "world", "applied {w:?}");
        self.applied = Some(*w);
    }

    /// Gives the clock and weather back to this game.
    pub fn release(&mut self, m: &Mod) {
        if self.held {
            world::pause_clock(m, false);
            world::release_weather(m);
            dlog!(Info, "world", "this game's own time and weather again");
            m.log("sync: this game's own time and weather again");
        }
        *self = WorldSync::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_protagonists_are_recognised() {
        assert_eq!(role_of_model(world::JASON), Some(Role::Jason));
        assert_eq!(role_of_model(world::LUCIA), Some(Role::Lucia));
        assert_eq!(role_of_model(0x1234), None);
    }

    #[test]
    fn clock_gaps_go_the_short_way_round() {
        let at = |hour, minute| WorldState { hour, minute, second: 0, weather: None, rules: Rules::default() };
        assert_eq!(clock_gap(&at(23, 59), &at(0, 1)), 120);
        assert_eq!(clock_gap(&at(12, 0), &at(12, 30)), 1800);
    }
}
