//! The guest takes over the story's own ped of their character, on the
//! host's game (step 4 of the plan, an experiment).
//!
//! When a mission has both leads, the host's game makes the other one as
//! an AI ped (Lucia for a Jason host). The mission waits for *that* ped:
//! "Lucia reached the door", "Lucia is in the car". A stand-in made by the
//! mod can't set those off. So on the host, this finds that ped and, once
//! the guest walks up to it, steers it from the guest's movement in place
//! of the stand-in, which is hidden meanwhile. The mission's own triggers
//! may then fire, since its own ped is the one moving.
//!
//! Modes (`mod coop companion off|watch|drive`, or the menu):
//! - **watch** (the default): finds the ped and logs what it can about it,
//!   steering nothing. Safe.
//! - **drive**: takes the ped over while the guest is within [`TAKE_M`] of
//!   it, on foot, with nobody in a cutscene, and lets go when any of that
//!   stops being true, or the ped goes. Each take-over and let-go marks the
//!   moment in both logs (with a dump), so a test can be read afterwards.
//! - **off**.
//!
//! What it does not do yet: cars (it lets go when the guest gets in one),
//! shots (the ped raises its weapon where they aim; the guest's own game
//! still decides what their shots hit), and anything on the guest's
//! screen beyond the copy of the host's street, which leaves this ped out
//! while it is taken over.
//!
//! Unknowns, each logged: whether the ped is found by its model near the
//! host (`GET_PED_NEARBY_PEDS`, tested), whether the mission's own tasks
//! fight the go-to orders (the log says how far the ped drifts from the
//! guest), and what the `PERSCHAR` natives say about it
//! (`mod coop companion probe`, IDA-only natives: may crash the game).

use std::time::{Duration, Instant};

use coop_net::{PlayerState, flags};
use larp_mod_api::menu::Ui;
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Result4, Vector3};

use crate::debug::{self, dlog};
use crate::feature::{Feature, Frame};
use crate::partner::{self, Order};
use crate::world;

/// How often the ped is looked for, while it isn't known.
const SEARCH_EVERY: Duration = Duration::from_secs(1);
/// The guest takes the ped over within this of it.
pub const TAKE_M: f32 = 4.0;
/// The ped is let go when, after a snap, it is still this far from the
/// guest (the mission holds it somewhere).
const LOSE_M: f32 = 12.0;
/// Snaps in a row, each within this of the last, before it is let go
/// (the mission keeps putting it back).
const SNAPS_TO_LOSE: u32 = 4;
const SNAP_WINDOW: Duration = Duration::from_secs(3);
/// After a let-go, no take-over for this long (no flapping at the edge).
const RETAKE_AFTER: Duration = Duration::from_secs(4);
/// How often the model to look for, and whether the found ped is still
/// there, are checked (each is several natives).
const CHECK_EVERY: Duration = Duration::from_millis(500);

const MODES: [&str; 3] = ["Off", "Watch (find it, steer nothing)", "Take over (drive)"];

const NATIVES: &[(&str, u64)] = &[
    (
        "_GET_PERSCHAR_INDEX_FROM_PED_INDEX",
        n::_GET_PERSCHAR_INDEX_FROM_PED_INDEX,
    ),
    ("_IS_PERSISTENT_CHARACTER_VALID", n::_IS_PERSISTENT_CHARACTER_VALID),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Off,
    #[default]
    Watch,
    Drive,
}

impl Mode {
    fn index(self) -> usize {
        match self {
            Mode::Off => 0,
            Mode::Watch => 1,
            Mode::Drive => 2,
        }
    }

    fn from_index(i: usize) -> Mode {
        match i {
            0 => Mode::Off,
            2 => Mode::Drive,
            _ => Mode::Watch,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Watch => "watch",
            Mode::Drive => "drive",
        }
    }
}

