//! The guest follows the host's story: both games list the script threads
//! they run every 2 s, the host sends its list, and the guest compares.
//!
//! A script the host starts that the guest's game does not run is usually a
//! mission: the guest is told once, to stay close or follow the host's save.
//! A script the guest's game starts that the host's does not run may be the
//! guest starting a mission of their own: they are warned. What both ran at
//! the first comparison, or have both run since, is never news, and nor is
//! a difference that lasts under 3 s (scripts flicker).
//!
//! The listing (`SCRIPT_THREAD_ITERATOR_RESET`,
//! `SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID`, `_GET_HASH_OF_THREAD`) is not
//! confirmed in this build: the first answers are logged, and after three
//! listings in a row that make no sense it is not called again.
//!
//! Larp only: strict mode (`mod coop follow strict on`) refuses, on the
//! guest, a script start the host is not running, that was not running at
//! the start, and that the player has not allowed. Under ViceHook (VODKA)
//! the game cannot refuse a script start, so strict mode is not offered.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use larp_mod_api::natives as n;
use larp_mod_api::{Args, Guid, Mod, Result4};

use crate::debug::dlog;
use crate::feature::{Feature, Frame};
use crate::missions::{self, Kind};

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
    (
        "SCRIPT_THREAD_ITERATOR_RESET",
        n::SCRIPT_THREAD_ITERATOR_RESET,
    ),
    (
        "SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID",
        n::SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID,
    ),
    ("_GET_HASH_OF_THREAD", n::_GET_HASH_OF_THREAD),
];

/// How often each game lists its scripts (and the host sends its list).
const LIST_EVERY: Duration = Duration::from_secs(2);
/// The most threads one listing walks before it counts as never ending.
const MAX_THREADS: usize = 512;
/// A difference must last this long to be news.
const STEADY_FOR: Duration = Duration::from_secs(3);
/// The host's list is not compared with once it is this old.
const HOST_STALE: Duration = Duration::from_secs(10);
/// Listings in a row that make no sense before listing stops.
const BAD_LISTINGS: u8 = 3;
/// Refusals kept for the log between two steps.
const MAX_REFUSED: usize = 256;

/// Walks the thread iterator: `next` gives the next thread id (0 at the
/// end), `hash_of` a thread's script hash. The hashes sorted and without
/// repeats, or why the listing makes no sense.
fn collect(
    mut next: impl FnMut() -> Option<i32>,
    mut hash_of: impl FnMut(i32) -> Option<u32>,
) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    for ids in 0..MAX_THREADS {
        let id = next().ok_or("SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID could not be called")?;
        if id == 0 {
            if ids == 0 {
                return Err("the thread iterator listed no threads".into());
            }
            if out.is_empty() {
                return Err(format!("all {ids} threads have script hash 0"));
            }
            out.sort_unstable();
            out.dedup();
            return Ok(out);
        }
        let h = hash_of(id).ok_or("_GET_HASH_OF_THREAD could not be called")?;
        if h != 0 {
            out.push(h);
        }
    }
    Err(format!(
        "the thread iterator did not end in {MAX_THREADS} steps"
    ))
}

/// This game's script hashes now.
fn list_threads(m: &Mod) -> Result<Vec<u32>, String> {
    nat!(m, SCRIPT_THREAD_ITERATOR_RESET, &Args::new())
        .ok_or("SCRIPT_THREAD_ITERATOR_RESET could not be called")?;
    collect(
        || nat!(m, SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID, &Args::new()).map(|r| r.int()),
        // An `Any`: the hash is its low 32 bits.
        |id| nat!(m, _GET_HASH_OF_THREAD, &Args::new().int(id)).map(|r| r.uint()),
    )
}

/// Lists this game's scripts every [`LIST_EVERY`], and stops for good when
/// the listing keeps making no sense.
#[derive(Default)]
struct Lister {
    last: Option<Instant>,
    /// The first listing has been logged.
    told: bool,
    /// Listings in a row that made no sense.
    bad: u8,
    /// Why listing stopped, once it has.
    off: Option<String>,
    /// Listings that worked.
    good: u32,
}

