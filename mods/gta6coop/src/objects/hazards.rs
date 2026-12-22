//! Fires and flying projectiles (off by default, experimental: `objects
//! fires on`).
//!
//! **The host** lists, every 250 ms, the fires round each player
//! (`GET_NUMBER_OF_FIRES_IN_RANGE` to know there are some, then
//! `GET_CLOSEST_FIRE_POS` asked from the player and from points round them,
//! since it only gives the nearest) and one flying projectile round each
//! (`IS_PROJECTILE_IN_AREA`, narrowed down like an explosion). Each keeps a
//! number while it lasts ([`Tracker`]), and the list goes out as a round
//! ([`coop_net::Session::send_hazards`]; an empty one says there are none).
//!
//! **The guest** starts a copy of each host fire (`START_SCRIPT_FIRE`) and
//! puts it out (`STOP_FIRE_IN_RANGE` round its place: no remover for one fire
//! is named in this build) when it has been missing from the rounds for 2 s
//! while the host talks, or when the session ends ([`FireCopies`]). Copies do
//! no harm the host does not decide: the host's own fire is what burns the
//! guest's stand-in. Projectiles are only logged: there is no safe native to
//! draw one, and the explosion at the end arrives as a `Boom` anyway.
//!
//! Fires the guest's own game starts near its player (not where a copy is or
//! was) are asked of the host once each ([`coop_net::Session::send_hazard_ask`]),
//! and the host starts them for real where none burns already, and puts its
//! own out after [`MADE_FOR`] (a script fire may never burn out by itself).
//!
//! None of these natives is confirmed in this build. Argument shapes are the
//! catalogue's (`vendor/larp-mod-api/src/catalog.rs`); what they mean is
//! GTA V's, except `START_SCRIPT_FIRE` (`v f q f i`, read as RDR2's tail:
//! place, size, sound set, strength, flags: a guess). First answers are
//! logged; nonsense switches the part off for the game run.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use coop_net::{Hazard, MAX_HAZARDS, hazard, round2};
use larp_mod_api::menu::Ui;
use larp_mod_api::natives as n;
use larp_mod_api::{Args, Mod, Vector3};

use super::{BoomBook, arr, call, dist3, locate, v3};
use crate::debug::dlog;
use crate::feature::Frame;

macro_rules! nat {
    ($m:expr, $name:ident, $args:expr) => {
        call($m, n::$name, stringify!($name), $args)
    };
}

/// How often fires and projectiles are listed.
const EVERY: Duration = Duration::from_millis(250);
/// How far round a player fires are listed (m).
const FIRE_RADIUS: f32 = 60.0;
/// The points round a player `GET_CLOSEST_FIRE_POS` is asked from, besides
/// the player: eight ways at each of these distances (m).
const FIRE_RINGS: [f32; 2] = [20.0, 42.0];
/// Fires this close are one (the game spreads one into many small ones).
const FIRE_SAME_M: f32 = 3.0;
/// A fire's own little patch, counted for its size (m).
const FIRE_PATCH_M: f32 = 4.0;
/// The biggest size sent.
const FIRE_MAX_SCALE: f32 = 25.0;
/// How far round a player projectiles are looked for (m), across and up.
const PROJ_RADIUS: f32 = 60.0;
const PROJ_HEIGHT: f32 = 30.0;
/// Narrowed down to this (m).
const PROJ_FINE: f32 = 3.0;
/// A projectile this far from where one was a round ago is the same (m).
const PROJ_SAME_M: f32 = 35.0;
/// Unseen this long, a fire or a projectile is forgotten (detection
/// flickers: a fire missed in one listing is still burning).
const FIRE_FORGET: Duration = Duration::from_millis(1500);
const PROJ_FORGET: Duration = Duration::from_millis(600);
/// A copy missing from the host's rounds this long is put out.
const COPY_STALE: Duration = Duration::from_secs(2);
/// The host has said nothing for this long: its copies wait.
const HOST_QUIET: Duration = Duration::from_secs(1);
/// The guest's own fire this near a copy (or one put out lately) is the
/// copy's spread, not its own (m).
const COPY_NEAR_M: f32 = 8.0;
/// A copy put out is still "near" for this long (its embers).
const COPY_EMBERS: Duration = Duration::from_secs(5);
/// A copy heard this far from where it was started is started again (m).
const COPY_MOVED_M: f32 = 5.0;
/// The guest asks once per place this long.
const ASK_AGAIN: Duration = Duration::from_secs(30);
/// The host starts nothing where one of its own burns this near (m).
const BURNING_M: f32 = 4.0;
/// The host puts out a fire it started for the guest after this.
const MADE_FOR: Duration = Duration::from_secs(30);
/// Put out this far round its place (m).
const STOP_M: f32 = 3.0;
/// A started fire is looked for this long after.
const CHECK_AFTER: Duration = Duration::from_secs(1);
/// Started fires never found before `START_SCRIPT_FIRE` is taken for
/// making none.
const NEVER_STARTED: u32 = 5;
/// Nonsense counts before the lister is switched off.
const NONSENSE: u32 = 5;
/// Listings in a row with fires counted but none found.
const NONE_FOUND: u32 = 20;
/// A projectile at every look for this long is nonsense.
const PROJ_ALWAYS: Duration = Duration::from_secs(20);
/// The size a guest's ask is started at when it gave none.
const START_SIZE: f32 = 2.0;
/// `START_SCRIPT_FIRE`'s strength (a guess).
const START_STRENGTH: f32 = 1.0;