/// Why the guest may not take the ped over now, or `None` when they may.
/// Pure, so it is tested without the game.
pub fn hold_back(s: &PlayerState, local_scene: bool, distance: f32, taken: bool) -> Option<&'static str> {
    if s.scene || local_scene {
        Some("a cutscene or fade")
    } else if s.vehicle.is_some() {
        Some("they are in a vehicle")
    } else if s.dead || s.has(flags::DOWNED) {
        Some("they are down")
    } else if s.has(flags::SWIMMING) {
        Some("they are swimming")
    } else if !taken && distance > TAKE_M {
        Some("they are not beside it")
    } else {
        None
    }
}

/// The ped, as found.
#[derive(Clone, Copy, Debug)]
struct Found {
    ped: Guid,
    model: u64,
    since: Instant,
}

/// A take-over in progress.
#[derive(Debug)]
struct Taken {
    since: Instant,
    last_order: Option<(Instant, Order)>,
    prev_flags: u16,
    airborne_until: Option<Instant>,
    weapon: u32,
    /// The weapon in its hand when taken over, put back when let go.
    weapon_before: u32,
    /// Recent snaps (the mission putting it back makes many).
    snaps: Vec<Instant>,
    /// The furthest it has been from the guest since the last log.
    drift_max: f32,
    drift_logged: Option<Instant>,
}

#[derive(Default)]
pub struct Companion {
    mode: Mode,
    found: Option<Found>,
    last_search: Option<Instant>,
    taken: Option<Taken>,
    let_go_at: Option<Instant>,
    /// The model last looked for, and whether "same character" was told.
    looked_for: Option<u64>,
    told_same: bool,
    /// The model to look for, as last worked out, and when.
    target: Option<(Option<u64>, Instant)>,
    /// When the found ped was last checked.
    checked: Option<Instant>,
    probe_now: bool,
    /// Notes for lib to mark in both logs.
    pub marks: Vec<String>,
    finds: u32,
    takes: u32,
    let_goes: u32,
    orders: u64,
    snaps: u64,
}

impl Companion {
    /// The ped while it is taken over: lib hides the stand-in, and the
    /// host's street leaves it out of what the guest is sent.
    pub fn taken_ped(&self) -> Option<Guid> {
        self.taken.as_ref().and(self.found.map(|f| f.ped))
    }

    /// Gives the ped back to the mission. In a cutscene or fade its tasks
    /// are left alone (the scene drives it); otherwise they are cleared, so
    /// the mission tasks it afresh. Its weapon is put back; whether it
    /// ignored events before can't be read, so it is set to not ignoring.
    fn let_go(&mut self, m: &Mod, why: &str) {
        self.let_go_in(m, why, false);
    }

    fn let_go_in(&mut self, m: &Mod, why: &str, scene: bool) {
        let Some(t) = self.taken.take() else { return };
        self.let_goes += 1;
        self.let_go_at = Some(Instant::now());
        if let Some(f) = self.found
            && world::exists(m, f.ped)
        {
            if !scene {
                world::stop(m, f.ped);
            }
            world::block_events(m, f.ped, false);
            if t.weapon_before != 0 && t.weapon_before != t.weapon {
                world::equip(m, f.ped, t.weapon_before, false);
            }
        }
        dlog!(
            Info,
            "companion",
            "let go of the story's ped after {:.1} s: {why}",
            t.since.elapsed().as_secs_f32()
        );
        self.marks.push(format!("companion: let go ({why})"));
    }

    fn forget(&mut self, m: &Mod, why: &str) {
        self.let_go(m, why);
        if let Some(f) = self.found.take() {
            dlog!(Info, "companion", "no longer following the story's ped {}: {why}", f.ped);
        }
    }

    /// The model the guest plays, when it differs from this player's;
    /// worked out once a [`CHECK_EVERY`].
    fn target(&mut self, m: &Mod, f: &Frame, me: Guid, s: &PlayerState, now: Instant) -> Option<u64> {
        if let Some((t, at)) = self.target
            && now.saturating_duration_since(at) < CHECK_EVERY
        {
            return t;
        }
        let t = self.work_out_target(m, f, me, s);
        self.target = Some((t, now));
        t
    }

