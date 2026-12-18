//! The host's street on the guest: the people and traffic around the two
//! players, as the host's game has them, drawn on the guest's game in place
//! of its own.
//!
//! On the host, every 100 ms, the peds and vehicles near the host and near
//! the guest's stand-in are read (`GET_PED_NEARBY_PEDS`,
//! `GET_PED_NEARBY_VEHICLES`), given a number each, and sent
//! ([`coop_net::Session::send_ents`]), the nearest to the guest first and
//! busy vehicles before parked ones. A hit the guest lands on a copy comes
//! back as [`Event::Impact`] and is dealt to the real one. The host's own
//! ped and car, the guest's stand-in and the copy of the guest's car are
//! never sent: `partner.rs` draws those on each side already.
//!
//! On the guest, near the host (inside 250 m, left past 320 m), the game's
//! own population is turned off, what is left of it nearby is deleted a few
//! a frame, and a copy of each of the host's entities is made, one a frame,
//! and kept where the host says. The host's word wins: a copy the host has
//! dead dies here, a copy that dies here while the host's lives is made
//! again, and health lost here is reported and put back to the host's.
//!
//! Under ViceHook (VODKA) a spawn is made at once but blocks for a few
//! frames, so the guest makes one copy at a time with a gap between. Under
//! larp a spawn is queued and the copy is found by place and model the
//! frames after, one at a time.
//!
//! Several natives used here are not confirmed in this build: the first
//! answer of each is logged once (see `UNTESTED`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use coop_net::{Ent, Event, MAX_ENTS, PlayerState, ent, round2};
use larp_mod_api::menu::Ui;
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Result4, Vector3};

use crate::debug::dlog;
use crate::feature::{Feature, Frame};
use crate::partner::{self, Order};
use crate::world::{self, Spawned};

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