/// Bits of [`Hazards::firsts`]: the first answer of each, logged once.
const COUNT: u32 = 0;
const CLOSEST: u32 = 1;
const START: u32 = 2;
const STOP: u32 = 3;
const PROJ: u32 = 4;

// ---- Pure: numbers that last.

/// One fire or projectile followed.
#[derive(Clone, Debug)]
struct Seen {
    id: u16,
    kind: u8,
    pos: [f32; 3],
    vel: [f32; 3],
    scale: f32,
    seen: Instant,
}

fn same_m(kind: u8) -> f32 {
    if kind == hazard::PROJECTILE { PROJ_SAME_M } else { FIRE_SAME_M }
}

fn forget_after(kind: u8) -> Duration {
    if kind == hazard::PROJECTILE { PROJ_FORGET } else { FIRE_FORGET }
}

/// Gives each fire or projectile a number that lasts while it does: one
/// found where one of its kind was (nearest first) keeps that one's number;
/// numbers are never 0 and not given again while in use.
#[derive(Default)]
struct Tracker {
    last: u16,
    list: Vec<Seen>,
}

impl Tracker {
    fn next_id(&mut self) -> u16 {
        for _ in 0..=u16::MAX {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.list.iter().any(|s| s.id == self.last) {
                return self.last;
            }
        }
        0
    }

