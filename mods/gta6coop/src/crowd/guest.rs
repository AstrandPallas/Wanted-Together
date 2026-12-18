//! The guest's side of the crowd: inside the bubble its own street is
//! turned off and cleared away, and a copy of each of the host's entities
//! is made, kept where the host says, and hurt or killed as the host's is.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use coop_net::{Ent, MAX_ENTS, PlayerState, ent};
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Vector3};

use super::{
    A_PLAYER, Counts, Crowd, HIDDEN_CHECKS, MISSION_ENTITY, NEARBY_MAX, NEARBY_PEDS, NEARBY_VEHICLES, POPULATION_TYPE, RANDOM_COPS,
    Reaper, THIS_FRAME, arr, call, hide, lead, mission_entity, v3,
};
use crate::debug::dlog;
use crate::feature::Frame;
use crate::partner::{self, Order};
use crate::world::{self, Spawned};

/// A copy not heard of this long is removed.
pub(super) const STALE: Duration = Duration::from_secs(2);
/// A copy heard of within this is moved; older, it is left where it is.
const FRESH: Duration = Duration::from_millis(500);
/// The most copies kept.
const MAX_COPIES: usize = MAX_ENTS;
/// Copies are made only within this of the guest (m).
const SPAWN_RANGE: f32 = 220.0;
/// The least time between two spawns (ViceHook's block the fiber a while).
const SPAWN_GAP: Duration = Duration::from_millis(150);
/// Under ViceHook a spawn holds the game for a few frames, so copies come
/// slower there, and slower still while this player moves fast (driving
/// through traffic made the guest's game stall for seconds in 0.2.0).
const SPAWN_GAP_VICEHOOK: Duration = Duration::from_millis(450);
const SPAWN_GAP_FAST: Duration = Duration::from_millis(900);
/// This player moves fast above this (m/s): only vehicles are copied,
/// and only nearer ones.
const FAST_MPS: f32 = 15.0;
const SPAWN_RANGE_FAST: f32 = 140.0;
/// At most this many of this game's own entities are hidden at once.
const HIDE_MAX: usize = 256;
/// How many of the nearest waiting copies have their model asked for.
const LOAD_AHEAD: usize = 4;
/// How long a queued (larp) spawn is looked for, and how long a failed copy
/// waits before it is tried again.
const FIND_FOR: Duration = Duration::from_secs(3);
const RETRY_AFTER: Duration = Duration::from_secs(3);
/// A model not loaded this long is given up on for a while, so it does not
/// hold the farther copies back.
const LOAD_FOR: Duration = Duration::from_secs(5);
const MODEL_RETRY: Duration = Duration::from_secs(30);
/// Without this player, the host's world or the two places, everything is
/// held as it is this long before it is all taken down.
const MISSING_GRACE: Duration = Duration::from_secs(2);
/// No round at all from the host for this long: it is quiet (loading), and
/// its copies wait rather than being dropped one by one.
const HOST_QUIET: Duration = Duration::from_secs(1);
const FIND_RADIUS: f32 = 4.0;
/// Copies moved, checked and hurt-tested each frame, in turn.
const MOVE_BUDGET: usize = 24;
/// A vehicle copy further than this from the host's is put there (m).
const CAR_SNAP_M: f32 = 8.0;
const SNAP_Z_M: f32 = 3.0;
/// How hard a vehicle copy is pulled toward the host's place (1/s).
const PULL: f32 = 1.5;
/// A ped copy is put back in its seat at most this often.
const SEAT_EVERY: Duration = Duration::from_secs(1);
/// After this player hit a copy, how long its death here waits for the
/// host's word before the copy is made again.
const DEAD_GRACE: Duration = Duration::from_millis(1500);
/// A weapon is tried this often, this many times.
const EQUIP_EVERY: Duration = Duration::from_millis(500);
const EQUIP_TRIES: u8 = 10;
/// On-foot orders: given again only this often unless they change.
const ORDER_EVERY: Duration = Duration::from_millis(250);
const ORDER_MOVE_M: f32 = 1.5;
/// The guest's own street near it is looked over this often, and at most
/// this many of its entities are deleted a frame.
const CLEAR_EVERY: Duration = Duration::from_millis(250);
const HIDE_PER_FRAME: usize = 6;
/// The population switches are set again this often while inside, in case
/// something else turned them back.
const REASSERT_EVERY: Duration = Duration::from_secs(5);
/// The round trip is read this often, to lead copies by half of it.
const RTT_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    /// Not made yet.
    Empty,
    /// Queued with larp's create native: to be found there.
    Asked {
        at: Vector3,
        since: Instant,
    },
    Have(Guid),
    /// Could not be made, or died here while the host's lives: tried again
    /// from the time held.
    Failed(Instant),
}

pub(super) struct Mirror {
    pub(super) ent: Ent,
    heard: Instant,
    slot: Slot,
    /// The engine, siren and lock flags as last put on the copy.
    applied: Option<u16>,
    weapon: u32,
    weapon_tries: u8,
    weapon_at: Option<Instant>,
    order: Option<(Instant, Order)>,
    seat_at: Option<Instant>,
    hit_at: Option<Instant>,
    /// Since when its model has been asked for without loading.
    loading_since: Option<Instant>,
}

