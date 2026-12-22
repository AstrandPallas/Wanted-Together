//! A fake street for the guest: when the bot hosts, `crowd N` sends a
//! round of made-up peds and cars around the real player every 100 ms,
//! as the host's game would send its own population ([`Ent`]). The game
//! (the guest) should hide its own street near the player and draw these
//! copies instead.
//!
//! Half of the N are cars driving slow circles 30 to 80 m around the
//! player, each with a driver (an extra ped in the round); the rest are
//! peds walking circles. Ids are stable: car `i` is `100 + 2i`, its driver
//! `101 + 2i`, walker `j` is `200 + j`.

use std::collections::HashMap;
use std::time::Duration;

use coop_net::{Boom, Ent, Prop, ent, prop};

/// How often a round goes out, as the mod's host samples its street.
pub const ROUND_EVERY: Duration = Duration::from_millis(100);
/// The default size of the crowd, and the most.
pub const DEFAULT: usize = 12;
pub const MAX: usize = 48;
/// The circles' radii, metres from the centre.
const NEAR: f32 = 30.0;
const FAR: f32 = 80.0;
/// Slow traffic and a walking pace, metres a second.
const CAR_SPEED: f32 = 6.0;
const WALK_SPEED: f32 = 1.4;
/// Farther than this from the centre, the player has left: the crowd
/// moves to them (a jump the guest has to follow).
pub const RECENTRE: f32 = 150.0;
/// A ped's full health and a car's whole body, as the mod sends them.
pub const PED_HEALTH: i32 = 200;
pub const CAR_BODY: i32 = 1000;
const FIRST_CAR: u16 = 100;
const FIRST_WALKER: u16 = 200;

/// What one crowd member is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Car(usize),
    Driver(usize),
    Walker(usize),
}

/// Which member an id names (any id the crowd may use).
pub fn who(id: u16) -> Option<Who> {
    let max = MAX as u16;
    match id {
        i if (FIRST_CAR..FIRST_CAR + max).contains(&i) => {
            let n = usize::from(i - FIRST_CAR);
            Some(if n.is_multiple_of(2) { Who::Car(n / 2) } else { Who::Driver(n / 2) })
        }
        i if (FIRST_WALKER..FIRST_WALKER + max).contains(&i) => Some(Who::Walker(usize::from(i - FIRST_WALKER))),
        _ => None,
    }
}

pub fn car_id(i: usize) -> u16 {
    FIRST_CAR + 2 * i as u16
}

pub fn driver_id(i: usize) -> u16 {
    car_id(i) + 1
}

pub fn walker_id(j: usize) -> u16 {
    FIRST_WALKER + j as u16
}

/// The crowd's size in cars and walkers.
pub fn split(n: usize) -> (usize, usize) {
    let n = n.clamp(1, MAX);
    (n / 2, n - n / 2)
}

/// The game's heading for a movement on the ground (0 north, 90 west).
fn heading_of(vx: f32, vy: f32) -> f32 {
    (-vx).atan2(vy).to_degrees().rem_euclid(360.0)
}

/// Where member `k` of `count` on a circle is after `t` seconds: position
/// and velocity, relative to the centre. Radii spread from NEAR to FAR,
/// starting angles round the circle, every other one the other way round.
fn orbit(k: usize, count: usize, speed: f32, t: f32, offset: f32) -> ([f32; 2], [f32; 2]) {
    let f = if count > 1 { k as f32 / (count - 1) as f32 } else { 0.5 };
    let r = NEAR + (FAR - NEAR) * f;
    let dir = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
    let theta = offset + k as f32 * std::f32::consts::TAU / count.max(1) as f32 + dir * speed / r * t;
    let (s, c) = theta.sin_cos();
    ([r * c, r * s], [-dir * speed * s, dir * speed * c])
}