impl Lister {
    /// A new listing, when one is due and the listing still works.
    fn list(&mut self, m: &Mod, now: Instant) -> Option<Vec<u32>> {
        if self.off.is_some()
            || self
                .last
                .is_some_and(|t| now.duration_since(t) < LIST_EVERY)
        {
            return None;
        }
        self.last = Some(now);
        match list_threads(m) {
            Ok(list) => {
                if !self.told {
                    self.told = true;
                    let first: Vec<String> =
                        list.iter().take(8).map(|h| format!("{h:#010x}")).collect();
                    dlog!(
                        Info,
                        "follow",
                        "script thread listing works: {} scripts ({} ...) (not yet confirmed in this build)",
                        list.len(),
                        first.join(", ")
                    );
                }
                self.bad = 0;
                self.good += 1;
                Some(list)
            }
            Err(why) => {
                self.bad += 1;
                dlog!(
                    Warn,
                    "follow",
                    "script thread listing made no sense ({}/{BAD_LISTINGS}): {why}",
                    self.bad
                );
                if self.bad >= BAD_LISTINGS {
                    dlog!(
                        Warn,
                        "follow",
                        "no longer listing scripts: following the host's story is off for this game session"
                    );
                    self.off = Some(why);
                }
                None
            }
        }
    }
}

/// A difference worth telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum News {
    /// The host started a script this game does not run.
    HostStarted(u32),
    /// This game started a script the host does not run.
    GuestStarted(u32),
}

/// One side's new differences: since when each has been seen, and which
/// were told (once per appearance).
#[derive(Default)]
struct Side {
    since: HashMap<u32, Instant>,
    told: BTreeSet<u32>,
}

impl Side {
    /// Takes the differences now; the ones steady for [`STEADY_FOR`] and not
    /// yet told.
    fn update(&mut self, now_diff: &BTreeSet<u32>, now: Instant) -> Vec<u32> {
        self.since.retain(|h, _| now_diff.contains(h));
        self.told.retain(|h| now_diff.contains(h));
        let mut out = Vec::new();
        for &h in now_diff {
            let at = *self.since.entry(h).or_insert(now);
            if now.saturating_duration_since(at) >= STEADY_FOR && self.told.insert(h) {
                out.push(h);
            }
        }
        out
    }
}

/// The comparison of the host's scripts with the guest's.
#[derive(Default)]
struct Tracker {
    /// Learned at the first comparison.
    learned: bool,
    /// What each side ran at the first comparison.
    host_base: BTreeSet<u32>,
    guest_base: BTreeSet<u32>,
    /// Scripts both sides have run at some comparison: never news.
    common: BTreeSet<u32>,
    /// The last lists compared.
    host: BTreeSet<u32>,
    guest: BTreeSet<u32>,
    host_side: Side,
    guest_side: Side,
}

impl Tracker {
    /// Compares the latest lists; what is news now.
    fn compare(&mut self, host: &[u32], guest: &[u32], now: Instant) -> Vec<News> {
        self.host = host.iter().copied().collect();
        self.guest = guest.iter().copied().collect();
        self.common
            .extend(self.host.intersection(&self.guest).copied());
        if !self.learned {
            self.learned = true;
            self.host_base = self.host.clone();
            self.guest_base = self.guest.clone();
            return Vec::new();
        }
        let (host_new, guest_new) = (self.new_host_only(), self.new_guest_only());
        let mut out: Vec<News> = self
            .host_side
            .update(&host_new, now)
            .into_iter()
            .map(News::HostStarted)
            .collect();
        out.extend(
            self.guest_side
                .update(&guest_new, now)
                .into_iter()
                .map(News::GuestStarted),
        );
        out
    }

    /// Scripts only the host runs, started since the first comparison.
    fn new_host_only(&self) -> BTreeSet<u32> {
        self.host
            .difference(&self.guest)
            .filter(|h| !self.common.contains(h) && !self.host_base.contains(h))
            .copied()
            .collect()
    }

    /// Scripts only the guest runs, started since the first comparison.
    fn new_guest_only(&self) -> BTreeSet<u32> {
        self.guest
            .difference(&self.host)
            .filter(|h| !self.common.contains(h) && !self.guest_base.contains(h))
            .copied()
            .collect()
    }

    /// Scripts that are never refused in strict mode: the guest's at the
    /// start, and what both have run.
    fn known(&self) -> BTreeSet<u32> {
        self.guest_base.union(&self.common).copied().collect()
    }
}

/// What strict mode decides with, shared with the script-start filter
/// (which runs inside the game's script update, so calls no natives).
struct Strict {
    on: bool,
    /// The host's latest list, while there is a fresh one (guest only).
    host: Option<BTreeSet<u32>>,
    known: BTreeSet<u32>,
    allowed: BTreeSet<u32>,
    /// Refused since the last step, for the log.
    refused: Vec<u32>,
    refusals: u32,
}