    /// One listing: `(kind, place, size)` each. The numbers of the new ones.
    fn update(&mut self, found: &[(u8, [f32; 3], f32)], now: Instant) -> Vec<u16> {
        // Pairs nearest first, each side once.
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (fi, (kind, pos, _)) in found.iter().enumerate() {
            for (si, s) in self.list.iter().enumerate() {
                let d = dist3(s.pos, *pos);
                if s.kind == *kind && d <= same_m(*kind) {
                    pairs.push((d, fi, si));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut found_of: Vec<Option<usize>> = vec![None; self.list.len()];
        let mut matched = vec![false; found.len()];
        for (_, fi, si) in pairs {
            if !matched[fi] && found_of[si].is_none() {
                matched[fi] = true;
                found_of[si] = Some(fi);
            }
        }
        for (si, fi) in found_of.into_iter().enumerate() {
            let Some(fi) = fi else { continue };
            let (_, pos, scale) = found[fi];
            let s = &mut self.list[si];
            let dt = now.saturating_duration_since(s.seen).as_secs_f32();
            if s.kind == hazard::PROJECTILE && dt > 0.0 {
                let old = s.pos;
                s.vel = round2([0, 1, 2].map(|i| ((pos[i] - old[i]) / dt).clamp(-999.0, 999.0)));
            }
            s.pos = pos;
            s.scale = scale;
            s.seen = now;
        }
        let mut new = Vec::new();
        for (fi, (kind, pos, scale)) in found.iter().enumerate() {
            if matched[fi] {
                continue;
            }
            let id = self.next_id();
            if id == 0 {
                break;
            }
            self.list.push(Seen { id, kind: *kind, pos: *pos, vel: [0.0; 3], scale: *scale, seen: now });
            new.push(id);
        }
        self.list.retain(|s| now.saturating_duration_since(s.seen) <= forget_after(s.kind));
        new
    }

    /// What goes in a round: projectiles first (they are brief), at most
    /// [`MAX_HAZARDS`].
    fn hazards(&self) -> Vec<Hazard> {
        let mut out: Vec<Hazard> = self.list.iter().map(|s| Hazard { id: s.id, kind: s.kind, pos: s.pos, vel: s.vel, scale: s.scale, weapon: 0 }).collect();
        out.sort_by_key(|h| (std::cmp::Reverse(h.kind), h.id));
        out.truncate(MAX_HAZARDS);
        out
    }

    fn get(&self, id: u16) -> Option<&Seen> {
        self.list.iter().find(|s| s.id == id)
    }

    fn clear(&mut self) {
        self.list.clear();
    }
}

/// Merges listings from several points: one within [`FIRE_SAME_M`] of one
/// already kept is the same.
fn merge(into: &mut Vec<[f32; 3]>, pos: [f32; 3]) -> bool {
    if into.iter().any(|p| dist3(*p, pos) <= FIRE_SAME_M) {
        return false;
    }
    into.push(pos);
    true
}

/// The points round `at` the nearest fire is asked from.
fn probe_points(at: [f32; 3]) -> Vec<[f32; 3]> {
    let mut out = vec![at];
    for r in FIRE_RINGS {
        for i in 0..8u8 {
            let a = f32::from(i) * std::f32::consts::FRAC_PI_4;
            out.push([at[0] + r * a.cos(), at[1] + r * a.sin(), at[2]]);
        }
    }
    out
}

/// What became of a host fire heard.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Heard {
    /// Not copied yet: start it.
    New,
    /// Copied already.
    Same,
    /// Its number now names a fire somewhere else: put out the old, start it.
    Moved([f32; 3]),
}

#[derive(Clone, Debug)]
struct FireCopy {
    pos: [f32; 3],
    heard: Instant,
}

/// The guest's copies of the host's fires, by the host's number.
#[derive(Default)]
struct FireCopies {
    by: HashMap<u16, FireCopy>,
    /// Places of copies put out lately, and when.
    embers: Vec<([f32; 3], Instant)>,
}

impl FireCopies {
    fn hear(&mut self, h: &Hazard, now: Instant) -> Heard {
        match self.by.get_mut(&h.id) {
            Some(c) if dist3(c.pos, h.pos) <= COPY_MOVED_M => {
                c.heard = now;
                Heard::Same
            }
            Some(c) => {
                let old = c.pos;
                *c = FireCopy { pos: h.pos, heard: now };
                self.embers.push((old, now));
                Heard::Moved(old)
            }
            None => {
                self.by.insert(h.id, FireCopy { pos: h.pos, heard: now });
                Heard::New
            }
        }
    }

    /// The copies missing from the rounds too long, taken out: to put out.
    /// None while the host is quiet (the link, not the fires).
    fn stale(&mut self, now: Instant, host_quiet: bool) -> Vec<(u16, [f32; 3])> {
        self.embers.retain(|(_, at)| now.saturating_duration_since(*at) <= COPY_EMBERS);
        if host_quiet {
            return Vec::new();
        }
        let mut out: Vec<(u16, [f32; 3])> = self.by.iter().filter(|(_, c)| now.saturating_duration_since(c.heard) > COPY_STALE).map(|(id, c)| (*id, c.pos)).collect();
        out.sort_unstable_by_key(|(id, _)| *id);
        for (id, pos) in &out {
            self.by.remove(id);
            self.embers.push((*pos, now));
        }
        out
    }

    /// Whether a fire at `pos` is a copy's (or its spread, or its embers).
    fn near_copy(&self, pos: [f32; 3], now: Instant) -> bool {
        self.by.values().any(|c| dist3(c.pos, pos) <= COPY_NEAR_M)
            || self.embers.iter().any(|(p, at)| now.saturating_duration_since(*at) <= COPY_EMBERS && dist3(*p, pos) <= COPY_NEAR_M)
    }

    /// All of them, taken out: to put out.
    fn drain(&mut self) -> Vec<(u16, [f32; 3])> {
        self.embers.clear();
        let mut out: Vec<(u16, [f32; 3])> = self.by.drain().map(|(id, c)| (id, c.pos)).collect();
        out.sort_unstable_by_key(|(id, _)| *id);
        out
    }

    fn len(&self) -> usize {
        self.by.len()
    }
}

/// Fires this mod started, each looked for once [`CHECK_AFTER`] later: a
/// native that never makes one is switched off.
#[derive(Default)]
struct Checks {
    pending: Vec<([f32; 3], Instant)>,
    found: u32,
    missing: u32,
}

impl Checks {
    fn started(&mut self, pos: [f32; 3], now: Instant) {
        if self.pending.len() < 64 {
            self.pending.push((pos, now));
        }
    }

    /// The places due a look.
    fn due(&mut self, now: Instant) -> Vec<[f32; 3]> {
        let (due, wait): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|(_, at)| now.saturating_duration_since(*at) >= CHECK_AFTER);
        self.pending = wait;
        due.into_iter().map(|(p, _)| p).collect()
    }

    /// One looked for: whether the starter makes nothing, by now.
    fn result(&mut self, burning: bool) -> bool {
        if burning {
            self.found += 1;
        } else {
            self.missing += 1;
        }
        self.found == 0 && self.missing >= NEVER_STARTED
    }
}

#[derive(Default)]
struct Counts {
    listings: u64,
    rounds: u64,
    fires_sent: u64,
    projectiles_seen: u64,
    copies_started: u64,
    copies_out: u64,
    projectiles_heard: u64,
    asked: u64,
    made: u64,
    refused: u64,
    made_out: u64,
}

#[derive(Default)]
pub struct Hazards {
    /// This player's switch (kept as `objects_hazards`); off by default.
    pub on: bool,
    fires_broken: Option<String>,
    starter_broken: Option<String>,
    proj_broken: Option<String>,
    firsts: u32,
    counts: Counts,
    last: Option<Instant>,
    nonsense: u32,
    none_found: u32,
    checks: Checks,
    // The host.
    tracker: Tracker,
    round: u32,
    proj_since: Option<Instant>,
    /// Fires started for the guest, to put out after [`MADE_FOR`].
    made: Vec<([f32; 3], Instant)>,
    // The guest.
    copies: FireCopies,
    last_round: Option<Instant>,
    own: Tracker,
    asked_at: BoomBook,
    /// Host projectiles heard, by number, when.
    heard_proj: HashMap<u16, Instant>,
}

impl Hazards {
    fn first(&mut self, bit: u32, name: &str, what: impl FnOnce() -> String) {
        if self.firsts & (1 << bit) == 0 {
            self.firsts |= 1 << bit;
            dlog!(Info, "objects", "{name} first answer: {} (not yet confirmed in this build)", what());
        }
    }

    fn fires(&self) -> bool {
        self.on && self.fires_broken.is_none()
    }

    fn starter(&self) -> bool {
        self.on && self.starter_broken.is_none()
    }