#[derive(Clone, Debug)]
pub struct Crowd {
    pub on: bool,
    pub n: usize,
    /// Models given with `crowd car HEX` / `crowd ped HEX`.
    pub car_model: Option<u64>,
    pub ped_model: Option<u64>,
    pub centre: Option<[f32; 3]>,
    /// Seconds the crowd has moved.
    pub t: f32,
    pub round: u32,
    /// Dead peds: where they fell (position, heading).
    pub dead: HashMap<u16, ([f32; 3], f32)>,
    /// Cars made police cars (by index).
    pub cops: Vec<usize>,
    /// Health and body left after the guest's hits, by id.
    pub hurt: HashMap<u16, i32>,
    /// Ids sent as mission entities (`mission`).
    pub mission: Vec<u16>,
    /// Totals, for the status line.
    pub sent: u64,
    pub packets: u64,
}

impl Default for Crowd {
    fn default() -> Self {
        Crowd { on: false, n: DEFAULT, car_model: None, ped_model: None, centre: None, t: 0.0, round: 0, dead: HashMap::new(), cops: Vec::new(), hurt: HashMap::new(), mission: Vec::new(), sent: 0, packets: 0 }
    }
}

impl Crowd {
    /// Starts (or resizes) the crowd.
    pub fn start(&mut self, n: usize) {
        self.on = true;
        self.n = n.clamp(1, MAX);
    }

    /// Stops it and forgets who died.
    pub fn stop(&mut self) {
        self.on = false;
        self.centre = None;
        self.dead.clear();
        self.cops.clear();
        self.hurt.clear();
        self.mission.clear();
    }

    /// Makes the first car, its driver and the first two walkers mission
    /// entities. The ones a mission would put a blip on (the car and the
    /// walkers, not the driver), as `mission` sends them.
    pub fn mark_mission(&mut self) -> Vec<u16> {
        let (cars, walkers) = split(self.n);
        let mut blipped = Vec::new();
        self.mission.clear();
        if cars > 0 {
            self.mission.extend([car_id(0), driver_id(0)]);
            blipped.push(car_id(0));
        }
        for j in 0..walkers.min(2) {
            self.mission.push(walker_id(j));
            blipped.push(walker_id(j));
        }
        blipped
    }

    /// Moves the centre to the player when they are far from it. True when
    /// it moved (not the first time).
    pub fn follow(&mut self, player: [f32; 3]) -> bool {
        match self.centre {
            Some(c) if (c[0] - player[0]).hypot(c[1] - player[1]) <= RECENTRE => false,
            Some(_) => {
                self.centre = Some(player);
                true
            }
            None => {
                self.centre = Some(player);
                false
            }
        }
    }

    /// One round: cars and drivers (when there is a car model) and walkers.
    pub fn ents(&self, car_model: Option<u64>, ped_model: u64) -> Vec<Ent> {
        let Some(c) = self.centre else { return Vec::new() };
        let (cars, walkers) = split(self.n);
        let mut out = Vec::with_capacity(cars * 2 + walkers);
        if let Some(car_model) = car_model {
            for i in 0..cars {
                let ([x, y], [vx, vy]) = orbit(i, cars, CAR_SPEED, self.t, 0.0);
                let pos = [c[0] + x, c[1] + y, c[2]];
                let rot = [0.0, 0.0, heading_of(vx, vy)];
                let cop = self.cops.contains(&i);
                let id = car_id(i);
                let mut flags = ent::ENGINE | self.mission_flag(car_id(i));
                if cop {
                    flags |= ent::SIREN | ent::POLICE;
                }
                out.push(Ent { id, kind: ent::VEHICLE, model: car_model, pos, rot, vel: [vx, vy, 0.0], health: self.hurt.get(&id).copied().unwrap_or(CAR_BODY), flags, ..Ent::default() });
                let did = driver_id(i);
                out.push(Ent {
                    id: did,
                    kind: ent::PED,
                    model: ped_model,
                    pos,
                    rot,
                    vel: [vx, vy, 0.0],
                    health: self.hurt.get(&did).copied().unwrap_or(PED_HEALTH),
                    flags: (if cop { ent::POLICE } else { 0 }) | self.mission_flag(did),
                    car: Some(id),
                    seat: -1,
                    ..Ent::default()
                });
            }
        }
        for j in 0..walkers {
            let id = walker_id(j);
            let ped = |pos: [f32; 3], heading: f32, vel: [f32; 3], health: i32, flags: u16| Ent { id, kind: ent::PED, model: ped_model, pos, rot: [0.0, 0.0, heading], vel, health, flags, ..Ent::default() };
            match self.dead.get(&id) {
                Some(&(pos, heading)) => out.push(ped(pos, heading, [0.0; 3], 0, ent::DEAD | self.mission_flag(id))),
                None => {
                    let ([x, y], [vx, vy]) = orbit(j, walkers, WALK_SPEED, self.t, 0.4);
                    out.push(ped([c[0] + x, c[1] + y, c[2]], heading_of(vx, vy), [vx, vy, 0.0], self.hurt.get(&id).copied().unwrap_or(PED_HEALTH), self.mission_flag(id)));
                }
            }
        }
        out
    }