static STRICT: Mutex<Strict> = Mutex::new(Strict {
    on: false,
    host: None,
    known: BTreeSet::new(),
    allowed: BTreeSet::new(),
    refused: Vec::new(),
    refusals: 0,
});
/// The filter is registered with the game (once: it stays until unload).
static REGISTERED: AtomicBool = AtomicBool::new(false);

fn strict() -> MutexGuard<'static, Strict> {
    STRICT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether strict mode lets script `hash` start. Everything starts while it
/// is off or there is no fresh host list (hosting, not connected, the
/// host's listing broken).
fn may_start(
    hash: u32,
    on: bool,
    host: Option<&BTreeSet<u32>>,
    known: &BTreeSet<u32>,
    allowed: &BTreeSet<u32>,
) -> bool {
    let Some(host) = host.filter(|_| on) else {
        return true;
    };
    host.contains(&hash) || known.contains(&hash) || allowed.contains(&hash)
}

/// The script-start filter.
fn filter(hash: u32) -> bool {
    // Never wait in the game's script update: allow when busy.
    let Ok(mut s) = STRICT.try_lock() else {
        return true;
    };
    let ok = may_start(hash, s.on, s.host.as_ref(), &s.known, &s.allowed);
    if !ok {
        s.refusals += 1;
        if s.refused.len() < MAX_REFUSED {
            s.refused.push(hash);
        }
    }
    ok
}

/// A hash typed by the player: hex, with or without `0x`.
fn parse_hash(s: &str) -> Option<u32> {
    let s = s.trim();
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u32::from_str_radix(s, 16).ok()
}

