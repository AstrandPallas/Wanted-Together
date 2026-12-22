//! The host's side of the crowd: every round the peds and vehicles near
//! both players are read, numbered, the ones to send chosen (nearest the
//! guest first, busy vehicles before parked ones) and sent; a hit the guest
//! lands on a copy is dealt to the real one.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use coop_net::{Ent, ent, round2};
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3};

use super::{Crowd, IN_COMBAT, LOCK_STATUS, MISSION_ENTITY, NEARBY_PEDS, NEARBY_VEHICLES, arr, call, mission_entity, v3};
use crate::debug::dlog;
use crate::feature::Frame;
use crate::world;

/// How often the host reads and sends its street.
const SAMPLE_EVERY: Duration = Duration::from_millis(100);
/// The most entities sent a round (the link takes up to [`MAX_ENTS`]).
const SEND_CAP: usize = 64;
/// How many entities have their slower facts (health, flags, seat, weapon)
/// read each round: new ones first, then the rest in turn.
const DETAILS_PER_SAMPLE: usize = 24;
/// The most entities followed, and the most started on a round (each costs
/// a few natives a round).
const TRACK_CAP: usize = 96;
const NEW_PER_SAMPLE: usize = 32;
/// When full, the furthest followed entity past this (m from both players)
/// is let go each round to make room.
const EVICT_PAST: f32 = 100.0;
/// A still, unchanged entity is sent this often.
const RESEND_STILL: Duration = Duration::from_millis(500);
/// An entity not in any nearby list this long is forgotten and its number
/// freed.
const FORGET_AFTER: Duration = Duration::from_secs(3);

/// The host's numbers for its entities: never 0, each one kept while the
/// entity is, and a freed one not given again until all the others have
/// been gone round (65535 of them), so a guest never takes a new entity
/// for an old copy.
#[derive(Default)]
struct IdBook {
    last: u16,
    used: HashSet<u16>,
}

impl IdBook {
    fn take(&mut self) -> Option<u16> {
        for _ in 0..=u16::MAX {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && self.used.insert(self.last) {
                return Some(self.last);
            }
        }
        None
    }

    fn release(&mut self, id: u16) {
        self.used.remove(&id);
    }
}

/// One of the host's entities, for choosing what to send.
#[derive(Clone, Copy, Debug)]
struct Cand {
    /// Flat distance to the guest (m).
    dist: f32,
    vehicle: bool,
    /// A vehicle with someone at the wheel.
    occupied: bool,
    /// A ped in a vehicle: that vehicle's index among the candidates.
    car: Option<usize>,
    /// In the last round's choice: kept unless a newcomer is clearly nearer.
    sent: bool,
}

/// The distance a candidate is ranked by: one already sent counts as 20%
/// and 15 m nearer, so the choice does not flap at the cut.
fn rank_dist(c: &Cand) -> f32 {
    if c.sent {
        (c.dist * 0.8).min(c.dist - 15.0).max(0.0)
    } else {
        c.dist
    }
}

/// Whether a chosen entity goes in this round: always when it moves or
/// changed, else (standing still, as last sent) twice a second, so the
/// guest hears of each well within its stale time.
fn due_to_send(still_and_same: bool, since_sent: Option<Duration>) -> bool {
    !still_and_same || since_sent.is_none_or(|d| d >= RESEND_STILL)
}

/// Which candidates to send, at most `cap`: peds on foot and vehicles with
/// people in them first, then parked vehicles, the nearest first within
/// each (those sent last time favoured, see [`rank_dist`]). A vehicle goes with everyone in it, or not at all; a ped in a
/// vehicle goes only with it.
fn choose(cands: &[Cand], cap: usize) -> Vec<usize> {
    let riders = |i: usize| -> Vec<usize> {
        (0..cands.len())
            .filter(|&j| j != i && !cands[j].vehicle && cands[j].car == Some(i))
            .collect()
    };
    let mut units: Vec<(bool, f32, usize)> = (0..cands.len())
        .filter(|&i| cands[i].vehicle || cands[i].car.is_none())
        .map(|i| {
            let c = cands[i];
            let parked = c.vehicle && !c.occupied && riders(i).is_empty();
            (parked, rank_dist(&c), i)
        })
        .collect();
    units.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut out = Vec::new();
    for (_, _, i) in units {
        let with = if cands[i].vehicle {
            riders(i)
        } else {
            Vec::new()
        };
        if out.len() + 1 + with.len() > cap {
            continue;
        }
        out.push(i);
        out.extend(with);
    }
    out
}