    fn mission_flag(&self, id: u16) -> u16 {
        if self.mission.contains(&id) { ent::MISSION } else { 0 }
    }

    /// Kills the first walker alive: its id, or `None` when all are dead.
    pub fn kill(&mut self, ped_model: u64) -> Option<u16> {
        let (_, walkers) = split(self.n);
        let now = self.ents(None, ped_model);
        let e = now.iter().find(|e| who(e.id).is_some_and(|w| matches!(w, Who::Walker(_))) && !e.has(ent::DEAD))?;
        self.dead.insert(e.id, (e.pos, e.rot[2]));
        debug_assert!(self.dead.len() <= walkers);
        Some(e.id)
    }

    /// Makes the next car a police car with its siren on: its id.
    pub fn cop(&mut self) -> Option<u16> {
        let (cars, _) = split(self.n);
        let i = (0..cars).find(|i| !self.cops.contains(i))?;
        self.cops.push(i);
        Some(car_id(i))
    }

    /// The guest hurt the copy of `id`: what it has left, and whether it is
    /// dead now (peds only). `None` for an id the crowd does not use.
    pub fn impact(&mut self, id: u16, amount: i32, ped_model: u64) -> Option<(Who, i32, bool)> {
        let w = who(id)?;
        let full = if matches!(w, Who::Car(_)) { CAR_BODY } else { PED_HEALTH };
        let left = (self.hurt.get(&id).copied().unwrap_or(full) - amount.max(0)).max(0);
        self.hurt.insert(id, left);
        let mut died = false;
        if left == 0
            && matches!(w, Who::Walker(_))
            && !self.dead.contains_key(&id)
            && let Some(e) = self.ents(None, ped_model).into_iter().find(|e| e.id == id)
        {
            self.dead.insert(id, (e.pos, e.rot[2]));
            died = true;
        }
        Some((w, left, died))
    }
}

/// How often a round of props goes out, as the mod's host sends its own.
pub const PROPS_EVERY: Duration = Duration::from_millis(300);
/// The most props the bot keeps out.
pub const MAX_PROPS: usize = 16;
/// A pickup taken is sent as gone this many rounds (about 10 s), then
/// dropped.
const GONE_ROUNDS: u32 = 33;
const FIRST_PROP: u16 = 300;
/// Models for `crowd pickup` and `crowd prop` without one: made up. The
/// guest finds no object of its own to match them, so it says so in its
/// log (with `objects spawn on` it tries to make one, which the game will
/// refuse). Give a real model hash to see one.
pub const SOME_PICKUP: u64 = 0x0000_0000_c0de_0001;
pub const SOME_PROP: u64 = 0x0000_0000_c0de_0002;