impl Mirror {
    fn new(ent: Ent, now: Instant) -> Self {
        Mirror {
            ent,
            heard: now,
            slot: Slot::Empty,
            applied: None,
            weapon: 0,
            weapon_tries: 0,
            weapon_at: None,
            order: None,
            seat_at: None,
            hit_at: None,
            loading_since: None,
        }
    }

    pub(super) fn have(&self) -> Option<Guid> {
        if let Slot::Have(g) = self.slot {
            Some(g)
        } else {
            None
        }
    }

    pub(super) fn vehicle(&self) -> bool {
        self.ent.kind == ent::VEHICLE
    }
}

/// A queued (larp) spawn whose copy was given up while on its way: found
/// and deleted when it turns up.
pub(super) struct Orphan {
    vehicle: bool,
    model: u64,
    at: Vector3,
    since: Instant,
}

/// The copies not heard of for too long.
fn stale_ids(heard: impl Iterator<Item = (u16, Instant)>, now: Instant) -> Vec<u16> {
    let mut out: Vec<u16> = heard
        .filter(|(_, at)| now.saturating_duration_since(*at) > STALE)
        .map(|(id, _)| id)
        .collect();
    out.sort_unstable();
    out
}

/// The order to make waiting copies in: the nearest to the guest first.
fn spawn_order(mut cands: Vec<(u16, f32)>) -> Vec<u16> {
    cands.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    cands.into_iter().map(|(id, _)| id).collect()
}

/// What to tell the host this player took off a copy whose host health is
/// `host` and whose health here is now `here`: all of it when the copy died
/// here, else what was lost, if anything.
fn impact_amount(host: i32, here: i32, dead: bool) -> Option<i32> {
    if dead {
        return Some(if host > 0 { host } else { 1000 });
    }
    let lost = host - here;
    (host > 0 && lost > 0).then_some(lost)
}

/// The same for a vehicle's body, read 0 to 1, in thousandths.
fn body_amount(host: f32, here: f32) -> Option<i32> {
    let lost = ((host - here) * 1000.0).round() as i32;
    (lost > 0).then_some(lost)
}

/// Whether `order` is worth giving, against the last one given `since` ago
/// (a ped's task restarts when given again; after `partner.rs`).
fn worth_giving(last: Option<(Duration, Order)>, order: Order) -> bool {
    let moved = |a: Vector3, b: Vector3| {
        world::flat_distance(a, b) > ORDER_MOVE_M || (a.z - b.z).abs() > ORDER_MOVE_M
    };
    match (last, order) {
        (_, Order::Hold) => false,
        (_, Order::Snap { .. }) => true,
        (None, _) => true,
        (
            Some((
                since,
                Order::Go {
                    to: was, speed: s0, ..
                },
            )),
            Order::Go { to, speed, .. },
        ) => (since >= ORDER_EVERY && (s0 != speed || moved(was, to))) || since >= ORDER_EVERY * 4,
        (Some((since, _)), _) => since >= ORDER_EVERY,
    }
}

/// What a copy's update needs from this frame.
pub(super) struct Ctx {
    now: Instant,
    me: Option<Guid>,
    my_car: Option<Guid>,
    /// Seconds to lead the host's places by (half the round trip).
    lead: f32,
}