    fn projectiles(&self) -> bool {
        self.on && self.proj_broken.is_none()
    }

    fn break_fires(&mut self, why: String) {
        dlog!(Warn, "objects", "fires are not listed for the rest of this game run: {why}");
        self.fires_broken = Some(why);
        self.tracker.list.retain(|s| s.kind != hazard::FIRE);
        self.own.clear();
    }

    fn break_starter(&mut self, m: &Mod, why: String) {
        dlog!(Warn, "objects", "fires are not started for the rest of this game run: {why}");
        self.starter_broken = Some(why);
        self.forget_guest(m, "fires are not started");
    }

    fn break_projectiles(&mut self, why: String) {
        dlog!(Warn, "objects", "projectiles are not listed for the rest of this game run: {why}");
        self.proj_broken = Some(why);
        self.tracker.list.retain(|s| s.kind != hazard::PROJECTILE);
    }

    // ---- Natives.

    /// How many fires burn within `r` of `at`; None (and counted as
    /// nonsense) for an impossible answer.
    fn count(&mut self, m: &Mod, at: [f32; 3], r: f32) -> Option<i32> {
        let n = nat!(m, GET_NUMBER_OF_FIRES_IN_RANGE, &Args::new().vector(v3(at)).float(r)).map(|r| r.int());
        self.first(COUNT, "GET_NUMBER_OF_FIRES_IN_RANGE", || format!("{n:?} within {r} m"));
        let Some(n) = n else {
            self.break_fires("GET_NUMBER_OF_FIRES_IN_RANGE could not be called".into());
            return None;
        };
        if !(0..=10_000).contains(&n) {
            self.nonsense += 1;
            dlog!(Debug, "objects", "GET_NUMBER_OF_FIRES_IN_RANGE gave {n}");
            if self.nonsense >= NONSENSE {
                self.break_fires(format!("GET_NUMBER_OF_FIRES_IN_RANGE gave impossible counts {NONSENSE} times"));
            }
            return None;
        }
        Some(n)
    }

    /// The nearest fire to `at`.
    fn closest(&mut self, m: &Mod, at: [f32; 3]) -> Option<[f32; 3]> {
        // Room for a padded vector and more, in case it writes 24 bytes.
        let mut out = [Vector3::default(); 2];
        let r = nat!(m, GET_CLOSEST_FIRE_POS, &Args::new().ptr(out.as_mut_ptr()).vector(v3(at))).map(|r| r.bool());
        let p = arr(out[0]);
        self.first(CLOSEST, "GET_CLOSEST_FIRE_POS", || format!("{r:?} at {}", crate::debug::a3(p)));
        let real = p.iter().all(|c| c.is_finite() && c.abs() < 100_000.0) && p != [0.0; 3];
        (r == Some(true) && real).then_some(round2(p))
    }

    /// The fires round each of `anchors`, merged.
    fn list_fires(&mut self, m: &Mod, anchors: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = Vec::new();
        let mut counted = 0;
        for a in anchors {
            let Some(n) = self.count(m, *a, FIRE_RADIUS) else { return Vec::new() };
            if n == 0 {
                continue;
            }
            counted += n;
            let mut here = 0;
            for q in probe_points(*a) {
                if let Some(p) = self.closest(m, q)
                    && dist3(p, *a) <= FIRE_RADIUS
                    && merge(&mut out, p)
                {
                    here += 1;
                }
                if here >= n || out.len() >= MAX_HAZARDS {
                    break;
                }
            }
        }
        if counted > 0 && out.is_empty() {
            self.none_found += 1;
            if self.none_found >= NONE_FOUND {
                self.break_fires(format!("GET_CLOSEST_FIRE_POS found none of the fires counted {NONE_FOUND} listings in a row"));
                return Vec::new();
            }
        } else if !out.is_empty() {
            self.none_found = 0;
        }
        self.counts.listings += 1;
        out
    }

    /// A fire's size: the fires in its patch.
    fn size(&mut self, m: &Mod, at: [f32; 3]) -> f32 {
        self.count(m, at, FIRE_PATCH_M).map_or(1.0, |n| (n.max(1) as f32).min(FIRE_MAX_SCALE))
    }

    /// Whether a projectile flies in the box `centre` ± `half` across.
    fn proj_in(&mut self, m: &Mod, centre: [f32; 3], half: f32) -> Option<bool> {
        let lo = Vector3::new(centre[0] - half, centre[1] - half, centre[2] - PROJ_HEIGHT);
        let hi = Vector3::new(centre[0] + half, centre[1] + half, centre[2] + PROJ_HEIGHT);
        let r = nat!(m, IS_PROJECTILE_IN_AREA, &Args::new().vector(lo).vector(hi).bool(false)).map(|r| r.bool());
        self.first(PROJ, "IS_PROJECTILE_IN_AREA", || format!("{r:?} ({PROJ_RADIUS} m round a player)"));
        r
    }

