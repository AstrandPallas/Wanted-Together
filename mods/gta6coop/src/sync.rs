//! What this game tells the other one, and the host's world on the guest.
//!
//! The clock and weather follow SixM's way (`mods/sixm/src/combat.rs`,
//! `world.rs`, GPL-3.0-or-later): stop the guest's clock and set it to the
//! host's once a second, and hold the weather at the host's blend.
//!
//! The calendar date goes along too (`GET_CLOCK_DAY_OF_MONTH`,
//! `GET_CLOCK_MONTH`, `GET_CLOCK_YEAR`, `SET_CLOCK_DATE`). None of those is
//! confirmed in this build yet: the first answers are logged, a date that
//! makes no sense is never sent or set, and the guest stops setting it if
//! three tries in a row do not take.

use std::time::{Duration, Instant};

use coop_net::{PlayerState, Role, Rules, Session, Vehicle, WorldState};
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Result4, Vector3};

use crate::debug::dlog;
use crate::world;

/// Calls native `NAME` and counts the call, and any failure, in the log.
macro_rules! nat {
    ($m:expr, $name:ident, $args:expr) => {
        call($m, n::$name, stringify!($name), $args)
    };
}

fn call(m: &Mod, hash: u64, name: &'static str, args: &Args) -> Option<Result4> {
    let r = m.call(hash, args);
    crate::debug::native(name, r.is_some());
    r
}

/// The natives this module calls itself (the rest go through `world.rs`),
/// to check against the game at load.
pub const NATIVES: &[(&str, u64)] = &[
    ("GET_CLOCK_DAY_OF_MONTH", n::GET_CLOCK_DAY_OF_MONTH),
    ("GET_CLOCK_MONTH", n::GET_CLOCK_MONTH),
    ("GET_CLOCK_YEAR", n::GET_CLOCK_YEAR),
    ("SET_CLOCK_DATE", n::SET_CLOCK_DATE),
];

/// A calendar date as the game counts it: day of month (1-31), month (0-11),
/// year.
pub type Date = (u8, u8, u16);

/// The years a date may have and still be taken for real.
const YEARS: std::ops::RangeInclusive<i32> = 1900..=2200;
/// Failed tries in a row after which the guest stops setting the date.
const DATE_TRIES: u8 = 3;

/// Days in month `month` (0-11) of `year`.
fn days_in(month: u8, year: u16) -> u8 {
    match month {
        1 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        1 => 28,
        3 | 5 | 8 | 10 => 30,
        _ => 31,
    }
}

/// The date the three clock reads add up to, if it is a real one.
fn date_of(day: i32, month: i32, year: i32) -> Option<Date> {
    if !(0..12).contains(&month) || !YEARS.contains(&year) {
        return None;
    }
    let (month, year) = (month as u8, year as u16);
    (1..=i32::from(days_in(month, year)))
        .contains(&day)
        .then_some((day as u8, month, year))
}

/// Whether a date from the other game is one to set.
fn date_sane(d: Date) -> bool {
    date_of(i32::from(d.0), i32::from(d.1), i32::from(d.2)).is_some()
}

/// This game's calendar date; `None` when it cannot be read or makes no sense.
/// `raw` gets what the natives said, for the log.
fn read_date(m: &Mod, raw: &mut Option<(i32, i32, i32)>) -> Option<Date> {
    let day = nat!(m, GET_CLOCK_DAY_OF_MONTH, &Args::new())?.int();
    let month = nat!(m, GET_CLOCK_MONTH, &Args::new())?.int();
    let year = nat!(m, GET_CLOCK_YEAR, &Args::new())?.int();
    *raw = Some((day, month, year));
    date_of(day, month, year)
}

/// What the host's game sends with its world besides the clock and weather,
/// from other features (`savesync.rs`, `crowd/`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostExtras {
    /// [`WorldState::save`].
    pub save: Option<u64>,
    /// [`WorldState::crowd`].
    pub crowd: bool,
}

/// What the guest knows about setting the host's date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DateApply {
    /// Not tried yet.
    #[default]
    Untried,
    /// Set to this; whether it took is looked at next time.
    Set { to: Date, misses: u8 },
    /// Given up: the game does not keep the date set.
    Off,
}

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
    flags |= crate::moves::sample(m, me, flags);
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
    /// The first date answer has been logged (host: the read; guest: the
    /// set taking).
    date_told: bool,
    /// The guest's setting of the host's date.
    date: DateApply,
}

/// Seconds between two times of day, the short way round.
fn clock_gap(a: &WorldState, b: &WorldState) -> u32 {
    let s = |w: &WorldState| u32::from(w.hour) * 3600 + u32::from(w.minute) * 60 + u32::from(w.second);
    let d = s(a).abs_diff(s(b));
    d.min(86_400 - d)
}