/// The host's objects and pickups, made up (`crowd pickup`, `crowd prop`),
/// and whether each was taken: rounds of [`Prop`].
#[derive(Clone, Debug, Default)]
pub struct Props {
    pub list: Vec<Prop>,
    /// Taken pickups: rounds left to say so.
    pub gone: Vec<(u16, u32)>,
    pub round: u32,
    next: u16,
    /// Sent anything since the last empty round (one empty round follows
    /// the last prop going).
    pub sent_any: bool,
}

impl Props {
    fn id(&mut self) -> u16 {
        // Never 0, never one in use.
        loop {
            self.next = self.next.wrapping_add(1);
            let id = FIRST_PROP.wrapping_add(self.next);
            if id != 0 && !self.list.iter().any(|p| p.id == id) {
                return id;
            }
        }
    }

    /// A pickup of `model` at `at`: its id, or `None` when there are
    /// [`MAX_PROPS`] already.
    pub fn pickup(&mut self, model: u64, at: [f32; 3]) -> Option<u16> {
        (self.list.len() < MAX_PROPS).then(|| {
            let id = self.id();
            self.list.push(Prop { id, kind: prop::PICKUP, model, pos: at, rot: [0.0; 3], flags: 0, from: None });
            id
        })
    }

    /// An object of `model` the host moved from `from` to `to` (the guest
    /// should move its own there).
    pub fn moved(&mut self, model: u64, from: [f32; 3], to: [f32; 3]) -> Option<u16> {
        (self.list.len() < MAX_PROPS).then(|| {
            let id = self.id();
            self.list.push(Prop { id, kind: prop::PROP, model, pos: to, rot: [0.0, 0.0, 45.0], flags: 0, from: Some(from) });
            id
        })
    }

    /// The guest says it took `id`: the host's decision, and the pickup's
    /// model when yes (it then goes out as gone, and goes).
    pub fn collect(&mut self, id: u16) -> Result<u64, &'static str> {
        let p = self.list.iter_mut().find(|p| p.id == id).ok_or("not one of the bot's")?;
        if p.kind != prop::PICKUP {
            return Err("not a pickup");
        }
        if p.has(prop::GONE) {
            return Err("already taken");
        }
        p.flags |= prop::GONE;
        self.gone.push((id, GONE_ROUNDS));
        Ok(p.model)
    }

    /// Takes everything away (the next round is empty).
    pub fn clear(&mut self) {
        self.list.clear();
        self.gone.clear();
    }

    /// The next round, or `None` when there is nothing to say: the props,
    /// and one empty round after the last has gone. Taken pickups are said
    /// gone for a while, then dropped.
    pub fn next_round(&mut self) -> Option<(u32, Vec<Prop>)> {
        for (_, left) in &mut self.gone {
            *left = left.saturating_sub(1);
        }
        let done: Vec<u16> = self.gone.iter().filter(|(_, l)| *l == 0).map(|(id, _)| *id).collect();
        self.list.retain(|p| !done.contains(&p.id));
        self.gone.retain(|(_, l)| *l > 0);
        if self.list.is_empty() && !self.sent_any {
            return None;
        }
        self.sent_any = !self.list.is_empty();
        self.round = self.round.wrapping_add(1);
        Some((self.round, self.list.clone()))
    }
}