    /// One projectile round each of `anchors`, found to a few metres.
    fn list_projectiles(&mut self, m: &Mod, anchors: &[[f32; 3]], now: Instant) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = Vec::new();
        for a in anchors {
            match self.proj_in(m, *a, PROJ_RADIUS) {
                None => {
                    self.break_projectiles("IS_PROJECTILE_IN_AREA could not be called".into());
                    return Vec::new();
                }
                Some(false) => continue,
                Some(true) => {}
            }
            let at = locate(|c, r| self.proj_in(m, c, r) == Some(true), *a, PROJ_RADIUS, PROJ_FINE);
            if !out.iter().any(|p| dist3(*p, at) <= PROJ_FINE * 2.0) {
                out.push(round2(at));
            }
        }
        if out.is_empty() {
            self.proj_since = None;
        } else if now.saturating_duration_since(*self.proj_since.get_or_insert(now)) > PROJ_ALWAYS {
            self.break_projectiles(format!("IS_PROJECTILE_IN_AREA said yes at every look for {} s", PROJ_ALWAYS.as_secs()));
            return Vec::new();
        }
        out
    }

    /// Starts a fire at `pos` (`START_SCRIPT_FIRE`, shape guessed).
    fn start(&mut self, m: &Mod, pos: [f32; 3], scale: f32, now: Instant) -> bool {
        if !self.starter() {
            return false;
        }
        let size = if scale > 0.0 { scale.min(FIRE_MAX_SCALE) } else { START_SIZE };
        // An empty sound set name, not a null pointer.
        let r = nat!(m, START_SCRIPT_FIRE, &Args::new().vector(v3(pos)).float(size).str("").float(START_STRENGTH).int(0));
        self.first(START, "START_SCRIPT_FIRE", || format!("{:x?} (size {size})", r.map(|r| r.0[0])));
        if r.is_none() {
            self.break_starter(m, "START_SCRIPT_FIRE could not be called".into());
            return false;
        }
        self.checks.started(pos, now);
        true
    }

    /// Puts out the fires round `pos`.
    fn put_out(&mut self, m: &Mod, pos: [f32; 3]) {
        let r = nat!(m, STOP_FIRE_IN_RANGE, &Args::new().vector(v3(pos)).float(STOP_M));
        self.first(STOP, "STOP_FIRE_IN_RANGE", || if r.is_some() { "called".into() } else { "could not be called".into() });
    }

    /// Looks for the fires started a moment ago.
    fn check_started(&mut self, m: &Mod, now: Instant) {
        for pos in self.checks.due(now) {
            let Some(n) = self.count(m, pos, FIRE_PATCH_M) else { continue };
            dlog!(Debug, "objects", "a fire started at {}: {n} burning there a moment later", crate::debug::a3(pos));
            if self.checks.result(n > 0) {
                self.break_starter(m, format!("START_SCRIPT_FIRE made no fire {NEVER_STARTED} times"));
                return;
            }
        }
    }

    // ---- The host.

    pub fn host_step(&mut self, m: &Mod, f: &Frame, anchors: &[Vector3], now: Instant) {
        // Fires started for the guest burn out by the clock.
        let (old, keep): (Vec<_>, Vec<_>) = self.made.drain(..).partition(|(_, at)| now.saturating_duration_since(*at) >= MADE_FOR);
        self.made = keep;
        for (pos, _) in old {
            self.put_out(m, pos);
            self.counts.made_out += 1;
            dlog!(Debug, "objects", "the fire started for the guest at {} is put out ({} s)", crate::debug::a3(pos), MADE_FOR.as_secs());
        }
        if !self.on || self.last.is_some_and(|t| now.saturating_duration_since(t) < EVERY) {
            return;
        }
        self.last = Some(now);
        if self.starter() {
            self.check_started(m, now);
        }
        let anchors: Vec<[f32; 3]> = anchors.iter().map(|a| arr(*a)).collect();
        let mut found: Vec<(u8, [f32; 3], f32)> = Vec::new();
        if self.fires() {
            for p in self.list_fires(m, &anchors) {
                let s = self.size(m, p);
                found.push((hazard::FIRE, p, s));
            }
        }
        if self.projectiles() {
            found.extend(self.list_projectiles(m, &anchors, now).into_iter().map(|p| (hazard::PROJECTILE, p, 1.0)));
        }
        for id in self.tracker.update(&found, now) {
            if let Some(s) = self.tracker.get(id) {
                let what = if s.kind == hazard::FIRE { "a fire" } else { "a projectile" };
                dlog!(Debug, "objects", "{what} at {} (size {}): number {id}", crate::debug::a3(s.pos), s.scale);
                if s.kind == hazard::PROJECTILE {
                    self.counts.projectiles_seen += 1;
                }
            }
        }
        let list = self.tracker.hazards();
        self.round = self.round.wrapping_add(1);
        f.session.send_hazards(self.round, &list);
        self.counts.rounds += 1;
        self.counts.fires_sent += list.iter().filter(|h| h.kind == hazard::FIRE).count() as u64;
    }

    /// The guest's game started a fire: started here for real, where none
    /// burns already.
    pub fn asked(&mut self, m: &Mod, h: &Hazard) {
        if h.kind != hazard::FIRE {
            return;
        }
        if !self.starter() {
            self.counts.refused += 1;
            dlog!(Info, "objects", "the guest asked for a fire at {}, but fires are off here", crate::debug::a3(h.pos));
            return;
        }
        if self.count(m, h.pos, BURNING_M).is_some_and(|n| n > 0) {
            self.counts.refused += 1;
            dlog!(Info, "objects", "the guest's fire at {}: one burns here already", crate::debug::a3(h.pos));
            return;
        }
        let now = Instant::now();
        if self.start(m, h.pos, h.scale, now) {
            self.counts.made += 1;
            self.made.push((h.pos, now));
            dlog!(Info, "objects", "the guest's fire (their {}) at {}: started here for real", h.id, crate::debug::a3(h.pos));
        }
    }