/// The facts about a host entity read less often.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Detail {
    health: i32,
    pub(super) flags: u16,
    car: Option<Guid>,
    seat: i8,
    weapon: u32,
    /// A vehicle with someone at the wheel.
    driven: bool,
}

/// One of the host's entities, followed.
pub(super) struct Tracked {
    pub(super) id: u16,
    kind: u8,
    model: u64,
    seen: Instant,
    pos: [f32; 3],
    rot: [f32; 3],
    vel: [f32; 3],
    /// Unread until its first turn; not sent before.
    pub(super) detail: Option<Detail>,
    /// When it was last sent, and what it was then (place, turn, health,
    /// flags).
    sent_at: Option<Instant>,
    sent_as: Option<([f32; 3], [f32; 3], i32, u16)>,
}

#[derive(Default)]
pub(super) struct Host {
    ids: IdBook,
    pub(super) tracked: HashMap<Guid, Tracked>,
    by_id: HashMap<u16, Guid>,
    round: u32,
    last: Option<Instant>,
    turn: usize,
    pub(super) last_sent: usize,
    /// The ids chosen last round.
    pub(super) chosen: HashSet<u16>,
}

impl Host {
    /// Notes `g` is still about, or starts following it if `new` allows
    /// (it counts down the newcomers a round may take) and there is room.
    fn see(&mut self, m: &Mod, g: Guid, kind: u8, now: Instant, new: &mut usize) {
        if let Some(t) = self.tracked.get_mut(&g) {
            t.seen = now;
            return;
        }
        if *new == 0 || self.tracked.len() >= TRACK_CAP {
            return;
        }
        *new -= 1;
        let Some(model) = world::model_of(m, g).filter(|&mo| mo != 0) else {
            return;
        };
        let Some(id) = self.ids.take() else { return };
        self.by_id.insert(id, g);
        self.tracked.insert(
            g,
            Tracked {
                id,
                kind,
                model,
                seen: now,
                pos: [0.0; 3],
                rot: [0.0; 3],
                vel: [0.0; 3],
                detail: None,
                sent_at: None,
                sent_as: None,
            },
        );
    }

    fn forget(&mut self, g: Guid) {
        if let Some(t) = self.tracked.remove(&g) {
            self.ids.release(t.id);
            self.by_id.remove(&t.id);
        }
    }

    pub(super) fn clear(&mut self) {
        // The numbering goes on where it was, so a guest never takes a new
        // entity for an old copy.
        let last = self.ids.last;
        *self = Host {
            round: self.round,
            ids: IdBook {
                last,
                used: HashSet::new(),
            },
            ..Host::default()
        };
    }
}