    fn work_out_target(&mut self, m: &Mod, f: &Frame, me: Guid, s: &PlayerState) -> Option<u64> {
        let model = partner::model_for(m, s, f.partner.role);
        let mine = world::model_of(m, me);
        if mine == Some(model) {
            if !self.told_same {
                self.told_same = true;
                dlog!(Info, "companion", "you both play the same character ({model:016x}): there is no story ped of theirs to take over");
            }
            return None;
        }
        self.told_same = false;
        if self.looked_for != Some(model) {
            self.looked_for = Some(model);
            dlog!(Info, "companion", "looking for the story's own ped of model {model:016x} near you (mode {})", self.mode.word());
        }
        Some(model)
    }

    /// Looks for the ped near the host, once a [`SEARCH_EVERY`].
    fn search(&mut self, m: &Mod, f: &Frame, me: Guid, model: u64, now: Instant) {
        if self.last_search.is_some_and(|t| now.saturating_duration_since(t) < SEARCH_EVERY) {
            return;
        }
        self.last_search = Some(now);
        // The stand-in is the same model: until it exists (and so can be
        // left out) a search could take it for the story's ped.
        if f.stand_in.is_none() {
            return;
        }
        let Ok(near) = crate::crowd::peds_near(m, me) else { return };
        let Some(my_at) = world::coords(m, me) else { return };
        let not = [Some(me), f.stand_in];
        let best = near
            .into_iter()
            .filter(|g| g.is_some() && !not.contains(&Some(*g)))
            .filter(|&g| world::model_of(m, g) == Some(model) && !world::is_dead(m, g))
            .filter_map(|g| world::coords(m, g).map(|at| (g, world::flat_distance(at, my_at))))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((ped, d)) = best else { return };
        self.finds += 1;
        self.found = Some(Found { ped, model, since: now });
        let mission = crate::crowd::mission_entity(m, ped);
        dlog!(
            Info,
            "companion",
            "found the story's ped {ped} of model {model:016x}, {d:.1} m from you; mission entity {mission:?}; in a mission (by the list) {}{}",
            crate::missions::in_mission(),
            crate::missions::mission().map_or(String::new(), |h| format!(" ({h:#010x})"))
        );
        m.notify(
            &format!(
                "co-op: found the story's {} (AI). {}",
                if model == world::LUCIA { "Lucia" } else if model == world::JASON { "Jason" } else { "partner" },
                match self.mode {
                    Mode::Drive => "Your partner takes it over by walking up to it.",
                    _ => "Take-over is off (Co-op menu > Story companion).",
                }
            ),
            6000,
        );
    }

    /// Calls the IDA-only `PERSCHAR` natives on the ped and logs what they
    /// give back. Asked for by hand only.
    fn probe(&mut self, m: &Mod) {
        let Some(f) = self.found else {
            dlog!(Info, "companion", "probe: no story ped found yet");
            m.notify("co-op: no story ped found to probe yet", 4000);
            return;
        };
        dlog!(Warn, "companion", "probe: calling IDA-only PERSCHAR natives on {} (a crash here is the answer)", f.ped);
        debug::flush();
        let r = call(m, n::_GET_PERSCHAR_INDEX_FROM_PED_INDEX, "_GET_PERSCHAR_INDEX_FROM_PED_INDEX", &Args::new().guid(f.ped));
        match r {
            Some(r) => {
                let g = r.guid();
                dlog!(Info, "companion", "probe: _GET_PERSCHAR_INDEX_FROM_PED_INDEX gave int {} / guid {g}", r.int());
                if g.is_some() {
                    debug::flush();
                    let valid = call(m, n::_IS_PERSISTENT_CHARACTER_VALID, "_IS_PERSISTENT_CHARACTER_VALID", &Args::new().guid(g));
                    dlog!(Info, "companion", "probe: _IS_PERSISTENT_CHARACTER_VALID on it: {:?}", valid.map(Result4::bool));
                }
            }
            None => dlog!(Info, "companion", "probe: _GET_PERSCHAR_INDEX_FROM_PED_INDEX did not run"),
        }
        m.notify("co-op: probed the story ped: see the log (companion)", 4000);
    }