    pub fn forget_host(&mut self) {
        self.tracker.clear();
        self.proj_since = None;
    }

    // ---- The guest.

    pub fn guest_step(&mut self, m: &Mod, f: &Frame, me: Option<Vector3>, now: Instant) {
        let rounds = f.session.take_hazards();
        if !self.on {
            self.forget_guest(m, "switched off");
            return;
        }
        if !rounds.is_empty() {
            self.last_round = Some(now);
        }
        for (_, list) in rounds {
            for h in list {
                if h.kind == hazard::PROJECTILE {
                    if self.heard_proj.insert(h.id, now).is_none() {
                        self.counts.projectiles_heard += 1;
                        dlog!(Debug, "objects", "the host's projectile {} at {} flying {}: not drawn here (its explosion comes as a Boom)", h.id, crate::debug::a3(h.pos), crate::debug::a3(h.vel));
                    }
                    continue;
                }
                if !self.starter() {
                    continue;
                }
                match self.copies.hear(&h, now) {
                    Heard::Same => {}
                    Heard::New => {
                        if self.start(m, h.pos, h.scale, now) {
                            self.counts.copies_started += 1;
                            dlog!(Debug, "objects", "the host's fire {} at {} (size {}): copied here", h.id, crate::debug::a3(h.pos), h.scale);
                        }
                    }
                    Heard::Moved(old) => {
                        self.put_out(m, old);
                        if self.start(m, h.pos, h.scale, now) {
                            self.counts.copies_started += 1;
                        }
                    }
                }
            }
        }
        self.heard_proj.retain(|_, at| now.saturating_duration_since(*at) < COPY_EMBERS);
        let host_quiet = self.last_round.is_none_or(|t| now.saturating_duration_since(t) > HOST_QUIET);
        for (id, pos) in self.copies.stale(now, host_quiet) {
            self.put_out(m, pos);
            self.counts.copies_out += 1;
            dlog!(Debug, "objects", "the host's fire {id} at {} went out there: put out here", crate::debug::a3(pos));
        }
        // This player's own fires.
        let Some(me) = me else { return };
        if self.last.is_some_and(|t| now.saturating_duration_since(t) < EVERY) {
            return;
        }
        self.last = Some(now);
        if self.starter() {
            self.check_started(m, now);
        }
        if !self.fires() {
            return;
        }
        let listed = self.list_fires(m, &[arr(me)]);
        let mine: Vec<(u8, [f32; 3], f32)> = listed.into_iter().filter(|p| !self.copies.near_copy(*p, now)).map(|p| (hazard::FIRE, p, 0.0)).collect();
        for id in self.own.update(&mine, now) {
            let Some(pos) = self.own.get(id).map(|s| s.pos) else { continue };
            if self.asked_at.near(pos, COPY_NEAR_M, now) {
                continue;
            }
            let scale = self.size(m, pos);
            self.asked_at.note(pos, now, ASK_AGAIN);
            let sent = f.session.send_hazard_ask(&Hazard { id, kind: hazard::FIRE, pos, vel: [0.0; 3], scale, weapon: 0 });
            self.counts.asked += u64::from(sent);
            dlog!(Info, "objects", "this player's own fire at {} (size {scale}){}", crate::debug::a3(pos), if sent { ": asked the host to start it" } else { " [not sent]" });
        }
    }

    /// Puts out every copy (the session ended, hosting now, or switched
    /// off).
    pub fn forget_guest(&mut self, m: &Mod, why: &str) {
        let all = self.copies.drain();
        if !all.is_empty() {
            for (_, pos) in &all {
                self.put_out(m, *pos);
            }
            self.counts.copies_out += all.len() as u64;
            dlog!(Info, "objects", "put out {} copies of the host's fires: {why}", all.len());
        }
        self.own.clear();
        self.heard_proj.clear();
        self.last_round = None;
    }

    pub fn reset(&mut self, m: &Mod) {
        self.forget_guest(m, "the session ended");
        self.forget_host();
        for (pos, _) in std::mem::take(&mut self.made) {
            self.put_out(m, pos);
        }
        self.asked_at = BoomBook::default();
        self.checks.pending.clear();
        self.last = None;
    }

    pub fn menu(&mut self, ui: &mut Ui) {
        if ui.toggle("Share fires and projectiles (experimental)", &mut self.on) {
            dlog!(Info, "objects", "fires and projectiles switched {} from the menu", if self.on { "on" } else { "off" });
        }
    }