impl Crowd {
    pub(super) fn guest_step(&mut self, m: &Mod, f: &Frame) {
        let now = Instant::now();
        let rounds = f.session.take_ents();
        let crowd = f.partner.world.map(|w| w.crowd);
        let dist = match (f.me_state, f.them) {
            (Some(a), Some(b)) => Some(world::flat_distance(v3(a.pos), v3(b.pos))),
            _ => None,
        };
        if f.me.is_none() || crowd.is_none() || dist.is_none() {
            let since = *self.missing_since.get_or_insert(now);
            if self.on
                && (self.thinned || !self.copies.is_empty())
                && now.saturating_duration_since(since) < MISSING_GRACE
            {
                // A moment without this player, the host's world or a
                // place: everything is held as it is.
                self.take(m, rounds, now);
                return;
            }
        } else {
            self.missing_since = None;
        }
        let wanted = self.on && crowd == Some(true);
        if let Some(inside) = self.bubble.update(dist) {
            if inside {
                self.counts.bubble_in += 1;
            } else {
                self.counts.bubble_out += 1;
            }
            dlog!(
                Info,
                "crowd",
                "{} the host's street ({} m from the host)",
                if inside { "entering" } else { "leaving" },
                dist.map_or("?".into(), |d| format!("{d:.0}"))
            );
        }
        let Some(me) = f.me.filter(|_| wanted && self.bubble.inside) else {
            if self.thinned || !self.copies.is_empty() {
                self.shutdown(
                    m,
                    if wanted {
                        "out of the host's street"
                    } else {
                        "not wanted"
                    },
                );
            }
            self.find_orphans(m, f.me);
            return;
        };
        if !self.thinned
            || self
                .thinned_at
                .is_none_or(|t| now.saturating_duration_since(t) > REASSERT_EVERY)
        {
            if !self.thinned {
                dlog!(
                    Info,
                    "crowd",
                    "turning this game's own street off near the host"
                );
            }
            self.set_population(m, false);
            self.thinned = true;
            self.thinned_at = Some(now);
        }
        self.suppress_this_frame(m);
        self.speed = f.me_state.map_or(0.0, |s| {
            let [x, y, z] = s.vel;
            (x * x + y * y + z * z).sqrt()
        });
        if self
            .rtt_at
            .is_none_or(|t| now.saturating_duration_since(t) > RTT_EVERY)
        {
            self.rtt_at = Some(now);
            self.lead = f
                .session
                .stats()
                .rtt_avg_ms
                .map_or(0.05, |ms| (ms / 2000.0).clamp(0.0, 0.5));
        }

        if !rounds.is_empty() {
            self.last_round = Some(now);
        }
        self.take(m, rounds, now);
        // When the whole host goes quiet (a loading screen there), the copies
        // wait as they are; only ones the host stopped sending are dropped.
        // Quiet means the host sends nothing at all, its player states too: an
        // empty street (no rounds, as the host sends none then) is not quiet.
        let host_quiet = self.last_round.is_some_and(|t| now.saturating_duration_since(t) > HOST_QUIET)
            && f.partner.state_age.is_none_or(|a| a > HOST_QUIET);
        if host_quiet && !self.quiet_logged {
            self.quiet_logged = true;
            dlog!(Info, "crowd", "nothing from the host for {} s: its street waits as it is", HOST_QUIET.as_secs());
        } else if !host_quiet && self.quiet_logged {
            self.quiet_logged = false;
            dlog!(Info, "crowd", "the host's street is coming again");
            for c in self.copies.values_mut() {
                c.heard = now;
            }
        }
        if !host_quiet {
            for id in stale_ids(self.copies.iter().map(|(id, c)| (*id, c.heard)), now) {
                self.drop_copy(m, id, "not heard of");
            }
        }

        let my_car = world::vehicle_of(m, me);
        let me_at = f
            .me_state
            .map(|s| v3(s.pos))
            .or_else(|| world::coords(m, me));
        if let Some(me_at) = me_at.filter(|_| !host_quiet) {
            self.spawn_next(m, me_at, now);
        }
        self.find_orphans(m, Some(me));

        let ctx = Ctx {
            now,
            me: Some(me),
            my_car,
            lead: self.lead,
        };
        let mut ids: Vec<u16> = self.copies.keys().copied().collect();
        ids.sort_unstable();
        if !ids.is_empty() && !host_quiet {
            let start = self.turn % ids.len();
            let take = ids.len().min(MOVE_BUDGET);
            self.turn = start + take;
            for i in 0..take {
                let id = ids[(start + i) % ids.len()];
                self.update(m, f, id, &ctx);
            }
        }

        self.thin(m, me, now);
    }

    /// Takes the host's latest rounds in.
    fn take(&mut self, m: &Mod, rounds: Vec<(u32, Vec<Ent>)>, now: Instant) {
        for (_, ents) in rounds {
            for e in ents {
                let room = self.copies.len() < MAX_COPIES;
                match self.copies.get_mut(&e.id) {
                    Some(c) if c.ent.model == e.model && c.ent.kind == e.kind => {
                        c.ent = e;
                        c.heard = now;
                    }
                    Some(_) => {
                        let id = e.id;
                        self.drop_copy(m, id, "now of another model");
                        self.counts.remodelled += 1;
                        self.copies.insert(id, Mirror::new(e, now));
                    }
                    None if room => {
                        self.copies.insert(e.id, Mirror::new(e, now));
                    }
                    None => {}
                }
            }
        }
    }