    /// One frame of steering the taken-over ped after the guest.
    fn steer(&mut self, m: &Mod, ped: Guid, s: &PlayerState, now: Instant) -> Result<(), &'static str> {
        let (Some(at), Some(heading)) = (world::coords(m, ped), world::heading(m, ped)) else {
            return Err("its position could not be read");
        };
        let Some(t) = self.taken.as_mut() else { return Ok(()) };
        let gap = world::flat_distance(at, Vector3::new(s.pos[0], s.pos[1], s.pos[2]));
        t.drift_max = t.drift_max.max(gap);
        if t.drift_logged.is_none_or(|w| now.saturating_duration_since(w) >= Duration::from_secs(5)) {
            t.drift_logged = Some(now);
            dlog!(Debug, "companion", "drift: furthest {:.1} m from them in the last 5 s ({:.1} m now)", t.drift_max, gap);
            t.drift_max = 0.0;
        }
        // The weapon in their hand, if the ped has it (none is given).
        let want = if s.weapon == 0 { world::UNARMED } else { s.weapon };
        if t.weapon != want {
            t.weapon = want;
            world::equip(m, ped, want, false);
        }
        let started = |flag: u16| s.has(flag) && t.prev_flags & flag == 0;
        let order = partner::foot_order(at, heading, s);
        let (climb, jump) = (started(flags::CLIMBING), started(flags::JUMPING));
        t.prev_flags = s.flags;
        if !matches!(order, Order::Snap { .. }) {
            if (climb && world::climb(m, ped)) || (jump && world::jump(m, ped)) {
                t.airborne_until = Some(now + partner::AIRBORNE);
                return Ok(());
            }
            if t.airborne_until.is_some_and(|u| now < u) {
                return Ok(());
            }
        }
        t.airborne_until = None;
        if !partner::worth_giving(t.last_order.map(|(w, o)| (now.saturating_duration_since(w), o)), order) {
            return Ok(());
        }
        self.orders += 1;
        match order {
            Order::Snap { at: to, heading } => {
                self.snaps += 1;
                t.snaps.retain(|w| now.saturating_duration_since(*w) <= SNAP_WINDOW);
                t.snaps.push(now);
                if t.snaps.len() as u32 >= SNAPS_TO_LOSE && gap > LOSE_M {
                    return Err("the mission keeps putting it back");
                }
                dlog!(Debug, "companion", "snap: it was {gap:.1} m from them; placed at {}", debug::v(to));
                world::stop(m, ped);
                world::place(m, ped, to, heading);
            }
            Order::Go { to, speed, heading } => {
                world::go_to(m, ped, to, speed, heading);
            }
            Order::Aim { to, at: aim, speed } => {
                let near = if to.z > at.z + 1.0 { 0.0 } else { 0.5 };
                world::go_aiming(m, ped, to, aim, speed, near);
            }
            Order::Turn(h) => world::set_heading(m, ped, h),
            Order::Hold => {}
        }
        t.last_order = Some((now, order));
        Ok(())
    }

    fn host_step(&mut self, m: &Mod, f: &Frame) {
        let now = Instant::now();
        let (Some(me), Some(them)) = (f.me, f.them) else {
            self.let_go(m, "no state from them");
            return;
        };
        if f.partner.state_age.is_some_and(|a| a > Duration::from_secs(2)) {
            self.let_go(m, "their state is old");
            return;
        }
        let Some(model) = self.target(m, f, me, them, now) else {
            self.forget(m, "you play the same character");
            return;
        };
        // The ped found before: not the stand-in, the right model, and
        // (checked now and then, or every frame while taken) still there
        // and alive?
        if let Some(found) = self.found {
            let check = self.taken.is_some()
                || self.checked.is_none_or(|t| now.saturating_duration_since(t) >= CHECK_EVERY);
            if check {
                self.checked = Some(now);
            }
            let why = if Some(found.ped) == f.stand_in {
                Some("it is the mod's own stand-in")
            } else if found.model != model {
                Some("they play another character now")
            } else if !check {
                None
            } else if !world::exists(m, found.ped) {
                Some("it is gone")
            } else if world::is_dead(m, found.ped) {
                Some("it died")
            } else {
                None
            };
            if let Some(why) = why {
                self.forget(m, why);
            }
        }
        let Some(found) = self.found else {
            self.search(m, f, me, model, now);
            return;
        };
        if self.probe_now {
            self.probe_now = false;
            self.probe(m);
        }
        if self.mode != Mode::Drive {
            self.let_go(m, "take-over turned off");
            return;
        }
        // Where they are now, not when the state left.
        let age = f.partner.state_age.unwrap_or_default().as_secs_f32();
        let s = partner::predicted(them, (age + partner::SAMPLE_DELAY_S).min(partner::PREDICT_MAX_S));
        let Some(at) = world::coords(m, found.ped) else { return };
        let gap = world::flat_distance(at, Vector3::new(s.pos[0], s.pos[1], s.pos[2]));
        let taken = self.taken.is_some();
        if let Some(why) = hold_back(&s, f.local_scene, gap, taken) {
            self.let_go_in(m, why, s.scene || f.local_scene);
            return;
        }
        if !taken {
            if self.let_go_at.is_some_and(|t| now.saturating_duration_since(t) < RETAKE_AFTER) {
                return;
            }
            self.takes += 1;
            let weapon_before = world::weapon(m, found.ped);
            world::block_events(m, found.ped, true);
            world::stop(m, found.ped);
            self.taken = Some(Taken {
                since: now,
                last_order: None,
                prev_flags: s.flags,
                airborne_until: None,
                weapon: weapon_before,
                weapon_before,
                snaps: Vec::new(),
                drift_max: 0.0,
                drift_logged: None,
            });
            dlog!(
                Info,
                "companion",
                "{} took over the story's ped {} ({gap:.1} m from it; found {:.0} s ago; in a mission {})",
                f.partner.name,
                found.ped,
                found.since.elapsed().as_secs_f32(),
                crate::missions::in_mission()
            );
            self.marks.push(format!("companion: {} took over the story's ped", f.partner.name));
        }
        if let Err(why) = self.steer(m, found.ped, &s, now) {
            self.let_go(m, why);
        }
    }

    fn status(&self) -> String {
        format!(
            "mode {}; {}; {} found, {} take-overs, {} let-goes, {} orders, {} snaps",
            self.mode.word(),
            match (self.found, &self.taken) {
                (Some(f), Some(t)) => format!("steering {} for {:.0} s", f.ped, t.since.elapsed().as_secs_f32()),
                (Some(f), None) => format!("found {} ({:.0} s ago)", f.ped, f.since.elapsed().as_secs_f32()),
                _ => "none found".into(),
            },
            self.finds,
            self.takes,
            self.let_goes,
            self.orders,
            self.snaps
        )
    }
}