const NATIVES: &[(&str, u64)] = &[
    ("GET_PED_NEARBY_PEDS", n::GET_PED_NEARBY_PEDS),
    ("GET_PED_NEARBY_VEHICLES", n::GET_PED_NEARBY_VEHICLES),
    (
        "_SET_MAX_AMBIENT_PED_DENSITY_MULTIPLIER",
        n::_SET_MAX_AMBIENT_PED_DENSITY_MULTIPLIER,
    ),
    (
        "_SET_VEHICLE_DENSITY_MULTIPLIER_CAP",
        n::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP,
    ),
    ("SET_CREATE_RANDOM_COPS", n::SET_CREATE_RANDOM_COPS),
    ("SET_RANDOM_TRAINS", n::SET_RANDOM_TRAINS),
    ("SET_RANDOM_BOATS", n::SET_RANDOM_BOATS),
    (
        "_SET_PED_DENSITY_MULTIPLIER_THIS_FRAME",
        n::_SET_PED_DENSITY_MULTIPLIER_THIS_FRAME,
    ),
    (
        "SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME",
        n::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME,
    ),
    (
        "SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        n::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    ),
    (
        "SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        n::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    ),
    (
        "SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        n::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
    ),
    ("GET_ENTITY_POPULATION_TYPE", n::GET_ENTITY_POPULATION_TYPE),
    ("IS_ENTITY_A_MISSION_ENTITY", n::IS_ENTITY_A_MISSION_ENTITY),
    ("IS_PED_IN_COMBAT", n::IS_PED_IN_COMBAT),
    ("IS_PED_A_PLAYER", n::IS_PED_A_PLAYER),
    ("IS_PED_RAGDOLL", n::IS_PED_RAGDOLL),
    (
        "GET_VEHICLE_DOOR_LOCK_STATUS",
        n::GET_VEHICLE_DOOR_LOCK_STATUS,
    ),
    ("SET_VEHICLE_DOORS_LOCKED", n::SET_VEHICLE_DOORS_LOCKED),
    (
        "SET_ENTITY_AS_MISSION_ENTITY",
        n::SET_ENTITY_AS_MISSION_ENTITY,
    ),
];

/// The natives not yet confirmed in this build, by their bit in
/// [`Firsts`]: the first answer of each is logged.
const NEARBY_VEHICLES: u32 = 0;
const POPULATION_TYPE: u32 = 1;
const MISSION_ENTITY: u32 = 2;
const IN_COMBAT: u32 = 3;
const A_PLAYER: u32 = 4;
const LOCK_STATUS: u32 = 5;
const RANDOM_COPS: u32 = 7;
const THIS_FRAME: u32 = 9;
const NEARBY_PEDS: u32 = 8;

// ---- The host.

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

// ---- The guest.

/// The guest shows the host's street inside this flat distance of the host
/// (m), and stops past the second: a gap so the edge does not flicker.
const BUBBLE_IN: f32 = 250.0;
const BUBBLE_OUT: f32 = 320.0;
/// A copy not heard of this long is removed.
const STALE: Duration = Duration::from_secs(2);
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

/// The most entries a nearby list may have to be believed.
const NEARBY_MAX: u32 = 256;

fn v3(a: [f32; 3]) -> Vector3 {
    Vector3::new(a[0], a[1], a[2])
}

fn arr(v: Vector3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

/// Where something at `pos` moving at `vel` is `secs` later (at most 1 s).
fn lead(pos: [f32; 3], vel: [f32; 3], secs: f32) -> Vector3 {
    let s = secs.clamp(0.0, 1.0);
    Vector3::new(
        pos[0] + vel[0] * s,
        pos[1] + vel[1] * s,
        pos[2] + vel[2] * s,
    )
}

/// Reads a script array of guids, as `GET_PED_NEARBY_PEDS` leaves one: at
/// +8 the count (u32), at +10h each entry's size (16), the entries from
/// +28h. Refuses anything of another shape.
///
/// # Safety
/// `addr` is 0 or the address the native wrote, whose header and entries
/// are readable memory.
unsafe fn read_array(addr: u64) -> Result<Vec<Guid>, String> {
    if addr == 0 {
        return Err("no array (null)".into());
    }
    if !plausible_address(addr) {
        return Err(format!("an implausible address {addr:#x}"));
    }
    let base = addr as *const u8;
    // SAFETY: the header is readable by the caller's contract; the reads
    // are unaligned-safe.
    let (count, size) = unsafe {
        (
            std::ptr::read_unaligned(base.add(8).cast::<u32>()),
            std::ptr::read_unaligned(base.add(0x10).cast::<u32>()),
        )
    };
    if count > NEARBY_MAX {
        return Err(format!("an implausible count {count}"));
    }
    if size != 16 {
        return Err(format!("entries of {size} bytes, not 16"));
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        // SAFETY: entry `i` lies within the `count` entries the header
        // announces, checked above to be few and of 16 bytes.
        let (low, high) = unsafe {
            let at = base.add(0x28 + i * 16);
            (
                std::ptr::read_unaligned(at.cast::<u64>()),
                std::ptr::read_unaligned(at.add(8).cast::<u64>()),
            )
        };
        let g = Guid { low, high };
        if g.is_some() {
            out.push(g);
        }
    }
    Ok(out)
}

fn plausible_address(a: u64) -> bool {
    (0x1_0000..0x0000_7fff_ffff_0000).contains(&a) && a.is_multiple_of(8)
}

/// The slots of the buffer `GET_PED_NEARBY_VEHICLES` is given: its second
/// argument is untyped, so it gets room for either a pointer or a list.
const VEHICLE_SLOTS: usize = 0x300;

/// What `GET_PED_NEARBY_VEHICLES` left in its buffer.
#[derive(Debug, PartialEq)]
enum Listed {
    /// Nothing written: nothing near (or a form not understood).
    Empty,
    /// Slot 0 holds a script array's address, as the peds native leaves.
    Pointer(u64),
    /// The buffer itself was filled: a count, then 16-byte guids.
    InPlace(Vec<Guid>),
    Implausible(String),
}

/// Reads the vehicles buffer without following any pointer.
fn parse_listed(buf: &[u64]) -> Listed {
    let Some(&first) = buf.first() else {
        return Listed::Empty;
    };
    if first == 0 {
        return if buf.iter().all(|&w| w == 0) {
            Listed::Empty
        } else {
            Listed::Implausible("slot 0 empty but the buffer written".into())
        };
    }
    if first <= u64::from(NEARBY_MAX) {
        let count = first as usize;
        // The entries after a 16-byte header (its second half empty), or
        // straight after the count.
        for start in [2usize, 1] {
            let end = start + count * 2;
            if end > buf.len() || (start == 2 && buf[1] != 0) {
                continue;
            }
            let guids: Vec<Guid> = buf[start..end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|w| Guid {
                    low: w[0],
                    high: w[1],
                })
                .collect();
            if guids.iter().all(|g| g.is_some()) {
                return Listed::InPlace(guids);
            }
        }
        return Listed::Implausible(format!("a count of {count} without that many entries"));
    }
    if plausible_address(first) {
        return Listed::Pointer(first);
    }
    Listed::Implausible(format!("slot 0 is {first:#x}"))
}

/// Lists what is near a ped. The vehicles native is untested: the first
/// form it answers in is logged, and anything implausible switches it off
/// for the session.
#[derive(Default)]
struct Lister {
    vehicles_off: bool,
    form_logged: bool,
}

impl Lister {
    fn list(&mut self, m: &Mod, ped: Guid, vehicles: bool) -> Result<Vec<Guid>, String> {
        if vehicles {
            self.vehicles(m, ped)
        } else {
            peds_near(m, ped)
        }
    }

    fn vehicles(&mut self, m: &Mod, ped: Guid) -> Result<Vec<Guid>, String> {
        if self.vehicles_off {
            return Err("switched off for this session".into());
        }
        let mut buf = vec![0u64; VEHICLE_SLOTS];
        if nat!(
            m,
            GET_PED_NEARBY_VEHICLES,
            &Args::new().guid(ped).ptr(buf.as_mut_ptr())
        )
        .is_none()
        {
            return Err("the call did not run".into());
        }
        let (got, form) = match parse_listed(&buf) {
            Listed::Empty => (Ok(Vec::new()), None),
            // SAFETY: the game put this address where a script array's goes;
            // `read_array` checks its header before reading entries.
            Listed::Pointer(a) => (
                unsafe { read_array(a) },
                Some("slot 0 points at a script array"),
            ),
            Listed::InPlace(list) => (Ok(list), Some("the buffer was filled in place")),
            Listed::Implausible(why) => (Err(why), None),
        };
        match &got {
            Ok(list) => {
                if let Some(form) = form.filter(|_| !self.form_logged) {
                    self.form_logged = true;
                    dlog!(
                        Info,
                        "crowd",
                        "GET_PED_NEARBY_VEHICLES answers: {form} ({} vehicles; not yet confirmed in this build)",
                        list.len()
                    );
                }
            }
            Err(why) => {
                self.vehicles_off = true;
                dlog!(
                    Warn,
                    "crowd",
                    "GET_PED_NEARBY_VEHICLES gave {why}: not called again this session (no vehicles shared or cleared)"
                );
            }
        }
        got
    }
}

/// The peds the game lists near `ped` (`GET_PED_NEARBY_PEDS`, tested).
pub(crate) fn peds_near(m: &Mod, ped: Guid) -> Result<Vec<Guid>, String> {
    let mut out: u64 = 0;
    if nat!(
        m,
        GET_PED_NEARBY_PEDS,
        &Args::new().guid(ped).ptr(&raw mut out).int(-1)
    )
    .is_none()
    {
        return Err("the call did not run".into());
    }
    // SAFETY: `out` is what the native left: still 0, or the address of the
    // script array it filled, which `read_array` checks for shape before
    // reading entries.
    unsafe { read_array(out) }
}

/// How long a deleted entity is remembered, never to be deleted again: the
/// game tears one down over several frames, and a second delete crashes it.
const DELETED_FOR: Duration = Duration::from_secs(5);

/// Whether `g` may be deleted: not one of `protect` (this player, their
/// vehicle, the stand-in, the copy of the partner's car) and not deleted
/// within [`DELETED_FOR`].
fn may_delete(g: Guid, protect: &[Guid], recent: &HashMap<Guid, Instant>, now: Instant) -> bool {
    g.is_some()
        && !protect.contains(&g)
        && recent
            .get(&g)
            .is_none_or(|t| now.saturating_duration_since(*t) > DELETED_FOR)
}

/// Every delete goes through here.
#[derive(Default)]
struct Reaper {
    me: Option<Guid>,
    protect: Vec<Guid>,
    recent: HashMap<Guid, Instant>,
}

impl Reaper {
    /// The entities never to be deleted this frame.
    fn guard(&mut self, m: &Mod, me: Option<Guid>, also: &[Option<Guid>]) {
        self.me = me;
        self.protect.clear();
        self.protect.extend(me);
        self.protect
            .extend(me.and_then(|p| world::vehicle_of(m, p)));
        self.protect.extend(also.iter().flatten());
        let now = Instant::now();
        self.recent
            .retain(|_, t| now.saturating_duration_since(*t) <= DELETED_FOR);
    }

    /// Protected, or deleted a moment ago.
    fn spared(&self, g: Guid) -> bool {
        !may_delete(g, &self.protect, &self.recent, Instant::now())
    }

    /// Deletes `g` unless spared, or a vehicle this player is in.
    fn delete(&mut self, m: &Mod, g: Guid, vehicle: bool) -> bool {
        if self.spared(g)
            || (vehicle
                && self
                    .me
                    .is_some_and(|me| world::vehicle_of(m, me) == Some(g)))
        {
            return false;
        }
        self.recent.insert(g, Instant::now());
        world::delete(m, g, vehicle);
        true
    }
}

/// `IS_ENTITY_A_MISSION_ENTITY`; `None` when the call did not run.
pub(crate) fn mission_entity(m: &Mod, e: Guid) -> Option<bool> {
    nat!(m, IS_ENTITY_A_MISSION_ENTITY, &Args::new().guid(e)).map(|r| r.bool())
}

/// Hides one of this game's own entities (or shows it again): out of
/// sight, held still (so it can't fall through the map without collision)
/// and without collision.
fn hide(m: &Mod, g: Guid, hidden: bool) {
    if hidden {
        world::freeze(m, g, true);
        world::set_visible(m, g, false);
        world::set_collision(m, g, false);
    } else {
        world::set_collision(m, g, true);
        world::set_visible(m, g, true);
        world::freeze(m, g, false);
    }
}

/// Hidden entities checked for still being there per look.
const HIDDEN_CHECKS: usize = 32;

/// The first answer of each untested native, logged once.
#[derive(Default)]
struct Firsts(u32);

impl Firsts {
    fn log(&mut self, bit: u32, name: &str, what: impl FnOnce() -> String) {
        if self.0 & (1 << bit) == 0 {
            self.0 |= 1 << bit;
            dlog!(
                Info,
                "crowd",
                "{name} first answer: {} (not yet confirmed in this build)",
                what()
            );
        }
    }
}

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
struct Detail {
    health: i32,
    flags: u16,
    car: Option<Guid>,
    seat: i8,
    weapon: u32,
    /// A vehicle with someone at the wheel.
    driven: bool,
}

/// One of the host's entities, followed.
struct Tracked {
    id: u16,
    kind: u8,
    model: u64,
    seen: Instant,
    pos: [f32; 3],
    rot: [f32; 3],
    vel: [f32; 3],
    /// Unread until its first turn; not sent before.
    detail: Option<Detail>,
    /// When it was last sent, and what it was then (place, turn, health,
    /// flags).
    sent_at: Option<Instant>,
    sent_as: Option<([f32; 3], [f32; 3], i32, u16)>,
}

#[derive(Default)]
struct Host {
    ids: IdBook,
    tracked: HashMap<Guid, Tracked>,
    by_id: HashMap<u16, Guid>,
    round: u32,
    last: Option<Instant>,
    turn: usize,
    last_sent: usize,
    /// The ids chosen last round.
    chosen: HashSet<u16>,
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

    fn clear(&mut self) {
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

// ---- The guest's copies.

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

struct Mirror {
    ent: Ent,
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

    fn have(&self) -> Option<Guid> {
        if let Slot::Have(g) = self.slot {
            Some(g)
        } else {
            None
        }
    }

    fn vehicle(&self) -> bool {
        self.ent.kind == ent::VEHICLE
    }
}

/// A queued (larp) spawn whose copy was given up while on its way: found
/// and deleted when it turns up.
struct Orphan {
    vehicle: bool,
    model: u64,
    at: Vector3,
    since: Instant,
}

/// Whether the guest is near enough the host to show the host's street.
#[derive(Default)]
pub(crate) struct Bubble {
    pub(crate) inside: bool,
}

impl Bubble {
    /// Takes the flat distance to the host (`None`: unknown, outside); the
    /// new state when it changed.
    pub(crate) fn update(&mut self, dist: Option<f32>) -> Option<bool> {
        let now = match dist {
            None => false,
            Some(d) if self.inside => d <= BUBBLE_OUT,
            Some(d) => d < BUBBLE_IN,
        };
        (now != self.inside).then(|| {
            self.inside = now;
            now
        })
    }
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

/// What the crowd has done, for the dump.
#[derive(Default)]
struct Counts {
    rounds: u64,
    sent: u64,
    impacts_taken: u64,
    spawned: u64,
    spawn_failures: u64,
    removed: u64,
    remodelled: u64,
    respawns: u64,
    lost: u64,
    deaths: u64,
    snaps: u64,
    impacts_sent: u64,
    cleared: u64,
    bubble_in: u64,
    bubble_out: u64,
}

/// What a copy's update needs from this frame.
struct Ctx {
    now: Instant,
    me: Option<Guid>,
    my_car: Option<Guid>,
    /// Seconds to lead the host's places by (half the round trip).
    lead: f32,
}

pub struct Crowd {
    /// This player's switch: on the host, whether its street is sent; on
    /// the guest, whether the host's is shown.
    on: bool,
    host: Host,
    copies: HashMap<u16, Mirror>,
    orphans: Vec<Orphan>,
    bubble: Bubble,
    /// The population is turned off here (and must be turned back on).
    thinned: bool,
    thinned_at: Option<Instant>,
    last_spawn: Option<Instant>,
    turn: usize,
    doomed: VecDeque<(Guid, bool)>,
    /// This game's own entities hidden near the host (whether a vehicle).
    /// They are never deleted: deleting what the game's population owns
    /// is what likely crashed guests in 0.2.0.
    hidden: HashMap<Guid, bool>,
    hidden_turn: usize,
    /// When the host's last round came, and whether its going quiet is
    /// logged.
    last_round: Option<Instant>,
    quiet_logged: bool,
    /// This player's speed, m/s, at the last guest step.
    speed: f32,
    cleared_at: Option<Instant>,
    lead: f32,
    rtt_at: Option<Instant>,
    /// Population types of the first few entities deleted, logged.
    types_logged: u8,
    firsts: Firsts,
    counts: Counts,
    lister: Lister,
    reaper: Reaper,
    missing_since: Option<Instant>,
}

impl Default for Crowd {
    fn default() -> Self {
        Crowd {
            on: true,
            host: Host::default(),
            copies: HashMap::new(),
            orphans: Vec::new(),
            bubble: Bubble::default(),
            thinned: false,
            thinned_at: None,
            last_spawn: None,
            turn: 0,
            doomed: VecDeque::new(),
            hidden: HashMap::new(),
            hidden_turn: 0,
            last_round: None,
            quiet_logged: false,
            speed: 0.0,
            cleared_at: None,
            lead: 0.05,
            rtt_at: None,
            types_logged: 0,
            firsts: Firsts::default(),
            counts: Counts::default(),
            lister: Lister::default(),
            reaper: Reaper::default(),
            missing_since: None,
        }
    }
}

impl Crowd {
    /// On the host: whether its street is offered (`WorldState::crowd`).
    pub fn sharing(&self) -> bool {
        self.on
    }

    /// The mission entities ([`ent::MISSION`]) by their ids, for
    /// `mission_sync.rs`: on the host the ones sent last round, on the guest
    /// the copies made of them.
    pub fn mission_ents(&self, hosting: bool) -> Vec<(u16, Guid)> {
        if hosting {
            self.host
                .tracked
                .iter()
                .filter(|(_, t)| self.host.chosen.contains(&t.id) && t.detail.is_some_and(|d| d.flags & ent::MISSION != 0))
                .map(|(g, t)| (t.id, *g))
                .collect()
        } else {
            self.copies
                .iter()
                .filter(|(_, c)| c.ent.has(ent::MISSION))
                .filter_map(|(id, c)| c.have().map(|g| (*id, g)))
                .collect()
        }
    }

    /// The guard without a frame: this player and their vehicle, and the
    /// stand-in and car copy last known (they may still be about).
    fn keep_guard(&mut self, m: &Mod, me: Option<Guid>) {
        let last: Vec<Option<Guid>> = self.reaper.protect.iter().copied().map(Some).collect();
        self.reaper.guard(m, me, &last);
    }

    // ---- The host.

    fn host_step(&mut self, m: &Mod, f: &Frame) {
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
    fn impact(&mut self, m: &Mod, id: u16, amount: i32, weapon: u32) {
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

    // ---- The guest.

    fn guest_step(&mut self, m: &Mod, f: &Frame) {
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
    fn shutdown(&mut self, m: &Mod, why: &str) {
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
    fn find_orphans(&mut self, m: &Mod, me: Option<Guid>) {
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

impl Feature for Crowd {
    fn name(&self) -> &'static str {
        "crowd"
    }

    fn step(&mut self, m: &Mod, f: &Frame) -> Option<(String, bool)> {
        self.reaper.guard(m, f.me, &[f.stand_in, f.their_car]);
        if f.hosting {
            if self.thinned || !self.copies.is_empty() {
                self.shutdown(m, "hosting now");
            }
            if self.on {
                self.host_step(m, f);
            }
        } else {
            if !self.host.tracked.is_empty() {
                self.host.clear();
            }
            self.guest_step(m, f);
        }
        None
    }

    fn idle(&mut self, m: &Mod, me: Option<Guid>) {
        if self.thinned || !self.copies.is_empty() || !self.orphans.is_empty() {
            self.keep_guard(m, me);
        }
        if self.thinned || !self.copies.is_empty() {
            self.shutdown(m, "not connected");
        }
        if !self.host.tracked.is_empty() {
            self.host.clear();
        }
        self.find_orphans(m, me);
    }

    fn on_event(&mut self, m: &Mod, f: &Frame, e: &Event) {
        if let Event::Impact {
            ent,
            amount,
            weapon,
        } = e
            && f.hosting
            && self.on
        {
            self.impact(m, *ent, *amount, *weapon);
        }
    }

    fn menu(&mut self, ui: &mut Ui, _connected: bool) {
        if ui.toggle(
            "Share the street (the host's people and traffic)",
            &mut self.on,
        ) {
            dlog!(
                Info,
                "crowd",
                "street sharing switched {} from the menu",
                if self.on { "on" } else { "off" }
            );
        }
    }

    fn command(&mut self, words: &[&str]) -> Option<Result<String, String>> {
        let [first, rest @ ..] = words else {
            return None;
        };
        if !first.eq_ignore_ascii_case("crowd") {
            return None;
        }
        let word = rest.first().map(|w| w.to_ascii_lowercase());
        Some(match (word.as_deref(), rest.len()) {
            (None, _) | (Some("status"), 1) => Ok(self.describe()),
            (Some("on"), 1) => {
                self.on = true;
                Ok("street sharing on: the host sends its people and traffic, the guest shows them near the host".into())
            }
            (Some("off"), 1) => {
                self.on = false;
                Ok("street sharing off: each game keeps its own street".into())
            }
            _ => Err("use: crowd on | off | status".into()),
        })
    }

    fn reset(&mut self, m: &Mod, me: Option<Guid>) {
        self.keep_guard(m, me);
        self.missing_since = None;
        self.shutdown(m, "the session ended");
        self.host.clear();
        self.bubble = Bubble::default();
        self.last_spawn = None;
        self.find_orphans(m, me);
    }

    fn natives(&self) -> &'static [(&'static str, u64)] {
        NATIVES
    }

    fn describe(&self) -> String {
        let c = &self.counts;
        let peds = self
            .copies
            .values()
            .filter(|c| !c.vehicle() && c.have().is_some())
            .count();
        let cars = self
            .copies
            .values()
            .filter(|c| c.vehicle() && c.have().is_some())
            .count();
        format!(
            "sharing {}; host: {} sent in {} rounds (last {}, {} followed), hits taken {}; guest: copies {peds} peds {cars} vehicles of {} heard, made {}, failed {}, removed {}, remodelled {}, remade {}, lost {}, killed {}, snaps {}, hits sent {}, own street hidden {}, street entered {} left {}{}",
            if self.on { "on" } else { "off" },
            c.sent,
            c.rounds,
            self.host.last_sent,
            self.host.tracked.len(),
            c.impacts_taken,
            self.copies.len(),
            c.spawned,
            c.spawn_failures,
            c.removed,
            c.remodelled,
            c.respawns,
            c.lost,
            c.deaths,
            c.snaps,
            c.impacts_sent,
            c.cleared,
            c.bubble_in,
            c.bubble_out,
            if self.thinned {
                "; this game's street is off"
            } else {
                ""
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn protected_and_just_deleted_entities_are_never_deleted() {
        let g = |n: u64| Guid { low: n, high: 1 };
        let now = Instant::now() + Duration::from_secs(60);
        let mut recent = HashMap::new();
        recent.insert(g(2), now - Duration::from_secs(1));
        recent.insert(g(3), now - Duration::from_secs(6));
        let protect = [g(9), g(10)];
        assert!(may_delete(g(1), &protect, &recent, now));
        assert!(
            !may_delete(g(9), &protect, &recent, now),
            "this player, their car, the stand-in, their car copy"
        );
        assert!(
            !may_delete(g(2), &protect, &recent, now),
            "deleted a moment ago"
        );
        assert!(may_delete(g(3), &protect, &recent, now), "long enough ago");
        assert!(!may_delete(Guid::NONE, &protect, &recent, now));
    }

    #[test]
    fn the_vehicles_buffer_is_read_in_either_form() {
        let mut buf = vec![0u64; 16];
        assert_eq!(parse_listed(&buf), Listed::Empty);
        buf[0] = 0x0000_01a0_1234_5678;
        assert_eq!(parse_listed(&buf), Listed::Pointer(0x0000_01a0_1234_5678));
        // In place: a count, a 16-byte header, then guids.
        let mut buf = vec![0u64; 16];
        buf[0] = 2;
        buf[2..6].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(
            parse_listed(&buf),
            Listed::InPlace(vec![Guid { low: 1, high: 2 }, Guid { low: 3, high: 4 }])
        );
        // Or straight after the count.
        let mut buf = vec![0u64; 16];
        buf[0] = 1;
        buf[1..3].copy_from_slice(&[7, 8]);
        assert_eq!(
            parse_listed(&buf),
            Listed::InPlace(vec![Guid { low: 7, high: 8 }])
        );
        // A count with nothing behind it, an odd pointer, or a stray write.
        let mut buf = vec![0u64; 16];
        buf[0] = 3;
        assert!(matches!(parse_listed(&buf), Listed::Implausible(_)));
        buf[0] = 0x0000_01a0_1234_5679;
        assert!(matches!(parse_listed(&buf), Listed::Implausible(_)));
        buf[0] = 0;
        buf[5] = 1;
        assert!(matches!(parse_listed(&buf), Listed::Implausible(_)));
    }

    #[test]
    fn the_bubble_has_a_gap() {
        let mut b = Bubble::default();
        assert_eq!(b.update(Some(260.0)), None);
        assert_eq!(b.update(Some(240.0)), Some(true));
        assert_eq!(
            b.update(Some(300.0)),
            None,
            "still inside between the edges"
        );
        assert_eq!(b.update(Some(330.0)), Some(false));
        assert_eq!(
            b.update(Some(300.0)),
            None,
            "still outside between the edges"
        );
        assert_eq!(b.update(Some(10.0)), Some(true));
        assert_eq!(b.update(None), Some(false), "the host unknown: outside");
    }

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

    #[test]
    fn leading_is_capped_at_a_second() {
        let p = lead([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], 5.0);
        assert!((p.x - 10.0).abs() < 1e-4);
        let p = lead([1.0, 2.0, 3.0], [10.0, 0.0, 0.0], -1.0);
        assert_eq!((p.x, p.y, p.z), (1.0, 2.0, 3.0));
    }

    /// A script array laid out as the game leaves one.
    fn array(count: u32, size: u32, guids: &[(u64, u64)]) -> Vec<u64> {
        let mut words = vec![0u64; 5 + guids.len() * 2];
        words[1] = u64::from(count);
        words[2] = u64::from(size);
        for (i, (low, high)) in guids.iter().enumerate() {
            words[5 + i * 2] = *low;
            words[6 + i * 2] = *high;
        }
        words
    }

    #[test]
    fn script_arrays_are_read_and_checked() {
        let words = array(3, 16, &[(1, 2), (0, 0), (5, 6)]);
        // SAFETY: the buffer holds the header and the three entries.
        let got = unsafe { read_array(words.as_ptr() as u64) }.unwrap();
        assert_eq!(
            got,
            vec![Guid { low: 1, high: 2 }, Guid { low: 5, high: 6 }],
            "empty entries are left out"
        );

        let words = array(2, 8, &[(1, 2), (3, 4)]);
        // SAFETY: as above; the size check refuses before any entry is read.
        assert!(unsafe { read_array(words.as_ptr() as u64) }.is_err());
        let words = array(NEARBY_MAX + 1, 16, &[]);
        // SAFETY: the count check refuses before any entry is read.
        assert!(unsafe { read_array(words.as_ptr() as u64) }.is_err());
        // SAFETY: refused before any read.
        assert!(unsafe { read_array(0) }.is_err());
        // SAFETY: refused before any read.
        assert!(unsafe { read_array(0x10) }.is_err());
    }

    #[test]
    fn commands() {
        let mut c = Crowd::default();
        assert!(c.command(&["switch"]).is_none());
        assert!(c.command(&["crowd", "off"]).unwrap().is_ok());
        assert!(!c.sharing());
        assert!(c.command(&["CROWD", "On"]).unwrap().is_ok());
        assert!(c.sharing());
        assert!(
            c.command(&["crowd"])
                .unwrap()
                .unwrap()
                .starts_with("sharing on")
        );
        assert!(c.command(&["crowd", "status"]).unwrap().is_ok());
        assert!(c.command(&["crowd", "maybe"]).unwrap().is_err());
    }
}