    /// Makes the nearest waiting copy, or looks for the one queued.
    fn spawn_next(&mut self, m: &Mod, me_at: Vector3, now: Instant) {
        if let Some((&id, at, since, vehicle, model)) =
            self.copies.iter().find_map(|(id, c)| match c.slot {
                Slot::Asked { at, since } => Some((id, at, since, c.vehicle(), c.ent.model)),
                _ => None,
            })
        {
            self.find_asked(m, id, at, since, vehicle, model, now);
            return;
        }
        let fast = self.speed > FAST_MPS;
        let gap = if fast {
            SPAWN_GAP_FAST
        } else if crate::vicehook::active() {
            SPAWN_GAP_VICEHOOK
        } else {
            SPAWN_GAP
        };
        let range = if fast { SPAWN_RANGE_FAST } else { SPAWN_RANGE };
        if self
            .last_spawn
            .is_some_and(|t| now.saturating_duration_since(t) < gap)
        {
            return;
        }
        let have = |cid: u16| self.copies.get(&cid).and_then(Mirror::have);
        let cands: Vec<(u16, f32)> = self
            .copies
            .iter()
            .filter(|(_, c)| match c.slot {
                Slot::Empty => true,
                Slot::Failed(retry) => now >= retry,
                _ => false,
            })
            .filter(|(_, c)| {
                !c.ent.has(ent::DEAD) && now.saturating_duration_since(c.heard) < FRESH
            })
            .filter(|(_, c)| c.ent.car.is_none_or(|cid| have(cid).is_some()))
            // Moving fast, people on foot are passed in a moment: only
            // vehicles (and the people in them) are made.
            .filter(|(_, c)| !fast || c.vehicle() || c.ent.car.is_some())
            .map(|(id, c)| (*id, world::flat_distance(v3(c.ent.pos), me_at)))
            .filter(|(_, d)| *d <= range)
            .collect();
        for id in spawn_order(cands).into_iter().take(LOAD_AHEAD) {
            let Some(c) = self.copies.get(&id) else {
                continue;
            };
            let (kind, model, heading) = (c.ent.kind, c.ent.model, c.ent.rot[2]);
            let car = c
                .ent
                .car
                .and_then(|cid| self.copies.get(&cid))
                .and_then(Mirror::have);
            let pos = c.ent.pos;
            if !world::load_model(m, model) {
                // A model that never loads gives way to the others.
                if let Some(c) = self.copies.get_mut(&id) {
                    let since = *c.loading_since.get_or_insert(now);
                    if now.saturating_duration_since(since) > LOAD_FOR {
                        dlog!(
                            Debug,
                            "crowd",
                            "model {model:016x} of {id} did not load within {} s: left for {} s",
                            LOAD_FOR.as_secs(),
                            MODEL_RETRY.as_secs()
                        );
                        self.counts.spawn_failures += 1;
                        c.loading_since = None;
                        c.slot = Slot::Failed(now + MODEL_RETRY);
                    }
                }
                continue;
            }
            let at = car
                .and_then(|g| world::coords(m, g))
                .map_or(v3(pos), |p| Vector3::new(p.x, p.y, p.z + 2.0));
            self.last_spawn = Some(now);
            let vehicle = kind == ent::VEHICLE;
            let got = if vehicle {
                world::request_vehicle(m, model, at, heading)
            } else {
                world::request_ped(m, model, at, heading)
            };
            if let Some(c) = self.copies.get_mut(&id) {
                c.loading_since = None;
            }
            match got {
                Spawned::Made(g) => self.setup(m, id, g, car, vehicle, now),
                Spawned::Queued => {
                    if let Some(c) = self.copies.get_mut(&id) {
                        c.slot = Slot::Asked { at, since: now };
                    }
                }
                Spawned::Refused => {
                    self.counts.spawn_failures += 1;
                    dlog!(Debug, "crowd", "a copy of {id} ({model:016x}) was refused");
                    if let Some(c) = self.copies.get_mut(&id) {
                        c.slot = Slot::Failed(now + RETRY_AFTER);
                    }
                }
            }
            return;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn find_asked(
        &mut self,
        m: &Mod,
        id: u16,
        at: Vector3,
        since: Instant,
        vehicle: bool,
        model: u64,
        now: Instant,
    ) {
        let mut known: Vec<Guid> = self.copies.values().filter_map(Mirror::have).collect();
        known.extend(self.reaper.protect.iter().copied());
        let found = if vehicle {
            world::closest_vehicle(m, at, FIND_RADIUS, model).filter(|g| !known.contains(g))
        } else {
            world::closest_ped_of(m, at, FIND_RADIUS, model, &known)
        };
        match found {
            Some(g) => {
                let car = self
                    .copies
                    .get(&id)
                    .and_then(|c| c.ent.car)
                    .and_then(|cid| self.copies.get(&cid))
                    .and_then(Mirror::have);
                self.setup(m, id, g, car, vehicle, now);
            }
            None if now.saturating_duration_since(since) > FIND_FOR => {
                self.counts.spawn_failures += 1;
                dlog!(
                    Debug,
                    "crowd",
                    "the copy of {id} ({model:016x}) did not turn up within {} s",
                    FIND_FOR.as_secs()
                );
                if let Some(c) = self.copies.get_mut(&id) {
                    c.slot = Slot::Failed(now + RETRY_AFTER);
                }
                // It may still come: deleted if it does.
                self.orphans.push(Orphan {
                    vehicle,
                    model,
                    at,
                    since: now,
                });
            }
            None => {}
        }
    }

    /// A copy was made: readies it and keeps it.
    fn setup(&mut self, m: &Mod, id: u16, g: Guid, car: Option<Guid>, vehicle: bool, now: Instant) {
        let Some(c) = self.copies.get_mut(&id) else {
            self.reaper.delete(m, g, vehicle);
            return;
        };
        if c.vehicle() {
            nat!(
                m,
                SET_ENTITY_AS_MISSION_ENTITY,
                &Args::new().guid(g).bool(true).bool(true)
            );
            world::set_rotation(m, g, v3(c.ent.rot));
            world::set_velocity(m, g, v3(c.ent.vel));
        } else {
            world::make_obedient(m, g);
            world::set_invincible(m, g, false);
            if c.ent.health > 0 {
                world::set_health(m, g, c.ent.health);
            }
            if let Some(car) = car {
                world::put_in(m, g, car, i32::from(c.ent.seat));
                c.seat_at = Some(now);
            }
        }
        c.slot = Slot::Have(g);
        self.counts.spawned += 1;
        dlog!(
            Debug,
            "crowd",
            "copy of {id} ({} {:016x}) made: {g}",
            if c.vehicle() { "vehicle" } else { "ped" },
            c.ent.model
        );
    }

    /// Moves one copy after the host's, and checks its health both ways.
    fn update(&mut self, m: &Mod, f: &Frame, id: u16, ctx: &Ctx) {
        let car = self
            .copies
            .get(&id)
            .and_then(|c| c.ent.car)
            .and_then(|cid| self.copies.get(&cid))
            .and_then(Mirror::have);
        let Some(c) = self.copies.get_mut(&id) else {
            return;
        };
        let Slot::Have(g) = c.slot else { return };
        if !world::exists(m, g) {
            dlog!(Debug, "crowd", "the copy of {id} is gone; making it again");
            self.counts.lost += 1;
            c.slot = Slot::Failed(ctx.now + RETRY_AFTER);
            return;
        }
        if Some(g) == ctx.my_car {
            // This player took it: left alone.
            return;
        }
        if c.vehicle() {
            update_vehicle(m, f, id, c, g, ctx, &mut self.counts);
        } else {
            update_ped(m, f, id, c, g, car, ctx, &mut self.counts, &mut self.reaper);
        }
    }

    /// Hides what is left of this game's own street near this player, a
    /// few a frame: out of sight and without collision. Nothing the game's
    /// population owns is deleted; with the density at 0 the game lets
    /// those go by itself, and anything still here is shown again when this
    /// player leaves the host's street.
    fn thin(&mut self, m: &Mod, me: Guid, now: Instant) {
        let ours: HashSet<Guid> = self.copies.values().filter_map(Mirror::have).collect();
        if self
            .cleared_at
            .is_none_or(|t| now.saturating_duration_since(t) > CLEAR_EVERY)
        {
            self.cleared_at = Some(now);
            // Forget the hidden ones the game has let go, a few per look.
            let check: Vec<Guid> = self.hidden.keys().copied().skip(self.hidden_turn % self.hidden.len().max(1)).take(HIDDEN_CHECKS).collect();
            self.hidden_turn = self.hidden_turn.wrapping_add(HIDDEN_CHECKS);
            for g in check {
                if !world::exists(m, g) {
                    self.hidden.remove(&g);
                }
            }
            // A hidden car this player got into is shown again.
            if let Some(car) = world::vehicle_of(m, me)
                && self.hidden.remove(&car).is_some()
            {
                hide(m, car, false);
                for s in -1..world::passenger_seats(m, car) {
                    if let Some(p) = world::ped_in_seat(m, car, s)
                        && self.hidden.remove(&p).is_some()
                    {
                        hide(m, p, false);
                    }
                }
                dlog!(Info, "crowd", "this player got into a hidden car {car}: shown again");
            }
            for vehicles in [false, true] {
                let (bit, name) = if vehicles {
                    (NEARBY_VEHICLES, "GET_PED_NEARBY_VEHICLES")
                } else {
                    (NEARBY_PEDS, "GET_PED_NEARBY_PEDS")
                };
                let list = match self.lister.list(m, me, vehicles) {
                    Ok(list) => {
                        self.firsts
                            .log(bit, name, || format!("{} near this player", list.len()));
                        list
                    }
                    Err(e) => {
                        self.firsts.log(bit, name, || format!("nothing read: {e}"));
                        continue;
                    }
                };
                for g in list {
                    if !ours.contains(&g)
                        && !self.hidden.contains_key(&g)
                        && !self.reaper.spared(g)
                        && !self.doomed.iter().any(|(d, _)| *d == g)
                        && self.doomed.len() < NEARBY_MAX as usize
                    {
                        self.doomed.push_back((g, vehicles));
                    }
                }
            }
        }
        let mut done = 0;
        while done < HIDE_PER_FRAME && self.hidden.len() < HIDE_MAX {
            let Some((g, vehicle)) = self.doomed.pop_front() else {
                break;
            };
            if ours.contains(&g)
                || self.hidden.contains_key(&g)
                || self.reaper.spared(g)
                || g == me
                || !world::exists(m, g)
            {
                continue;
            }
            done += 1;
            let mission = mission_entity(m, g);
            self.firsts
                .log(MISSION_ENTITY, "IS_ENTITY_A_MISSION_ENTITY", || {
                    format!("{mission:?}")
                });
            if mission != Some(false) {
                continue;
            }
            if self.types_logged < 8 {
                self.types_logged += 1;
                let kind =
                    nat!(m, GET_ENTITY_POPULATION_TYPE, &Args::new().guid(g)).map(|r| r.int());
                self.firsts
                    .log(POPULATION_TYPE, "GET_ENTITY_POPULATION_TYPE", || {
                        format!("{kind:?}")
                    });
                dlog!(
                    Debug,
                    "crowd",
                    "hiding this game's own {} {g}: population type {kind:?}",
                    if vehicle { "vehicle" } else { "ped" }
                );
            }
            if vehicle {
                // The player's own car, or one a copy or the stand-in sits
                // in, stays.
                if self.reaper.me.is_some_and(|p| world::vehicle_of(m, p) == Some(g)) {
                    continue;
                }
                let seats = world::passenger_seats(m, g);
                let people: Vec<Guid> = (-1..seats)
                    .filter_map(|s| world::ped_in_seat(m, g, s))
                    .collect();
                if people
                    .iter()
                    .any(|p| *p == me || ours.contains(p) || self.reaper.spared(*p))
                {
                    continue;
                }
                for p in people {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.hidden.entry(p) {
                        hide(m, p, true);
                        e.insert(false);
                    }
                }
            } else {
                let player = nat!(m, IS_PED_A_PLAYER, &Args::new().guid(g)).map(|r| r.bool());
                self.firsts
                    .log(A_PLAYER, "IS_PED_A_PLAYER", || format!("{player:?}"));
                if player != Some(false) {
                    continue;
                }
                if let Some(car) = world::vehicle_of(m, g)
                    && (ours.contains(&car) || self.reaper.spared(car))
                {
                    continue;
                }
            }
            hide(m, g, true);
            self.hidden.insert(g, vehicle);
            self.counts.cleared += 1;
        }
    }

    /// Shows again every one of this game's own entities hidden here.
    fn unhide_all(&mut self, m: &Mod) {
        if self.hidden.is_empty() {
            return;
        }
        let mut shown = 0;
        for (g, _) in self.hidden.drain() {
            if world::exists(m, g) {
                hide(m, g, false);
                shown += 1;
            }
        }
        dlog!(
            Info,
            "crowd",
            "showed {shown} of this game's own people and vehicles again"
        );
    }

    /// The density multipliers the game resets each frame: 0 while this
    /// player is in the host's street.
    fn suppress_this_frame(&mut self, m: &Mod) {
        let a = nat!(
            m,
            _SET_PED_DENSITY_MULTIPLIER_THIS_FRAME,
            &Args::new().float(0.0)
        );
        nat!(
            m,
            SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME,
            &Args::new().float(0.0)
        );
        nat!(
            m,
            SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            &Args::new().float(0.0)
        );
        nat!(
            m,
            SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            &Args::new().float(0.0)
        );
        nat!(
            m,
            SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            &Args::new().float(0.0)
        );
        self.firsts.log(
            THIS_FRAME,
            "the *_DENSITY_MULTIPLIER_THIS_FRAME natives",
            || if a.is_some() { "called".into() } else { "could not be called".into() },
        );
    }

    /// The population switches: off (`false`) near the host, back on after.
    fn set_population(&mut self, m: &Mod, on: bool) {
        let cap = if on { 1.0 } else { 0.0 };
        nat!(
            m,
            _SET_MAX_AMBIENT_PED_DENSITY_MULTIPLIER,
            &Args::new().float(cap)
        );
        nat!(
            m,
            _SET_VEHICLE_DENSITY_MULTIPLIER_CAP,
            &Args::new().float(cap)
        );
        let cops = nat!(m, SET_CREATE_RANDOM_COPS, &Args::new().bool(on));
        nat!(m, SET_RANDOM_TRAINS, &Args::new().bool(on));
        nat!(m, SET_RANDOM_BOATS, &Args::new().bool(on));
        self.firsts.log(
            RANDOM_COPS,
            "SET_CREATE_RANDOM_COPS / SET_RANDOM_TRAINS / SET_RANDOM_BOATS",
            || {
                if cops.is_some() {
                    "called".into()
                } else {
                    "could not be called".into()
                }
            },
        );
    }

    /// Removes one copy, and the people in it if it is a vehicle. A copy
    /// this player sits in (or the stand-in, or their car) is only
    /// forgotten, never deleted.
    fn drop_copy(&mut self, m: &Mod, id: u16, why: &str) {
        let Some(c) = self.copies.remove(&id) else {
            return;
        };
        self.counts.removed += 1;
        dlog!(Debug, "crowd", "removing the copy of {id}: {why}");
        match c.slot {
            Slot::Have(g) => {
                if c.vehicle() {
                    for r in self.copies.values_mut().filter(|r| r.ent.car == Some(id)) {
                        if let Slot::Have(p) = r.slot {
                            self.reaper.delete(m, p, false);
                            r.slot = Slot::Empty;
                        }
                    }
                }
                if !self.reaper.delete(m, g, c.vehicle()) {
                    dlog!(
                        Info,
                        "crowd",
                        "the copy of {id} ({g}) is left in the world, not deleted: this player is in it, or it was deleted a moment ago"
                    );
                }
            }
            Slot::Asked { at, .. } => self.orphans.push(Orphan {
                vehicle: c.vehicle(),
                model: c.ent.model,
                at,
                since: Instant::now(),
            }),
            _ => {}
        }
    }

    /// Deletes every copy (but one this player is in) and turns this game's
    /// street back on.
    pub(super) fn shutdown(&mut self, m: &Mod, why: &str) {
        if !self.copies.is_empty() {
            dlog!(
                Info,
                "crowd",
                "deleting {} copies ({why})",
                self.copies.len()
            );
        }
        let now = Instant::now();
        // People first, so none is left in a deleted vehicle.
        for vehicles in [false, true] {
            for c in self.copies.values().filter(|c| c.vehicle() == vehicles) {
                match c.slot {
                    Slot::Have(g) => {
                        self.reaper.delete(m, g, vehicles);
                    }
                    Slot::Asked { at, .. } => self.orphans.push(Orphan {
                        vehicle: vehicles,
                        model: c.ent.model,
                        at,
                        since: now,
                    }),
                    _ => {}
                }
            }
        }
        self.counts.removed += self.copies.len() as u64;
        self.copies.clear();
        self.doomed.clear();
        self.unhide_all(m);
        if self.thinned {
            dlog!(Info, "crowd", "turning this game's own street back on");
            self.set_population(m, true);
            self.thinned = false;
            self.thinned_at = None;
        }
    }

    /// Looks for one queued copy given up on, and deletes it if found.
    pub(super) fn find_orphans(&mut self, m: &Mod, me: Option<Guid>) {
        let now = Instant::now();
        self.orphans
            .retain(|o| now.saturating_duration_since(o.since) <= FIND_FOR);
        let Some(o) = self.orphans.first() else {
            return;
        };
        let not: Vec<Guid> = self
            .copies
            .values()
            .filter_map(Mirror::have)
            .chain(me)
            .chain(self.reaper.protect.iter().copied())
            .collect();
        let found = if o.vehicle {
            world::closest_vehicle(m, o.at, FIND_RADIUS, o.model).filter(|g| !not.contains(g))
        } else {
            world::closest_ped_of(m, o.at, FIND_RADIUS, o.model, &not)
        };
        if let Some(g) = found {
            let vehicle = o.vehicle;
            self.reaper.delete(m, g, vehicle);
            self.orphans.remove(0);
        } else {
            // The next one, next frame.
            self.orphans.rotate_left(1);
        }
    }
}

/// Health, seat and place for a ped copy.
#[allow(clippy::too_many_arguments)]
fn update_ped(
    m: &Mod,
    f: &Frame,
    id: u16,
    c: &mut Mirror,
    g: Guid,
    car: Option<Guid>,
    ctx: &Ctx,
    counts: &mut Counts,
    reaper: &mut Reaper,
) {
    let now = ctx.now;
    if c.ent.has(ent::DEAD) {
        if !world::is_dead(m, g) {
            world::set_health(m, g, 0);
            counts.deaths += 1;
        }
        return;
    }
    let dead = world::is_dead(m, g);
    // Hurt by this player (or the car they drive): told to the host, and
    // the health put back to the host's, whose word it is.
    if let Some(me) = ctx.me
        && (world::damaged_by(m, g, me)
            || ctx.my_car.is_some_and(|car| world::damaged_by(m, g, car)))
    {
        let here = world::health(m, g).unwrap_or(c.ent.health);
        if let Some(amount) = impact_amount(c.ent.health, here, dead) {
            let weapon = world::weapon(m, me);
            if f.session.send_impact(id, amount, weapon) {
                counts.impacts_sent += 1;
            }
            c.hit_at = Some(now);
            dlog!(
                Debug,
                "crowd",
                "hit the copy of {id} for {amount} (dead here: {dead})"
            );
        }
        world::clear_damage(m, g);
    }
    if dead {
        if c.hit_at
            .is_some_and(|t| now.saturating_duration_since(t) < DEAD_GRACE)
        {
            return;
        }
        // Dead here, alive there: never raised, made again.
        dlog!(
            Debug,
            "crowd",
            "the copy of {id} died here but lives on the host's game: making it again"
        );
        reaper.delete(m, g, false);
        c.slot = Slot::Failed(now + RETRY_AFTER);
        c.order = None;
        counts.respawns += 1;
        return;
    }
    if c.ent.health > 0 && world::health(m, g).is_some_and(|h| (h - c.ent.health).abs() > 1) {
        world::set_health(m, g, c.ent.health);
    }
    if c.ent.weapon != 0
        && c.ent.weapon != c.weapon
        && c.weapon_tries < EQUIP_TRIES
        && c.weapon_at
            .is_none_or(|t| now.saturating_duration_since(t) >= EQUIP_EVERY)
    {
        c.weapon_at = Some(now);
        c.weapon_tries += 1;
        if world::equip(m, g, c.ent.weapon, true) {
            c.weapon = c.ent.weapon;
            c.weapon_tries = 0;
        }
    }

    // A seat.
    match (c.ent.car, car) {
        (Some(_), Some(car)) => {
            if world::vehicle_of(m, g) != Some(car)
                && c.seat_at
                    .is_none_or(|t| now.saturating_duration_since(t) >= SEAT_EVERY)
            {
                c.seat_at = Some(now);
                world::put_in(m, g, car, i32::from(c.ent.seat));
            }
            return;
        }
        // Its vehicle's copy is not here (yet).
        (Some(_), None) => return,
        (None, _) => {
            if world::vehicle_of(m, g).is_some() {
                world::stop(m, g);
                world::place(m, g, v3(c.ent.pos), c.ent.rot[2]);
                c.order = None;
                return;
            }
        }
    }

    // On foot: walked after the host's, as the stand-in is.
    let age = now.saturating_duration_since(c.heard);
    if age > FRESH {
        return;
    }
    let (Some(at), Some(heading)) = (world::coords(m, g), world::heading(m, g)) else {
        return;
    };
    let state = PlayerState {
        pos: arr(lead(c.ent.pos, c.ent.vel, age.as_secs_f32() + ctx.lead)),
        vel: c.ent.vel,
        heading: c.ent.rot[2],
        ..PlayerState::default()
    };
    let order = partner::foot_order(at, heading, &state);
    if !worth_giving(
        c.order.map(|(t, o)| (now.saturating_duration_since(t), o)),
        order,
    ) {
        return;
    }
    match order {
        Order::Snap { at, heading } => {
            counts.snaps += 1;
            world::place(m, g, at, heading);
        }
        Order::Go { to, speed, heading } => {
            world::go_to(m, g, to, speed, heading);
        }
        Order::Aim { to, speed, .. } => {
            world::go_to(m, g, to, speed, None);
        }
        Order::Turn(h) => world::set_heading(m, g, h),
        Order::Hold => {}
    }
    c.order = Some((now, order));
}

/// Body, switches and place for a vehicle copy.
fn update_vehicle(
    m: &Mod,
    f: &Frame,
    id: u16,
    c: &mut Mirror,
    g: Guid,
    ctx: &Ctx,
    counts: &mut Counts,
) {
    let now = ctx.now;
    let host_body = (c.ent.health as f32 / 1000.0).clamp(0.0, 1.0);
    if let Some(here) = world::body(m, g) {
        if let Some(me) = ctx.me
            && (world::damaged_by(m, g, me)
                || ctx.my_car.is_some_and(|car| world::damaged_by(m, g, car)))
        {
            if let Some(amount) = body_amount(host_body, here) {
                if f.session.send_impact(id, amount, world::weapon(m, me)) {
                    counts.impacts_sent += 1;
                }
                c.hit_at = Some(now);
                dlog!(
                    Debug,
                    "crowd",
                    "hit vehicle copy {id}: body {here:.2} against the host's {host_body:.2}"
                );
            }
            world::clear_damage(m, g);
        }
        if (here - host_body).abs() > 0.02 {
            world::set_body(m, g, host_body);
        }
    }

    let flags = c.ent.flags & (ent::ENGINE | ent::SIREN | ent::LOCKED);
    let changed = c
        .applied
        .map_or(ent::ENGINE | ent::SIREN | ent::LOCKED, |a| a ^ flags);
    if changed & ent::ENGINE != 0 {
        world::set_engine(m, g, flags & ent::ENGINE != 0);
    }
    if changed & ent::SIREN != 0 {
        world::set_siren(m, g, flags & ent::SIREN != 0);
    }
    if changed & ent::LOCKED != 0 {
        nat!(
            m,
            SET_VEHICLE_DOORS_LOCKED,
            &Args::new()
                .guid(g)
                .int(if flags & ent::LOCKED != 0 { 2 } else { 1 })
        );
    }
    c.applied = Some(flags);

    if c.ent.has(ent::DEAD) {
        return;
    }
    let age = now.saturating_duration_since(c.heard);
    if age > FRESH {
        return;
    }
    let Some(car_at) = world::coords(m, g) else {
        return;
    };
    let at = lead(c.ent.pos, c.ent.vel, age.as_secs_f32() + ctx.lead);
    let vel = v3(c.ent.vel);
    let gap = world::flat_distance(car_at, at);
    if gap > CAR_SNAP_M || (car_at.z - at.z).abs() > SNAP_Z_M {
        counts.snaps += 1;
        world::place(m, g, at, c.ent.rot[2]);
        world::set_rotation(m, g, v3(c.ent.rot));
        world::set_velocity(m, g, vel);
        return;
    }
    let speed = (vel.x * vel.x + vel.y * vel.y).sqrt();
    if speed < 0.2 && gap < 0.3 {
        // Parked where it should be: left to settle.
        return;
    }
    let corrected = Vector3::new(
        vel.x + (at.x - car_at.x) * PULL,
        vel.y + (at.y - car_at.y) * PULL,
        vel.z + (at.z - car_at.z) * PULL,
    );
    world::set_rotation(m, g, v3(c.ent.rot));
    world::set_velocity(m, g, corrected);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_unheard_for_two_seconds_are_stale() {
        let now = Instant::now() + Duration::from_secs(10);
        let heard = [
            (3, now - Duration::from_millis(2500)),
            (1, now - Duration::from_millis(100)),
            (2, now - Duration::from_secs(5)),
        ];
        assert_eq!(stale_ids(heard.into_iter(), now), vec![2, 3]);
    }

    #[test]
    fn the_nearest_is_made_first() {
        assert_eq!(
            spawn_order(vec![(4, 30.0), (2, 5.0), (9, 5.0), (1, 100.0)]),
            vec![2, 9, 4, 1]
        );
        assert!(spawn_order(Vec::new()).is_empty());
    }

    #[test]
    fn hits_are_what_was_lost_or_all_of_it() {
        assert_eq!(impact_amount(200, 150, false), Some(50));
        assert_eq!(impact_amount(200, 200, false), None);
        assert_eq!(impact_amount(200, 210, false), None, "healed is no hit");
        assert_eq!(impact_amount(180, 0, true), Some(180));
        assert_eq!(
            impact_amount(0, 0, true),
            Some(1000),
            "health unread: a killing blow"
        );
        assert_eq!(impact_amount(0, 50, false), None);
        assert_eq!(body_amount(1.0, 0.75), Some(250));
        assert_eq!(body_amount(0.5, 0.5), None);
    }

    #[test]
    fn orders_are_not_repeated_every_frame() {
        let go = |x: f32, speed: f32| Order::Go {
            to: Vector3::new(x, 0.0, 0.0),
            speed,
            heading: None,
        };
        assert!(worth_giving(None, go(0.0, 1.0)));
        assert!(!worth_giving(
            Some((Duration::from_millis(50), go(0.0, 1.0))),
            go(3.0, 1.0)
        ));
        assert!(worth_giving(
            Some((ORDER_EVERY, go(0.0, 1.0))),
            go(3.0, 1.0)
        ));
        assert!(!worth_giving(
            Some((ORDER_EVERY, go(0.0, 1.0))),
            go(0.5, 1.0)
        ));
        assert!(worth_giving(
            Some((ORDER_EVERY, go(0.0, 1.0))),
            go(0.5, 2.0)
        ));
        assert!(worth_giving(
            Some((ORDER_EVERY * 4, go(0.0, 1.0))),
            go(0.0, 1.0)
        ));
        assert!(worth_giving(
            Some((Duration::ZERO, go(0.0, 1.0))),
            Order::Snap {
                at: Vector3::new(0.0, 0.0, 0.0),
                heading: 0.0
            }
        ));
        assert!(!worth_giving(None, Order::Hold));
    }
}