impl Crowd {
    pub(super) fn host_step(&mut self, m: &Mod, f: &Frame) {
        let now = Instant::now();
        if self
            .host
            .last
            .is_some_and(|t| now.saturating_duration_since(t) < SAMPLE_EVERY)
        {
            return;
        }
        self.host.last = Some(now);
        let Some(me) = f.me else { return };
        let my_car = world::vehicle_of(m, me);
        // The story's own copy of the guest's character, while the guest
        // steers it (see `companion.rs`): the guest is that ped.
        let skip: Vec<Guid> = [Some(me), f.stand_in, f.their_car, my_car, f.companion]
            .into_iter()
            .flatten()
            .collect();

        // Who is about: at most a few newcomers a round, and room made by
        // letting the furthest go when full.
        let anchors: Vec<Vector3> = [Some(me), f.stand_in]
            .into_iter()
            .flatten()
            .filter_map(|g| world::coords(m, g))
            .collect();
        let far = |p: [f32; 3]| {
            anchors
                .iter()
                .map(|a| world::flat_distance(v3(p), *a))
                .fold(f32::INFINITY, f32::min)
        };
        if self.host.tracked.len() >= TRACK_CAP
            && let Some((g, d)) = self
                .host
                .tracked
                .iter()
                .map(|(g, t)| (*g, far(t.pos)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
            && d > EVICT_PAST
        {
            self.host.forget(g);
        }
        let mut new = NEW_PER_SAMPLE;
        for around in [Some(me), f.stand_in].into_iter().flatten() {
            for (vehicles, kind) in [(false, ent::PED), (true, ent::VEHICLE)] {
                let (bit, name) = if vehicles {
                    (NEARBY_VEHICLES, "GET_PED_NEARBY_VEHICLES")
                } else {
                    (NEARBY_PEDS, "GET_PED_NEARBY_PEDS")
                };
                match self.lister.list(m, around, vehicles) {
                    Ok(list) => {
                        self.firsts
                            .log(bit, name, || format!("{} listed", list.len()));
                        for g in list.into_iter().filter(|g| !skip.contains(g)) {
                            self.host.see(m, g, kind, now, &mut new);
                        }
                    }
                    Err(e) => self.firsts.log(bit, name, || format!("nothing read: {e}")),
                }
            }
        }

        // Where each is, and the forgotten.
        let mut gone = Vec::new();
        for (&g, t) in &mut self.host.tracked {
            if now.saturating_duration_since(t.seen) > FORGET_AFTER || skip.contains(&g) {
                gone.push(g);
                continue;
            }
            let Some(at) = world::coords(m, g) else {
                gone.push(g);
                continue;
            };
            t.pos = round2(arr(at));
            t.vel = round2(world::velocity(m, g).map_or([0.0; 3], arr));
            t.rot = if t.kind == ent::VEHICLE {
                round2(world::rotation(m, g).map_or([0.0; 3], arr))
            } else {
                round2([0.0, 0.0, world::heading(m, g).unwrap_or(0.0)])
            };
        }
        for g in gone {
            self.host.forget(g);
        }

        // The slower facts, the unread first, then in turn.
        let mut keys: Vec<Guid> = self.host.tracked.keys().copied().collect();
        keys.sort_unstable_by_key(|g| self.host.tracked[g].id);
        let mut due: Vec<Guid> = keys
            .iter()
            .copied()
            .filter(|g| self.host.tracked[g].detail.is_none())
            .take(DETAILS_PER_SAMPLE)
            .collect();
        if !keys.is_empty() {
            let start = self.host.turn % keys.len();
            let room = DETAILS_PER_SAMPLE.saturating_sub(due.len());
            let rest: Vec<Guid> = keys
                .iter()
                .cycle()
                .skip(start)
                .take(keys.len().min(room))
                .copied()
                .filter(|g| !due.contains(g))
                .collect();
            self.host.turn = start + rest.len();
            due.extend(rest);
        }
        let mut new = NEW_PER_SAMPLE;
        for g in due {
            let Some(kind) = self.host.tracked.get(&g).map(|t| t.kind) else {
                continue;
            };
            let d = if kind == ent::VEHICLE {
                self.vehicle_detail(m, g)
            } else {
                self.ped_detail(m, g, me)
            };
            if let Some(car) = d.car.filter(|c| !skip.contains(c)) {
                // A vehicle the lists missed: followed too, to seat its
                // people in.
                self.host.see(m, car, ent::VEHICLE, now, &mut new);
            }
            if let Some(t) = self.host.tracked.get_mut(&g) {
                t.detail = Some(d);
            }
        }

        // Choose and send.
        let guest_at = f
            .them
            .map(|s| v3(s.pos))
            .or_else(|| f.me_state.map(|s| v3(s.pos)));
        let Some(guest_at) = guest_at else { return };
        let mut order: Vec<Guid> = Vec::new();
        let mut index: HashMap<Guid, usize> = HashMap::new();
        for (&g, t) in &self.host.tracked {
            if t.detail.is_some() {
                index.insert(g, order.len());
                order.push(g);
            }
        }
        let mut cands = Vec::with_capacity(order.len());
        let mut keep = vec![true; order.len()];
        for (i, g) in order.iter().enumerate() {
            let t = &self.host.tracked[g];
            let d = t.detail.unwrap_or_default();
            let car = match d.car {
                Some(c) if t.kind == ent::PED => match index.get(&c) {
                    Some(&ci) => Some(ci),
                    // In a car not sent (theirs, the host's, or unread yet).
                    None => {
                        keep[i] = false;
                        None
                    }
                },
                _ => None,
            };
            let sent = self.host.chosen.contains(&t.id);
            cands.push(Cand {
                dist: world::flat_distance(v3(t.pos), guest_at),
                vehicle: t.kind == ent::VEHICLE,
                occupied: d.driven,
                car,
                sent,
            });
        }
        let ids: HashMap<Guid, u16> = self.host.tracked.iter().map(|(g, t)| (*g, t.id)).collect();
        let chosen: Vec<usize> = choose(&cands, SEND_CAP)
            .into_iter()
            .filter(|&i| keep[i])
            .collect();
        self.host.chosen = chosen
            .iter()
            .map(|&i| self.host.tracked[&order[i]].id)
            .collect();
        let mut ents = Vec::with_capacity(chosen.len());
        for i in chosen {
            let Some(t) = self.host.tracked.get_mut(&order[i]) else {
                continue;
            };
            let Some(d) = t.detail else { continue };
            let car = d
                .car
                .filter(|_| t.kind == ent::PED)
                .and_then(|c| ids.get(&c).copied());
            let e = Ent {
                id: t.id,
                kind: t.kind,
                model: t.model,
                pos: t.pos,
                rot: t.rot,
                vel: t.vel,
                health: d.health,
                flags: d.flags,
                car,
                seat: if car.is_some() { d.seat } else { 0 },
                weapon: d.weapon,
                ..Ent::default()
            };
            if !e.is_sane() {
                continue;
            }
            let state = (t.pos, t.rot, d.health, d.flags);
            let still = t.vel[0].hypot(t.vel[1]) < 0.2 && t.vel[2].abs() < 0.2;
            if !due_to_send(
                still && t.sent_as == Some(state),
                t.sent_at.map(|at| now.saturating_duration_since(at)),
            ) {
                continue;
            }
            t.sent_at = Some(now);
            t.sent_as = Some(state);
            ents.push(e);
        }
        let choosing = self.host.chosen.len();
        if ents.is_empty() {
            if choosing == 0 && self.host.last_sent != 0 {
                dlog!(
                    Info,
                    "crowd",
                    "nothing of the host's to send now ({} followed)",
                    self.host.tracked.len()
                );
                self.host.last_sent = 0;
            }
            return;
        }
        f.session.send_ents(self.host.round, &ents);
        if self.host.last_sent == 0 {
            dlog!(
                Info,
                "crowd",
                "sending the host's entities: {choosing} chosen ({} followed)",
                self.host.tracked.len()
            );
        }
        self.host.round = self.host.round.wrapping_add(1);
        self.host.last_sent = choosing;
        self.counts.rounds += 1;
        self.counts.sent += ents.len() as u64;
    }

    fn ped_detail(&mut self, m: &Mod, g: Guid, me: Guid) -> Detail {
        let dead = world::is_dead(m, g);
        let mut flags = 0;
        if dead {
            flags |= ent::DEAD;
        }
        let mission = mission_entity(m, g);
        self.firsts
            .log(MISSION_ENTITY, "IS_ENTITY_A_MISSION_ENTITY", || {
                format!("{mission:?}")
            });
        if mission == Some(true) {
            flags |= ent::MISSION;
        }
        let mut weapon = 0;
        if !dead {
            if nat!(m, IS_PED_RAGDOLL, &Args::new().guid(g)).is_some_and(|r| r.bool()) {
                flags |= ent::RAGDOLL;
            }
            // In combat with the host (the one target sure to exist).
            let combat = nat!(m, IS_PED_IN_COMBAT, &Args::new().guid(g).guid(me)).map(|r| r.bool());
            self.firsts
                .log(IN_COMBAT, "IS_PED_IN_COMBAT", || format!("{combat:?}"));
            if combat == Some(true) {
                flags |= ent::COMBAT;
            }
            if world::shooting(m, g) {
                flags |= ent::SHOOTING | ent::COMBAT;
            }
            weapon = world::weapon(m, g);
            if weapon == world::UNARMED {
                weapon = 0;
            }
        }
        let car = world::vehicle_of(m, g);
        let seat = car.and_then(|c| world::seat_of(m, g, c));
        Detail {
            health: world::health(m, g).unwrap_or(0).clamp(0, 100_000),
            flags,
            car: car.filter(|_| seat.is_some()),
            seat: seat.unwrap_or(0),
            weapon,
            driven: false,
        }
    }

    fn vehicle_detail(&mut self, m: &Mod, g: Guid) -> Detail {
        let mut flags = 0;
        if world::engine_running(m, g) {
            flags |= ent::ENGINE;
        }
        if world::siren_on(m, g) {
            flags |= ent::SIREN;
        }
        let lock = nat!(m, GET_VEHICLE_DOOR_LOCK_STATUS, &Args::new().guid(g)).map(|r| r.int());
        self.firsts
            .log(LOCK_STATUS, "GET_VEHICLE_DOOR_LOCK_STATUS", || {
                format!("{lock:?}")
            });
        if lock.is_some_and(|l| l >= 2) {
            flags |= ent::LOCKED;
        }
        if mission_entity(m, g) == Some(true) {
            flags |= ent::MISSION;
        }
        if world::health(m, g) == Some(0) {
            flags |= ent::DEAD;
        }
        let body = world::body(m, g).unwrap_or(1.0).clamp(0.0, 1.0);
        Detail {
            health: (body * 1000.0).round() as i32,
            flags,
            driven: world::ped_in_seat(m, g, -1).is_some(),
            ..Detail::default()
        }
    }

    /// The guest hurt the copy of `id`: the real one takes it.
    pub(super) fn impact(&mut self, m: &Mod, id: u16, amount: i32, weapon: u32) {
        let Some(&g) = self.host.by_id.get(&id) else {
            dlog!(Debug, "crowd", "a hit on {id}, which is no longer followed");
            return;
        };
        let Some(kind) = self.host.tracked.get(&g).map(|t| t.kind) else {
            return;
        };
        if !world::exists(m, g) {
            return;
        }
        self.counts.impacts_taken += 1;
        if kind == ent::VEHICLE {
            let Some(body) = world::body(m, g) else {
                return;
            };
            let to = (body - amount as f32 / 1000.0).max(0.0);
            dlog!(
                Info,
                "crowd",
                "the guest hit vehicle {id} ({g}): body {body:.2} -> {to:.2}"
            );
            world::set_body(m, g, to);
        } else if !world::is_dead(m, g) {
            dlog!(
                Info,
                "crowd",
                "the guest hit ped {id} ({g}) for {amount} with {weapon:#x}"
            );
            world::apply_damage(m, g, amount, weapon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crowd::guest::STALE;

    #[test]
    fn ids_are_never_zero_and_not_given_twice() {
        let mut b = IdBook::default();
        let a = b.take().unwrap();
        let c = b.take().unwrap();
        assert_ne!(a, 0);
        assert_ne!(a, c);
        b.release(a);
        // A freed number waits for the whole round before coming back.
        assert_ne!(b.take().unwrap(), a);
    }

    #[test]
    fn ids_wrap_past_zero_and_skip_the_used() {
        let mut b = IdBook {
            last: u16::MAX - 1,
            used: HashSet::new(),
        };
        assert_eq!(b.take(), Some(u16::MAX));
        b.used.insert(1);
        assert_eq!(b.take(), Some(2), "0 is never given, 1 is in use");
    }

    #[test]
    fn a_full_book_gives_none() {
        let mut b = IdBook {
            last: 0,
            used: (1..=u16::MAX).collect(),
        };
        assert_eq!(b.take(), None);
    }

    fn ped(dist: f32) -> Cand {
        Cand {
            dist,
            vehicle: false,
            occupied: false,
            car: None,
            sent: false,
        }
    }

    fn car(dist: f32, occupied: bool) -> Cand {
        Cand {
            dist,
            vehicle: true,
            occupied,
            car: None,
            sent: false,
        }
    }

    #[test]
    fn busy_before_parked_and_near_before_far() {
        let cands = [car(5.0, false), ped(30.0), car(20.0, true), ped(10.0)];
        assert_eq!(choose(&cands, 10), vec![3, 2, 1, 0]);
        assert_eq!(choose(&cands, 2), vec![3, 2]);
    }

    #[test]
    fn a_vehicle_goes_with_its_people_or_not_at_all() {
        let rider = Cand {
            car: Some(0),
            ..ped(1.0)
        };
        let cands = [car(2.0, false), rider, rider, ped(50.0)];
        // Its riders make it busy, so it comes first, with both of them.
        assert_eq!(choose(&cands, 4), vec![0, 1, 2, 3]);
        // No room for the three of them: the lone ped still fits.
        assert_eq!(choose(&cands, 2), vec![3]);
        // A ped in a vehicle is never sent alone.
        assert!(!choose(&cands, 1).contains(&1));
    }

    #[test]
    fn what_was_sent_stays_unless_a_newcomer_is_clearly_nearer() {
        let sent = |dist: f32| Cand {
            sent: true,
            ..ped(dist)
        };
        // 50 m sent against a newcomer at 45 m: kept.
        assert_eq!(choose(&[sent(50.0), ped(45.0)], 1), vec![0]);
        // Against one at 20 m: given up.
        assert_eq!(choose(&[sent(50.0), ped(20.0)], 1), vec![1]);
        // Near ones: the 15 m margin counts.
        assert_eq!(choose(&[sent(10.0), ped(1.0)], 1), vec![0]);
    }

    #[test]
    fn still_entities_are_sent_twice_a_second() {
        assert!(
            due_to_send(false, Some(Duration::ZERO)),
            "moving or changed: every round"
        );
        assert!(due_to_send(true, None), "never sent: now");
        assert!(!due_to_send(true, Some(Duration::from_millis(300))));
        assert!(due_to_send(true, Some(RESEND_STILL)));
        assert!(
            RESEND_STILL < STALE / 2,
            "well within the guest's stale time"
        );
    }

    #[test]
    fn the_numbering_survives_a_clear() {
        let mut h = Host::default();
        h.ids.take();
        h.ids.take();
        h.clear();
        assert_eq!(h.ids.take(), Some(3));
    }
}