    pub fn describe(&self) -> String {
        let c = &self.counts;
        let state = match (&self.fires_broken, &self.starter_broken, &self.proj_broken) {
            _ if !self.on => "off".to_owned(),
            (None, None, None) => "on".to_owned(),
            (a, b, p) => format!("on, but off for this game run: {}", [a, b, p].into_iter().flatten().cloned().collect::<Vec<_>>().join("; ")),
        };
        format!(
            "fires and projectiles {state}: host {} listings, {} rounds, {} fires sent, {} projectiles seen, guest's fires started {} (refused {}, put out {}); guest {} copies now, started {}, put out {}, projectiles heard {}, own fires asked {}",
            c.listings,
            c.rounds,
            c.fires_sent,
            c.projectiles_seen,
            c.made,
            c.refused,
            c.made_out,
            self.copies.len(),
            c.copies_started,
            c.copies_out,
            c.projectiles_heard,
            c.asked,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn later(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn a_fire_keeps_its_number_while_it_burns() {
        let mut t = Tracker::default();
        let now = Instant::now();
        let new = t.update(&[(hazard::FIRE, [0.0, 0.0, 0.0], 1.0), (hazard::FIRE, [20.0, 0.0, 0.0], 2.0)], now);
        assert_eq!(new.len(), 2);
        assert!(!new.contains(&0));
        let (a, b) = (new[0], new[1]);
        // A little off (the listing is good to a few metres), and b missed once.
        assert!(t.update(&[(hazard::FIRE, [1.0, 1.0, 0.0], 3.0)], later(now, 250)).is_empty());
        assert_eq!(t.get(a).map(|s| s.scale), Some(3.0));
        assert!(t.get(b).is_some(), "missed once: still burning");
        assert!(t.update(&[(hazard::FIRE, [1.0, 1.0, 0.0], 3.0), (hazard::FIRE, [20.5, 0.0, 0.0], 2.0)], later(now, 500)).is_empty(), "b found again");
        assert_eq!(t.hazards().iter().map(|h| h.id).collect::<Vec<_>>(), vec![a, b]);
        // b goes out.
        let at = later(now, 500) + FIRE_FORGET + Duration::from_millis(1);
        assert!(t.update(&[(hazard::FIRE, [0.5, 0.0, 0.0], 3.0)], at).is_empty());
        assert!(t.get(b).is_none());
        // A new fire there gets a new number, not b's at once.
        let c = t.update(&[(hazard::FIRE, [0.5, 0.0, 0.0], 3.0), (hazard::FIRE, [20.0, 0.0, 0.0], 1.0)], at);
        assert_eq!(c.len(), 1);
        assert_ne!(c[0], a);
        assert_ne!(c[0], b);
    }

    #[test]
    fn two_fires_close_by_keep_their_own_numbers() {
        let mut t = Tracker::default();
        let now = Instant::now();
        let ids = t.update(&[(hazard::FIRE, [0.0, 0.0, 0.0], 1.0), (hazard::FIRE, [2.5, 0.0, 0.0], 1.0)], now);
        // Both found again, listed the other way round: nearest pairs win.
        assert!(t.update(&[(hazard::FIRE, [2.6, 0.0, 0.0], 1.0), (hazard::FIRE, [0.1, 0.0, 0.0], 1.0)], later(now, 250)).is_empty());
        assert_eq!(t.get(ids[0]).map(|s| s.pos), Some([0.1, 0.0, 0.0]));
        assert_eq!(t.get(ids[1]).map(|s| s.pos), Some([2.6, 0.0, 0.0]));
    }

    #[test]
    fn a_projectile_is_followed_and_its_speed_worked_out() {
        let mut t = Tracker::default();
        let now = Instant::now();
        let id = t.update(&[(hazard::PROJECTILE, [0.0, 0.0, 10.0], 1.0)], now)[0];
        assert!(t.update(&[(hazard::PROJECTILE, [10.0, 0.0, 9.0], 1.0)], later(now, 500)).is_empty(), "the same one, further on");
        assert_eq!(t.get(id).map(|s| s.vel), Some([20.0, 0.0, -2.0]));
        // A fire where it was is not it.
        assert_eq!(t.update(&[(hazard::FIRE, [10.0, 0.0, 9.0], 1.0), (hazard::PROJECTILE, [20.0, 0.0, 8.0], 1.0)], later(now, 1000)).len(), 1);
        let h = t.hazards();
        assert_eq!(h[0].kind, hazard::PROJECTILE, "projectiles first");
        assert!(h.iter().all(Hazard::is_sane), "{h:?}");
        // Gone quickly.
        t.update(&[], later(now, 1000) + PROJ_FORGET + Duration::from_millis(1));
        assert!(t.get(id).is_none());
    }

    #[test]
    fn numbers_skip_zero_and_those_in_use() {
        let mut t = Tracker { last: u16::MAX - 1, list: Vec::new() };
        let now = Instant::now();
        let a = t.update(&[(hazard::FIRE, [0.0; 3], 1.0)], now)[0];
        assert_eq!(a, u16::MAX);
        t.last = a - 1;
        let ids = t.update(&[(hazard::FIRE, [0.0; 3], 1.0), (hazard::FIRE, [100.0, 0.0, 0.0], 1.0), (hazard::FIRE, [200.0, 0.0, 0.0], 1.0)], now);
        assert_eq!(ids.len(), 2);
        assert!(!ids.contains(&0) && !ids.contains(&a), "{ids:?} vs {a}");
    }

    #[test]
    fn a_round_is_capped() {
        let mut t = Tracker::default();
        let found: Vec<(u8, [f32; 3], f32)> = (0..MAX_HAZARDS + 10).map(|i| (hazard::FIRE, [i as f32 * 10.0, 0.0, 0.0], 1.0)).collect();
        t.update(&found, Instant::now());
        assert_eq!(t.hazards().len(), MAX_HAZARDS);
    }

    #[test]
    fn listings_from_several_points_merge() {
        let mut out = Vec::new();
        assert!(merge(&mut out, [0.0, 0.0, 0.0]));
        assert!(!merge(&mut out, [2.0, 1.0, 0.0]), "the same fire, asked from elsewhere");
        assert!(merge(&mut out, [10.0, 0.0, 0.0]));
        assert_eq!(out.len(), 2);
        let pts = probe_points([5.0, 5.0, 1.0]);
        assert_eq!(pts.len(), 1 + 8 * FIRE_RINGS.len());
        assert!(pts.iter().all(|p| dist3(*p, [5.0, 5.0, 1.0]) <= FIRE_RADIUS));
    }

    fn fire(id: u16, pos: [f32; 3]) -> Hazard {
        Hazard { id, kind: hazard::FIRE, pos, scale: 1.0, ..Hazard::default() }
    }

    #[test]
    fn a_copy_is_put_out_when_the_host_stops_sending_it() {
        let mut c = FireCopies::default();
        let now = Instant::now();
        assert_eq!(c.hear(&fire(1, [0.0; 3]), now), Heard::New);
        assert_eq!(c.hear(&fire(2, [50.0, 0.0, 0.0]), now), Heard::New);
        assert_eq!(c.hear(&fire(1, [1.0, 0.0, 0.0]), later(now, 250)), Heard::Same);
        assert!(c.stale(later(now, 1500), false).is_empty(), "not yet");
        // Fire 1 keeps coming; fire 2 stops.
        let at = now + COPY_STALE + Duration::from_millis(10);
        assert_eq!(c.hear(&fire(1, [1.0, 0.0, 0.0]), at), Heard::Same);
        assert_eq!(c.stale(at, false), vec![(2, [50.0, 0.0, 0.0])]);
        assert_eq!(c.len(), 1);
        // While the host is quiet nothing goes out.
        let much_later = at + Duration::from_secs(10);
        assert!(c.stale(much_later, true).is_empty());
        assert_eq!(c.len(), 1);
        assert_eq!(c.stale(much_later, false), vec![(1, [0.0, 0.0, 0.0])]);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn a_number_that_moved_is_copied_again() {
        let mut c = FireCopies::default();
        let now = Instant::now();
        c.hear(&fire(3, [0.0; 3]), now);
        assert_eq!(c.hear(&fire(3, [30.0, 0.0, 0.0]), now), Heard::Moved([0.0; 3]));
        assert_eq!(c.drain(), vec![(3, [30.0, 0.0, 0.0])]);
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn the_guests_own_fires_leave_out_the_copies_and_their_embers() {
        let mut c = FireCopies::default();
        let now = Instant::now();
        c.hear(&fire(1, [0.0; 3]), now);
        assert!(c.near_copy([5.0, 0.0, 0.0], now), "the copy's spread");
        assert!(!c.near_copy([20.0, 0.0, 0.0], now), "a fire of this player's own");
        let out = now + COPY_STALE + Duration::from_millis(10);
        assert_eq!(c.stale(out, false).len(), 1);
        assert!(c.near_copy([1.0, 0.0, 0.0], out + Duration::from_secs(2)), "embers");
        let cold = out + COPY_EMBERS + Duration::from_millis(10);
        c.stale(cold, false);
        assert!(!c.near_copy([1.0, 0.0, 0.0], cold), "out long ago: a new fire");
    }

    #[test]
    fn the_guest_asks_once_per_place() {
        let mut asked = BoomBook::default();
        let now = Instant::now();
        assert!(!asked.near([0.0; 3], COPY_NEAR_M, now));
        asked.note([0.0; 3], now, ASK_AGAIN);
        assert!(asked.near([4.0, 0.0, 0.0], COPY_NEAR_M, now + Duration::from_secs(20)), "the same fire seen again");
        assert!(!asked.near([4.0, 0.0, 0.0], COPY_NEAR_M, now + ASK_AGAIN + Duration::from_millis(1)));
    }

    #[test]
    fn a_starter_that_never_makes_a_fire_is_switched_off() {
        let mut k = Checks::default();
        let now = Instant::now();
        k.started([0.0; 3], now);
        assert!(k.due(later(now, 500)).is_empty());
        assert_eq!(k.due(now + CHECK_AFTER).len(), 1);
        assert!(k.pending.is_empty());
        for i in 1..NEVER_STARTED {
            assert!(!k.result(false), "{i}");
        }
        assert!(k.result(false));
        let mut ok = Checks::default();
        assert!(!ok.result(true));
        for _ in 0..NEVER_STARTED * 2 {
            assert!(!ok.result(false), "it made one once: kept");
        }
    }

    #[test]
    fn off_by_default() {
        let h = Hazards::default();
        assert!(!h.on && !h.fires() && !h.starter() && !h.projectiles());
        assert!(h.describe().starts_with("fires and projectiles off"));
    }
}