fn call(m: &Mod, hash: u64, name: &'static str, args: &Args) -> Option<Result4> {
    let r = m.call(hash, args);
    debug::native(name, r.is_some());
    r
}

impl Feature for Companion {
    fn name(&self) -> &'static str {
        "companion"
    }

    fn step(&mut self, m: &Mod, f: &Frame) -> Option<(String, bool)> {
        if !f.hosting || self.mode == Mode::Off {
            if self.found.is_some() {
                self.forget(m, if f.hosting { "turned off" } else { "not hosting" });
            }
            return None;
        }
        self.host_step(m, f);
        self.taken
            .as_ref()
            .map(|_| (format!("{} steers the story's ped of their character", f.partner.name), false))
    }

    fn menu(&mut self, ui: &mut Ui, connected: bool) {
        ui.submenu("Story companion (experimental)", |ui| {
            let mut i = self.mode.index();
            if ui.choice("On the host", &mut i, &MODES) {
                self.mode = Mode::from_index(i);
                dlog!(Info, "companion", "mode {}", self.mode.word());
            }
            ui.info("State", self.status());
            if connected && ui.button("Probe the story ped (IDA-only natives, may crash)") {
                self.probe_now = true;
            }
        });
    }

    fn command(&mut self, words: &[&str]) -> Option<Result<String, String>> {
        let (first, rest) = words.split_first()?;
        if !first.eq_ignore_ascii_case("companion") {
            return None;
        }
        let rest: Vec<String> = rest.iter().map(|w| w.to_ascii_lowercase()).collect();
        Some(match rest.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [] | ["status"] => Ok(self.status()),
            [w @ ("off" | "watch" | "drive")] => {
                self.mode = match *w {
                    "off" => Mode::Off,
                    "drive" => Mode::Drive,
                    _ => Mode::Watch,
                };
                dlog!(Info, "companion", "mode {}", self.mode.word());
                Ok(format!("story companion: {}", self.mode.word()))
            }
            ["probe"] => {
                self.probe_now = true;
                Ok("probing the story ped at the next frame (IDA-only natives: save first)".into())
            }
            _ => Err("mod coop companion [status | off | watch | drive | probe]".into()),
        })
    }

    fn idle(&mut self, m: &Mod, _me: Option<Guid>) {
        if self.found.is_some() {
            self.forget(m, "not connected to them");
        }
    }

    fn reset(&mut self, m: &Mod, _me: Option<Guid>) {
        self.forget(m, "the session ended");
        self.looked_for = None;
        self.told_same = false;
        self.target = None;
        self.checked = None;
        self.marks.clear();
    }

    fn natives(&self) -> &'static [(&'static str, u64)] {
        NATIVES
    }

    fn describe(&self) -> String {
        self.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use coop_net::Vehicle;

    fn standing() -> PlayerState {
        PlayerState::default()
    }

    #[test]
    fn taking_over_needs_them_beside_it_on_foot_and_no_scene() {
        let s = standing();
        assert_eq!(hold_back(&s, false, 2.0, false), None);
        assert!(hold_back(&s, false, TAKE_M + 1.0, false).is_some());
        // Once taken, distance alone does not let go (snaps handle it).
        assert_eq!(hold_back(&s, false, 30.0, true), None);
        assert!(hold_back(&s, true, 1.0, true).is_some());
        let s = PlayerState { scene: true, ..standing() };
        assert!(hold_back(&s, false, 1.0, true).is_some());
        let s = PlayerState { vehicle: Some(Vehicle::default()), ..standing() };
        assert!(hold_back(&s, false, 1.0, true).is_some());
        let s = PlayerState { flags: flags::DOWNED, ..standing() };
        assert!(hold_back(&s, false, 1.0, true).is_some());
    }

    #[test]
    fn modes_round_trip_through_the_menu() {
        for m in [Mode::Off, Mode::Watch, Mode::Drive] {
            assert_eq!(Mode::from_index(m.index()), m);
        }
        assert_eq!(Mode::default(), Mode::Watch);
    }

    #[test]
    fn commands_set_the_mode() {
        let mut c = Companion::default();
        assert!(c.command(&["companion", "DRIVE"]).unwrap().is_ok());
        assert_eq!(c.mode, Mode::Drive);
        assert!(c.command(&["companion", "maybe"]).unwrap().is_err());
        assert!(c.command(&["follow"]).is_none());
    }
}