/// An explosion `ahead` metres north of `at`, of `kind` (-1 unknown).
pub fn boom(at: [f32; 3], ahead: f32, kind: i32) -> Boom {
    Boom { pos: [at[0], at[1] + ahead, at[2]], kind, scale: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props_go_out_and_pickups_are_taken_once() {
        let mut p = Props::default();
        assert_eq!(p.next_round(), None, "nothing to say");
        let a = p.pickup(SOME_PICKUP, [1.0, 2.0, 3.0]).unwrap();
        let b = p.moved(SOME_PROP, [0.0; 3], [2.0, 0.0, 0.0]).unwrap();
        assert_ne!(a, b);
        let (r1, round) = p.next_round().unwrap();
        assert_eq!(round.len(), 2);
        assert!(round.iter().all(Prop::is_sane));
        assert!(round.iter().any(|q| q.id == b && q.from == Some([0.0; 3])));
        assert_eq!(p.collect(b), Err("not a pickup"));
        assert_eq!(p.collect(9), Err("not one of the bot's"));
        assert_eq!(p.collect(a), Ok(SOME_PICKUP));
        assert_eq!(p.collect(a), Err("already taken"), "the host decides once");
        let (r2, round) = p.next_round().unwrap();
        assert_ne!(r1, r2);
        assert!(round.iter().find(|q| q.id == a).unwrap().has(prop::GONE));
        for _ in 0..GONE_ROUNDS {
            p.next_round();
        }
        let (_, round) = p.next_round().unwrap();
        assert!(round.iter().all(|q| q.id != a), "a taken pickup goes after a while");
        p.clear();
        let (_, round) = p.next_round().unwrap();
        assert!(round.is_empty(), "one empty round when the last goes");
        assert_eq!(p.next_round(), None);
    }

    #[test]
    fn there_is_a_most() {
        let mut p = Props::default();
        for _ in 0..MAX_PROPS {
            assert!(p.pickup(1, [0.0; 3]).is_some());
        }
        assert_eq!(p.pickup(1, [0.0; 3]), None);
        let (_, round) = p.next_round().unwrap();
        let mut ids: Vec<u16> = round.iter().map(|q| q.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), MAX_PROPS);
        assert!(!ids.contains(&0));
    }

    #[test]
    fn a_boom_is_north_of_the_player() {
        let b = boom([10.0, 20.0, 3.0], 15.0, -1);
        assert_eq!(b.pos, [10.0, 35.0, 3.0]);
        assert!(b.is_sane());
    }

    const PED: u64 = 0x1234;
    const CAR: u64 = 0xabcd;

    fn crowd(n: usize) -> Crowd {
        let mut c = Crowd::default();
        c.start(n);
        c.follow([100.0, 200.0, 10.0]);
        c
    }

    #[test]
    fn a_round_has_cars_with_drivers_and_walkers() {
        let c = crowd(12);
        let ents = c.ents(Some(CAR), PED);
        assert_eq!(ents.len(), 6 + 6 + 6);
        assert!(ents.iter().all(Ent::is_sane), "{ents:?}");
        let cars: Vec<_> = ents.iter().filter(|e| e.kind == ent::VEHICLE).collect();
        assert_eq!(cars.len(), 6);
        assert!(cars.iter().all(|e| e.model == CAR && e.health == CAR_BODY && e.has(ent::ENGINE)));
        for car in &cars {
            let driver = ents.iter().find(|e| e.car == Some(car.id)).expect("a driver");
            assert_eq!((driver.seat, driver.kind, driver.model, driver.health), (-1, ent::PED, PED, PED_HEALTH));
        }
        for e in &ents {
            let d = (e.pos[0] - 100.0).hypot(e.pos[1] - 200.0);
            assert!((NEAR - 0.01..=FAR + 0.01).contains(&d), "{} at {d} m", e.id);
        }
        // Ids start at 100, are unique and stay the same next round.
        let mut ids: Vec<u16> = ents.iter().map(|e| e.id).collect();
        assert_eq!(ids.iter().min(), Some(&100));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ents.len());
        let mut later = c.clone();
        later.t += 5.0;
        let next: Vec<u16> = later.ents(Some(CAR), PED).iter().map(|e| e.id).collect();
        let mut sorted = next.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, ids);
    }

    #[test]
    fn they_move_at_their_pace_along_their_heading() {
        let mut c = crowd(4);
        let a = c.ents(Some(CAR), PED);
        c.t += 0.1;
        let b = c.ents(Some(CAR), PED);
        for (x, y) in a.iter().zip(&b) {
            let moved = (y.pos[0] - x.pos[0]).hypot(y.pos[1] - x.pos[1]) / 0.1;
            let speed = x.vel[0].hypot(x.vel[1]);
            assert!((moved - speed).abs() < 0.2, "{}: moved {moved} m/s, says {speed}", x.id);
            assert!((heading_of(x.vel[0], x.vel[1]) - x.rot[2]).abs() < 0.01);
        }
    }

    #[test]
    fn no_car_model_means_walkers_only() {
        let c = crowd(12);
        let ents = c.ents(None, PED);
        assert_eq!(ents.len(), 6);
        assert!(ents.iter().all(|e| e.kind == ent::PED && e.car.is_none()));
    }

    #[test]
    fn kill_cops_and_impacts() {
        let mut c = crowd(4);
        let dead = c.kill(PED).unwrap();
        assert_eq!(who(dead), Some(Who::Walker(0)));
        c.t += 3.0;
        let e = c.ents(Some(CAR), PED).into_iter().find(|e| e.id == dead).unwrap();
        assert!(e.has(ent::DEAD) && e.health == 0 && e.vel == [0.0; 3]);
        assert_eq!(c.kill(PED), Some(walker_id(1)));
        assert_eq!(c.kill(PED), None, "both walkers are dead");

        let cop = c.cop().unwrap();
        let ents = c.ents(Some(CAR), PED);
        let car = ents.iter().find(|e| e.id == cop).unwrap();
        assert!(car.has(ent::SIREN) && car.has(ent::POLICE));
        assert!(ents.iter().find(|e| e.car == Some(cop)).unwrap().has(ent::POLICE));
        assert!(c.cop().is_some());
        assert_eq!(c.cop(), None, "two cars, both police");

        assert_eq!(c.impact(car_id(0), 250, PED), Some((Who::Car(0), 750, false)));
        assert_eq!(c.ents(Some(CAR), PED).iter().find(|e| e.id == car_id(0)).unwrap().health, 750);
        let mut c = crowd(4);
        assert_eq!(c.impact(walker_id(0), 150, PED), Some((Who::Walker(0), 50, false)));
        assert_eq!(c.impact(walker_id(0), 150, PED), Some((Who::Walker(0), 0, true)));
        assert!(c.ents(None, PED).iter().find(|e| e.id == walker_id(0)).unwrap().has(ent::DEAD));
        assert_eq!(c.impact(7, 10, PED), None);
    }

    #[test]
    fn the_crowd_moves_to_a_player_who_left() {
        let mut c = crowd(4);
        assert!(!c.follow([150.0, 200.0, 10.0]));
        assert!(c.follow([100.0, 400.0, 10.0]));
        assert_eq!(c.centre, Some([100.0, 400.0, 10.0]));
    }

    #[test]
    fn mission_entities_are_flagged_and_the_driver_has_no_blip() {
        let mut c = crowd(4);
        let blipped = c.mark_mission();
        assert_eq!(blipped, vec![car_id(0), walker_id(0), walker_id(1)]);
        let ents = c.ents(Some(CAR), PED);
        let flagged: Vec<u16> = ents.iter().filter(|e| e.has(ent::MISSION)).map(|e| e.id).collect();
        assert_eq!(flagged, vec![car_id(0), driver_id(0), walker_id(0), walker_id(1)]);
        c.stop();
        assert!(c.mission.is_empty());
        let mut one = crowd(1);
        assert_eq!(one.mark_mission(), vec![walker_id(0)], "no cars: walkers only");
    }

    #[test]
    fn the_biggest_crowd_fits_a_round() {
        let c = crowd(1000);
        assert_eq!(c.n, MAX);
        let ents = c.ents(Some(CAR), PED);
        assert!(ents.len() <= coop_net::MAX_ENTS);
        assert!(ents.iter().all(|e| who(e.id).is_some()));
    }
}