/// A weather blend for the log, by the game's names: "AM_Sunny_Sp -> AM_Shower_Clear_Sp at 40%".
fn weather_text(w: Option<(u32, u32, f32)>) -> String {
    match w {
        Some((a, b, _)) if a == b => crate::weather_names::name(a),
        Some((a, b, f)) => format!("{} -> {} at {:.0}%", crate::weather_names::name(a), crate::weather_names::name(b), f * 100.0),
        None => "unreadable".into(),
    }
}

/// The two weathers of a (from, to, how far) transition, without how far:
/// it moves every second.
fn kinds(w: Option<(u32, u32, f32)>) -> Option<(u32, u32)> {
    w.map(|(from, to, _)| (from, to))
}

impl WorldSync {
    /// On the host: sends the world (clock, weather, date), the rules and
    /// `extras` once a second.
    pub fn host_tick_with(&mut self, m: &Mod, session: &Session, rules: Rules, extras: HostExtras) {
        if self.last.is_some_and(|t| t.elapsed() < WORLD_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        match world::clock(m) {
            Some((hour, minute, second)) => {
                let date = self.host_date(m);
                let w = WorldState {
                    hour,
                    minute,
                    second,
                    weather: world::weather(m),
                    rules,
                    date,
                    save: extras.save,
                    crowd: extras.crowd,
                    ..WorldState::default()
                };
                // Only a change of weather, not each step of a transition between two.
                if self.applied.is_none_or(|was| kinds(was.weather) != kinds(w.weather)) {
                    dlog!(Info, "world", "host weather now {} at {hour:02}:{minute:02}:{second:02}", weather_text(w.weather));
                }
                if let Some(was) = self.applied
                    && was.date != w.date
                {
                    dlog!(
                        Info,
                        "world",
                        "host date now {:?} (was {:?})",
                        w.date,
                        was.date
                    );
                }
                dlog!(Trace, "world", "sending {w:?}");
                session.send_world(&w);
                self.applied = Some(w);
            }
            None => dlog!(Debug, "world", "could not read this game's clock to send"),
        }
    }

    /// The host's date to send, logging the first answer of the natives.
    fn host_date(&mut self, m: &Mod) -> Option<Date> {
        let mut raw = None;
        let date = read_date(m, &mut raw);
        if !self.date_told {
            self.date_told = true;
            match (date, raw) {
                (Some(d), _) => dlog!(
                    Info,
                    "world",
                    "GET_CLOCK_DAY_OF_MONTH/MONTH/YEAR answer {d:?} (day, month 0-11, year; not yet confirmed in this build)"
                ),
                (None, Some(r)) => dlog!(
                    Warn,
                    "world",
                    "the clock date natives answer {r:?}, which is not a date: no date is sent while that lasts"
                ),
                (None, None) => dlog!(
                    Warn,
                    "world",
                    "the clock date natives could not be called: no date is sent"
                ),
            }
        }
        date
    }

    /// On the guest: sets the host's date when this game's differs, and
    /// gives up after [`DATE_TRIES`] tries in a row that do not take.
    fn guest_date(&mut self, m: &Mod, host: Option<Date>) {
        let Some(want) = host.filter(|&d| date_sane(d)) else {
            if let Some(d) = host {
                dlog!(
                    Debug,
                    "world",
                    "the host sent a date that makes no sense, not set: {d:?}"
                );
            }
            return;
        };
        if self.date == DateApply::Off {
            return;
        }
        let mut raw = None;
        let mine = read_date(m, &mut raw);
        if mine == Some(want) {
            if let DateApply::Set { to, misses } = self.date
                && to == want
                && misses == 0
                && !self.date_told
            {
                self.date_told = true;
                dlog!(
                    Info,
                    "world",
                    "SET_CLOCK_DATE took: this game's date is the host's {want:?}"
                );
            }
            self.date = match self.date {
                DateApply::Set { to, .. } if to == want => DateApply::Set { to, misses: 0 },
                other => other,
            };
            return;
        }
        // Set before and still not the host's: count a miss.
        let misses = match self.date {
            DateApply::Set { to, misses } if to == want => misses + 1,
            _ => 0,
        };
        if misses >= DATE_TRIES {
            dlog!(
                Warn,
                "world",
                "SET_CLOCK_DATE{want:?} did not take {DATE_TRIES} times (this game reads {raw:?}): no longer setting the date"
            );
            self.date = DateApply::Off;
            return;
        }
        let r = nat!(
            m,
            SET_CLOCK_DATE,
            &Args::new()
                .int(i32::from(want.0))
                .int(i32::from(want.1))
                .int(i32::from(want.2))
        );
        if self.date == DateApply::Untried {
            dlog!(
                Info,
                "world",
                "SET_CLOCK_DATE{want:?} (day, month 0-11, year) {}; this game had {raw:?} (untested in this build)",
                if r.is_some() {
                    "called"
                } else {
                    "could not be called"
                }
            );
        } else if misses == 0 {
            dlog!(
                Info,
                "world",
                "host date changed: setting {want:?}; this game had {raw:?}"
            );
        }
        if r.is_none() {
            dlog!(
                Warn,
                "world",
                "SET_CLOCK_DATE could not be called: the date is not followed"
            );
            self.date = DateApply::Off;
            return;
        }
        self.date = DateApply::Set { to: want, misses };
    }

    /// On the guest: applies the host's world once a second, unless this
    /// game shows a cutscene (the story sets its own time for those).
    pub fn guest_tick(&mut self, m: &Mod, host: Option<&WorldState>, local_scene: bool) {
        let Some(w) = host else { return };
        if local_scene || self.last.is_some_and(|t| t.elapsed() < WORLD_EVERY) {
            return;
        }
        self.last = Some(Instant::now());
        let mine = world::clock(m).map(|(hour, minute, second)| WorldState {
            hour,
            minute,
            second,
            weather: world::weather(m),
            rules: w.rules,
            ..WorldState::default()
        });
        world::pause_clock(m, true);
        world::set_clock(m, w.hour, w.minute, w.second);
        if let Some((a, b, f)) = w.weather
            && !world::set_weather(m, a, b, f)
        {
            dlog!(Debug, "world", "SET_CURR_WEATHER_STATE refused {}", weather_text(w.weather));
        }
        self.guest_date(m, w.date);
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
                dlog!(Info, "world", "host weather changed to {}", weather_text(w.weather));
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
    fn weather_reads_by_name() {
        assert_eq!(weather_text(Some((1548152657, 1548152657, 0.0))), "AM_Sunny_Sp");
        assert_eq!(weather_text(Some((1548152657, 2316897755, 0.4))), "AM_Sunny_Sp -> AM_Shower_Clear_Sp at 40%");
        assert_eq!(weather_text(None), "unreadable");
    }

    #[test]
    fn the_protagonists_are_recognised() {
        assert_eq!(role_of_model(world::JASON), Some(Role::Jason));
        assert_eq!(role_of_model(world::LUCIA), Some(Role::Lucia));
        assert_eq!(role_of_model(0x1234), None);
    }

    #[test]
    fn clock_gaps_go_the_short_way_round() {
        let at = |hour, minute| WorldState {
            hour,
            minute,
            second: 0,
            weather: None,
            rules: Rules::default(),
            ..WorldState::default()
        };
        assert_eq!(clock_gap(&at(23, 59), &at(0, 1)), 120);
        assert_eq!(clock_gap(&at(12, 0), &at(12, 30)), 1800);
    }

    #[test]
    fn only_real_dates_are_taken() {
        assert_eq!(date_of(17, 11, 2026), Some((17, 11, 2026)));
        assert_eq!(date_of(1, 0, 2026), Some((1, 0, 2026)));
        assert_eq!(date_of(31, 0, 2026), Some((31, 0, 2026)));
        // Months count from 0: 12 is no month, and April (3) has 30 days.
        assert_eq!(date_of(1, 12, 2026), None);
        assert_eq!(date_of(31, 3, 2026), None);
        assert_eq!(date_of(30, 3, 2026), Some((30, 3, 2026)));
        assert_eq!(date_of(0, 5, 2026), None);
        assert_eq!(date_of(-1, -1, -1), None);
        assert_eq!(
            date_of(1, 1, 0),
            None,
            "a year of 0 is a native that answered nothing"
        );
        assert_eq!(date_of(15, 6, 100_000), None);
    }

    #[test]
    fn february_follows_leap_years() {
        assert_eq!(date_of(29, 1, 2024), Some((29, 1, 2024)));
        assert_eq!(date_of(29, 1, 2026), None);
        assert_eq!(date_of(29, 1, 2000), Some((29, 1, 2000)));
        assert_eq!(date_of(29, 1, 2100), None);
    }

    #[test]
    fn a_nonsense_date_from_the_host_is_never_set() {
        assert!(date_sane((17, 11, 2026)));
        assert!(!date_sane((32, 0, 2026)));
        assert!(!date_sane((31, 1, 2026)));
        assert!(!date_sane((1, 12, 2026)));
        assert!(!date_sane((1, 0, 0)));
    }

    #[test]
    fn the_extras_default_to_nothing() {
        assert_eq!(
            HostExtras::default(),
            HostExtras {
                save: None,
                crowd: false
            }
        );
    }
}