fn hex_list(set: &BTreeSet<u32>) -> String {
    if set.is_empty() {
        "none".into()
    } else {
        set.iter()
            .map(|h| format!("{h:#010x}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Default)]
pub struct Follow {
    lister: Lister,
    tracker: Tracker,
    /// Host: the round last sent.
    round: u32,
    /// Guest: the host's round last seen, and when it changed.
    host_round: Option<u32>,
    host_at: Option<Instant>,
    /// Logged once each: no host list yet, the host's list went stale.
    told_waiting: bool,
    told_stale: bool,
    /// Strict mode asked for: register the filter at the next step.
    want_filter: bool,
    host_started: u32,
    guest_started: u32,
    /// Which scripts are missions (see `missions.rs`), learned from this
    /// game's own listings, connected or not.
    catalog: missions::Catalog,
    /// When a cutscene or fade was last looked for while not connected.
    scene_checked: Option<Instant>,
}

/// How often a cutscene or fade is looked for while not connected.
const SCENE_CHECK_EVERY: Duration = Duration::from_millis(500);

impl Follow {
    /// Feeds this game's listing (and whether a cutscene or fade is on) to
    /// the mission list, and writes it now and then.
    fn learn(&mut self, m: &Mod, scene: bool, mine: Option<&[u32]>, now: Instant) {
        if scene {
            self.catalog.scene(now);
        }
        if let Some(mine) = mine {
            let dir = m.data_dir();
            self.catalog.load(&dir);
            self.catalog.observe(mine, now);
            self.catalog.save(&dir, now, false);
        }
    }

    fn host_step(&mut self, f: &Frame, mine: &[u32]) {
        self.round = self.round.wrapping_add(1);
        f.session.send_scripts(self.round, mine);
        if self.round == 1 {
            dlog!(
                Info,
                "follow",
                "sending this game's {} scripts to the guest every 2 s",
                mine.len()
            );
        }
    }

    fn guest_step(&mut self, m: &Mod, f: &Frame, mine: &[u32], now: Instant) {
        let host = f.session.host_scripts().filter(|(_, l)| !l.is_empty());
        let Some((round, host)) = host else {
            if !self.told_waiting {
                self.told_waiting = true;
                dlog!(
                    Info,
                    "follow",
                    "no script list from the host yet (an older host, or its listing does not work)"
                );
            }
            strict().host = None;
            return;
        };
        if self.host_round != Some(round) {
            self.host_round = Some(round);
            self.host_at = Some(now);
            self.told_stale = false;
        }
        if self
            .host_at
            .is_some_and(|t| now.saturating_duration_since(t) > HOST_STALE)
        {
            if !self.told_stale {
                self.told_stale = true;
                dlog!(
                    Info,
                    "follow",
                    "the host's script list (round {round}) is over {} s old: not comparing",
                    HOST_STALE.as_secs()
                );
            }
            strict().host = None;
            return;
        }
        let first = !self.tracker.learned;
        let news = self.tracker.compare(&host, mine, now);
        if first {
            dlog!(
                Info,
                "follow",
                "baseline: host runs {}, this game {}, both {}; only the host: {}; only this game: {}",
                self.tracker.host_base.len(),
                self.tracker.guest_base.len(),
                self.tracker.common.len(),
                hex_list(
                    &self
                        .tracker
                        .host_base
                        .difference(&self.tracker.guest_base)
                        .copied()
                        .collect()
                ),
                hex_list(
                    &self
                        .tracker
                        .guest_base
                        .difference(&self.tracker.host_base)
                        .copied()
                        .collect()
                ),
            );
        }
        {
            let mut s = strict();
            s.host = Some(self.tracker.host.clone());
            s.known = self.tracker.known();
        }
        let name = f.partner.name.as_str();
        for n in news {
            match n {
                News::HostStarted(h) => {
                    self.host_started += 1;
                    let (kind, label) = (self.catalog.kind(h), self.catalog.label(h));
                    dlog!(
                        Info,
                        "follow",
                        "{name} started script {label}, which this game does not run ({})",
                        kind.word()
                    );
                    match kind {
                        Kind::Ambient => {}
                        Kind::Mission => m.notify(&format!("co-op: {name} started a mission ({label}): stay close / follow {name}'s save"), 8000),
                        Kind::Unknown => m.notify(&format!("co-op: {name} started something you don't have running (script {label}): stay close / follow {name}'s save"), 8000),
                    }
                }
                News::GuestStarted(h) => {
                    self.guest_started += 1;
                    let (kind, label) = (self.catalog.kind(h), self.catalog.label(h));
                    dlog!(
                        Info,
                        "follow",
                        "this game started script {label}, which {name}'s does not run ({})",
                        kind.word()
                    );
                    match kind {
                        Kind::Ambient => {}
                        Kind::Mission => m.notify(&format!("co-op: you started a mission {name} isn't in ({label})"), 8000),
                        Kind::Unknown => m.notify(&format!("co-op: you started something {name} isn't running (script {label})"), 8000),
                    }
                }
            }
        }
    }

    /// Logs the strict-mode refusals since the last step.
    fn log_refusals(&self) {
        let refused = std::mem::take(&mut strict().refused);
        for h in refused {
            dlog!(
                Info,
                "follow",
                "strict: refused the start of script {h:#010x} (not run by the host, not running at the start, not allowed)"
            );
        }
    }

    /// Registers the script-start filter once strict mode is asked for.
    fn register(&mut self, m: &Mod) {
        if !std::mem::take(&mut self.want_filter) || crate::vicehook::active() {
            return;
        }
        if !REGISTERED.swap(true, Ordering::SeqCst) {
            m.on_script_start(filter);
            dlog!(
                Info,
                "follow",
                "strict mode: script-start filter registered"
            );
        }
    }

    fn status(&self) -> String {
        let s = strict();
        let mode = if crate::vicehook::active() {
            "unavailable under ViceHook".to_owned()
        } else {
            format!(
                "{} ({} allowed by hand, {} refused)",
                if s.on { "on" } else { "off" },
                s.allowed.len(),
                s.refusals
            )
        };
        format!(
            "{}; host lists {}, this game {}; new host-only now {}, guest-only now {}; told host-started {}, guest-started {}; strict {mode}; missions: {}",
            match &self.lister.off {
                Some(why) => format!("listing off ({why})"),
                None if self.lister.good == 0 => "listing not yet working".into(),
                None => format!("{} listings", self.lister.good),
            },
            self.tracker.host.len(),
            self.tracker.guest.len(),
            self.tracker.new_host_only().len(),
            self.tracker.new_guest_only().len(),
            self.host_started,
            self.guest_started,
            self.catalog.status(),
        )
    }

    fn list(&self) -> String {
        let t = &self.tracker;
        if !t.learned {
            return "no comparison yet (needs both games' lists while connected as the guest)"
                .into();
        }
        let host_only: BTreeSet<u32> = t.host.difference(&t.guest).copied().collect();
        let guest_only: BTreeSet<u32> = t.guest.difference(&t.host).copied().collect();
        let old = |set: &BTreeSet<u32>, base: &BTreeSet<u32>| -> BTreeSet<u32> {
            set.iter()
                .filter(|h| base.contains(h) || t.common.contains(h))
                .copied()
                .collect()
        };
        format!(
            "host-only, new: {}\nhost-only, since the start: {}\nguest-only, new: {}\nguest-only, since the start: {}",
            hex_list(&t.new_host_only()),
            hex_list(&old(&host_only, &t.host_base)),
            hex_list(&t.new_guest_only()),
            hex_list(&old(&guest_only, &t.guest_base)),
        )
    }
}

impl Feature for Follow {
    fn name(&self) -> &'static str {
        "follow"
    }

    fn step(&mut self, m: &Mod, f: &Frame) -> Option<(String, bool)> {
        self.register(m);
        self.log_refusals();
        let now = Instant::now();
        let mine = self.lister.list(m, now);
        self.learn(m, f.local_scene, mine.as_deref(), now);
        let mine = mine?;
        if f.hosting {
            self.host_step(f, &mine);
        } else {
            self.guest_step(m, f, &mine, now);
        }
        None
    }

    fn idle(&mut self, m: &Mod, _me: Option<Guid>) {
        let now = Instant::now();
        let scene = self
            .scene_checked
            .is_none_or(|t| now.saturating_duration_since(t) >= SCENE_CHECK_EVERY)
            && {
                self.scene_checked = Some(now);
                crate::world::watching_scene(m)
            };
        let mine = self.lister.list(m, now);
        self.learn(m, scene, mine.as_deref(), now);
    }

    fn command(&mut self, words: &[&str]) -> Option<Result<String, String>> {
        let (first, rest) = words.split_first()?;
        if first.eq_ignore_ascii_case("missions") {
            return Some(missions::command(&mut self.catalog, rest));
        }
        if !first.eq_ignore_ascii_case("follow") {
            return None;
        }
        let rest: Vec<String> = rest.iter().map(|w| w.to_ascii_lowercase()).collect();
        let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
        Some(match rest.as_slice() {
            [] | ["status"] => Ok(self.status()),
            ["list"] => Ok(self.list()),
            ["strict", on @ ("on" | "off")] => {
                let on = *on == "on";
                if on && crate::vicehook::active() {
                    Err("strict mode is unavailable under ViceHook (VODKA): the game cannot refuse a script start there; the host's new scripts are still watched and told".into())
                } else {
                    strict().on = on;
                    self.want_filter |= on;
                    dlog!(
                        Info,
                        "follow",
                        "strict mode {}",
                        if on { "on" } else { "off" }
                    );
                    Ok(if on {
                        "strict: as the guest, script starts the host isn't running are refused (allow one with `mod coop follow allow <hex>`)".into()
                    } else {
                        "strict mode off".into()
                    })
                }
            }
            ["allow", hex] => match parse_hash(hex) {
                Some(h) if h != 0 => {
                    strict().allowed.insert(h);
                    dlog!(Info, "follow", "script {h:#010x} allowed by hand");
                    Ok(format!("script {h:#010x} may start"))
                }
                _ => Err(format!("not a script hash: {hex} (hex, like 0x1a2b3c4d)")),
            },
            _ => Err("mod coop follow [status | list | strict on|off | allow <hex>]".into()),
        })
    }

    fn reset(&mut self, m: &Mod, _me: Option<Guid>) {
        strict().host = None;
        self.catalog.save(&m.data_dir(), Instant::now(), true);
        let (lister, want_filter, host_started, guest_started, catalog) = (
            std::mem::take(&mut self.lister),
            self.want_filter,
            self.host_started,
            self.guest_started,
            std::mem::take(&mut self.catalog),
        );
        *self = Follow {
            lister,
            want_filter,
            host_started,
            guest_started,
            catalog,
            ..Follow::default()
        };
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

    fn set(v: &[u32]) -> BTreeSet<u32> {
        v.iter().copied().collect()
    }

    /// A listing of these ids and hashes.
    fn run(threads: &[(i32, u32)]) -> Result<Vec<u32>, String> {
        let mut it = threads.iter().map(|t| t.0).chain(std::iter::once(0));
        collect(
            || it.next(),
            |id| threads.iter().find(|t| t.0 == id).map(|t| t.1),
        )
    }

    #[test]
    fn a_listing_is_sorted_without_repeats_or_zeros() {
        assert_eq!(run(&[(5, 30), (6, 10), (7, 30), (8, 0)]), Ok(vec![10, 30]));
    }

    #[test]
    fn nonsense_listings_are_errors() {
        assert!(run(&[]).is_err(), "no threads");
        assert!(run(&[(1, 0), (2, 0)]).is_err(), "only zero hashes");
        assert!(collect(|| Some(7), |_| Some(1)).is_err(), "never ends");
        assert!(collect(|| None, |_| Some(1)).is_err(), "cannot be called");
        assert!(
            collect(|| Some(7), |_| None).is_err(),
            "hash cannot be called"
        );
    }

    #[test]
    fn the_first_comparison_is_the_baseline() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        assert!(t.compare(&[1, 2, 3], &[1, 2, 4], t0).is_empty());
        // What differed at the start stays quiet.
        assert!(
            t.compare(&[1, 2, 3], &[1, 2, 4], t0 + STEADY_FOR * 2)
                .is_empty()
        );
        assert_eq!(t.known(), set(&[1, 2, 4]));
    }

    #[test]
    fn a_new_host_script_is_told_once_after_it_settles() {
        let t0 = Instant::now();
        let s = Duration::from_secs(1);
        let mut t = Tracker::default();
        t.compare(&[1, 2], &[1, 2], t0);
        assert!(
            t.compare(&[1, 2, 9], &[1, 2], t0 + 2 * s).is_empty(),
            "too fresh"
        );
        assert_eq!(
            t.compare(&[1, 2, 9], &[1, 2], t0 + 5 * s),
            vec![News::HostStarted(9)]
        );
        assert!(
            t.compare(&[1, 2, 9], &[1, 2], t0 + 7 * s).is_empty(),
            "told once"
        );
        // It ends, and starts again later: news again.
        t.compare(&[1, 2], &[1, 2], t0 + 9 * s);
        t.compare(&[1, 2, 9], &[1, 2], t0 + 11 * s);
        assert_eq!(
            t.compare(&[1, 2, 9], &[1, 2], t0 + 14 * s),
            vec![News::HostStarted(9)]
        );
    }

    #[test]
    fn a_flicker_is_never_told() {
        let t0 = Instant::now();
        let s = Duration::from_secs(1);
        let mut t = Tracker::default();
        t.compare(&[1], &[1], t0);
        t.compare(&[1, 9], &[1], t0 + 2 * s);
        t.compare(&[1], &[1], t0 + 4 * s);
        assert!(
            t.compare(&[1, 9], &[1], t0 + 6 * s).is_empty(),
            "the clock starts again after a gap"
        );
    }

    #[test]
    fn a_guest_script_the_host_lacks_is_a_warning() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.compare(&[1], &[1], t0);
        t.compare(&[1], &[1, 7], t0);
        assert_eq!(
            t.compare(&[1], &[1, 7], t0 + STEADY_FOR),
            vec![News::GuestStarted(7)]
        );
    }

    #[test]
    fn what_both_have_run_is_never_news() {
        let t0 = Instant::now();
        let mut t = Tracker::default();
        t.compare(&[1], &[1], t0);
        // Both start 5 (the guest followed); then the guest's ends first.
        t.compare(&[1, 5], &[1, 5], t0);
        assert!(t.compare(&[1, 5], &[1], t0 + STEADY_FOR * 3).is_empty());
        assert!(t.known().contains(&5));
    }

    #[test]
    fn strict_mode_refuses_only_the_unknown() {
        let host = set(&[1, 2]);
        let known = set(&[3]);
        let allowed = set(&[4]);
        assert!(may_start(9, false, Some(&host), &known, &allowed), "off");
        assert!(may_start(9, true, None, &known, &allowed), "no host list");
        assert!(may_start(1, true, Some(&host), &known, &allowed));
        assert!(may_start(3, true, Some(&host), &known, &allowed));
        assert!(may_start(4, true, Some(&host), &known, &allowed));
        assert!(!may_start(9, true, Some(&host), &known, &allowed));
    }

    #[test]
    fn hashes_parse_as_hex() {
        assert_eq!(parse_hash("0x1A2b3c4D"), Some(0x1a2b_3c4d));
        assert_eq!(parse_hash("ff"), Some(0xff));
        assert_eq!(parse_hash("zz"), None);
        assert_eq!(parse_hash("0x123456789"), None);
    }

    #[test]
    fn commands_are_the_follow_words_only() {
        let mut f = Follow::default();
        assert!(f.command(&["wheel"]).is_none());
        assert!(f.command(&["follow", "status"]).is_some_and(|r| r.is_ok()));
        assert!(f.command(&["follow", "list"]).is_some_and(|r| r.is_ok()));
        assert!(
            f.command(&["follow", "allow", "nope"])
                .is_some_and(|r| r.is_err())
        );
        assert!(f.command(&["follow", "dance"]).is_some_and(|r| r.is_err()));
    }
}
