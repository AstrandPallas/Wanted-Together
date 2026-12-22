//! The unattended test: `tools/test.ps1 -Auto`, with nobody at the keyboard.
//!
//! The script writes `autotest.txt` into the mod's data folder and starts
//! the game and `coop-bot join --auto`. The mod reads the file once, when it
//! loads, and deletes it, so the next ordinary game is not a test. Then:
//!
//! 1. it waits until this player stands in the world (free roam, no
//!    cutscene or loading screen) for a while;
//! 2. it hosts, and waits for the bot to join;
//! 3. the bot runs its tour; each step's mark arrives here, and the mod
//!    watches what the step should show: the stand-in there and following,
//!    the bot's flags, health and stars coming through, its quick lines,
//!    gifts and asks arriving. It says yes to the bot's ask to come, and
//!    presses the interact key while the bot is down, to revive it;
//! 4. after the tour's last step (or when the bot leaves, or time runs
//!    out) it judges each step, writes the checks to the log under
//!    `autotest` and to `autotest-result.txt` beside it, and leaves the
//!    session. The script then closes the game and checks the log.
//!
//! It hosts as the settings say (port and session code): the script reads
//! them from `settings.txt` for the bot. The file has one setting a line
//! (all optional): `world_minutes 10` (to get into the world), `join_minutes 10` (for the
//! bot to join), `minutes 30` (for the whole test), and any number of
//! `run COMMAND` lines (`run objects booms on`), run once the bot is here:
//! the experimental switches are off otherwise. They are kept in
//! `extras.txt` like any switch; the script puts that file back.
//!
//! Some steps need a player who moves (riding along needs a car); those are
//! skipped, and say so. The judging is [`judge`], which knows nothing of the
//! game and is tested below.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use coop_net::{Event, PlayerState, activity, flags};
use larp_mod_api::{Guid, Mod, Vector3};

use crate::debug::{self, dlog};
use crate::partner::Counts;

/// The file that asks for a test, in the mod's data folder.
const ASK_FILE: &str = "autotest.txt";
/// The file the result goes to, beside it.
const RESULT_FILE: &str = "autotest-result.txt";
/// How long this player must stand in the world before the test hosts: the
/// game streams the street in after the loading screen goes.
const SETTLE: Duration = Duration::from_secs(15);
/// How long after the tour's last step the test ends.
const AFTER_LAST: Duration = Duration::from_secs(3);
/// How often the interact key is pressed while the bot is down.
const PRESS_EVERY: Duration = Duration::from_millis(1500);
/// The tour's last step, as the bot names it.
const LAST_STEP: &str = "done";
/// An explosion or fire the bot asks for nearer this player than this is
/// a warning: the host makes it for real, and it could hurt this player.
const ASK_NEAR: f32 = 5.0;

/// What `autotest.txt` asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub world_wait: Duration,
    pub join_wait: Duration,
    pub total: Duration,
    /// Commands run once the bot is here, as typed after `mod coop`.
    pub runs: Vec<Vec<String>>,
}

impl Default for Plan {
    fn default() -> Plan {
        Plan { world_wait: Duration::from_secs(600), join_wait: Duration::from_secs(600), total: Duration::from_secs(1800), runs: Vec::new() }
    }
}

/// Reads the file's lines; unknown or broken ones are left at the default.
pub fn parse_plan(text: &str) -> Plan {
    let mut p = Plan::default();
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let (Some(key), Some(value)) = (w.next(), w.next()) else { continue };
        let mins = || value.parse::<u64>().ok().filter(|n| (1..=180).contains(n)).map(|n| Duration::from_secs(n * 60));
        match key {
            "world_minutes" => p.world_wait = mins().unwrap_or(p.world_wait),
            "join_minutes" => p.join_wait = mins().unwrap_or(p.join_wait),
            "minutes" => p.total = mins().unwrap_or(p.total),
            "run" => p.runs.push(line.split_whitespace().skip(1).map(str::to_owned).collect()),
            _ => {}
        }
    }
    p
}

/// `tour 3/23: jumping` -> `jumping`.
pub fn step_of_mark(note: &str) -> Option<&str> {
    let rest = note.strip_prefix("tour ")?;
    let (count, name) = rest.split_once(": ")?;
    let (i, n) = count.split_once('/')?;
    (i.parse::<u32>().is_ok() && n.parse::<u32>().is_ok()).then_some(name.trim())
}

/// What the test asks of the rest of the mod this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Want {
    /// Host, as the settings say.
    Host,
    /// The interact key, as if pressed.
    Press,
    /// A feature's command, as if typed after `mod coop`.
    Command(Vec<String>),
    Leave,
}

/// What this game sees this frame.
pub struct Look<'a> {
    pub me: Option<&'a PlayerState>,
    /// This game plays a protagonist (its model is Jason's or Lucia's).
    pub protagonist: bool,
    pub connected: bool,
    pub them: Option<&'a PlayerState>,
    pub them_age: Option<Duration>,
    pub stand_in: Option<Guid>,
    pub stand_in_pos: Option<Vector3>,
    pub their_car: Option<Guid>,
    pub their_car_pos: Option<Vector3>,
    pub counts: &'a Counts,
    /// Explosions and fires made here for the guest, this game run.
    pub booms_made: u64,
    pub fires_made: u64,
}

/// What one step of the tour showed.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub name: String,
    pub frames: u32,
    /// Frames with their state less than a second old.
    pub fresh: u32,
    pub stand_in: u32,
    pub their_car: u32,
    /// Metres between the stand-in and where they say they are, on foot.
    pub dist: Vec<f32>,
    /// The same for the copy of their car, while they drive.
    pub car_dist: Vec<f32>,
    /// Every flag seen on them.
    pub flags: u16,
    /// Flags seen on them at the step's end (to tell a revive).
    pub flags_last: u16,
    pub health_min: Option<i32>,
    pub wanted_max: u8,
    pub my_wanted_max: u8,
    pub waypoint: bool,
    /// [`activity`] values seen on them, one bit each.
    pub activities: u8,
    pub signals: u32,
    pub gifts: u32,
    pub asks: u32,
    /// The guest's explosion asks (`Event::BoomAsked`) and fire asks
    /// (`Event::HazardAsked`) that reached the features this step.
    pub boom_asks: u32,
    pub fire_asks: u32,
    /// The nearest of those to this player, metres on the ground.
    pub ask_near: Option<f32>,
    /// Explosions and fires the game made for the guest this step. `None`
    /// before the step's first frame.
    pub booms_made: Option<u64>,
    pub fires_made: Option<u64>,
    /// The two counters at the step's first frame.
    made_start: Option<(u64, u64)>,
    pub counts_start: Counts,
    pub counts_end: Counts,
    pub ped_start: Option<Guid>,
    pub ped_end: Option<Guid>,
}

impl Tally {
    fn new(name: &str, counts: &Counts, ped: Option<Guid>) -> Tally {
        Tally { name: name.to_owned(), counts_start: counts.clone(), counts_end: counts.clone(), ped_start: ped, ped_end: ped, ..Tally::default() }
    }

    fn sample(&mut self, look: &Look) {
        self.frames += 1;
        self.counts_end = look.counts.clone();
        self.ped_end = look.stand_in;
        let (booms, fires) = *self.made_start.get_or_insert((look.booms_made, look.fires_made));
        self.booms_made = Some(look.booms_made.saturating_sub(booms));
        self.fires_made = Some(look.fires_made.saturating_sub(fires));
        if look.them_age.is_some_and(|a| a < Duration::from_secs(1)) {
            self.fresh += 1;
        }
        if look.stand_in.is_some() {
            self.stand_in += 1;
        }
        if look.their_car.is_some() {
            self.their_car += 1;
        }
        if let Some(me) = look.me {
            self.my_wanted_max = self.my_wanted_max.max(me.wanted);
        }
        let Some(t) = look.them else { return };
        self.flags |= t.flags;
        self.flags_last = t.flags;
        if t.health > 0 {
            self.health_min = Some(self.health_min.map_or(t.health, |h| h.min(t.health)));
        }
        self.wanted_max = self.wanted_max.max(t.wanted);
        self.waypoint |= t.waypoint.is_some();
        if t.activity <= activity::MAX {
            self.activities |= 1 << t.activity;
        }
        let flat = |v: Vector3| ((v.x - t.pos[0]).powi(2) + (v.y - t.pos[1]).powi(2)).sqrt();
        match (&t.vehicle, look.stand_in_pos, look.their_car_pos) {
            (None, Some(p), _) => self.dist.push(flat(p)),
            (Some(_), _, Some(c)) => self.car_dist.push(flat(c)),
            _ => {}
        }
    }

    /// An ask at `pos`: how near this player it is.
    fn ask_from(&mut self, me: Option<&PlayerState>, pos: [f32; 3]) {
        if let Some(me) = me {
            let d = (pos[0] - me.pos[0]).hypot(pos[1] - me.pos[1]);
            self.ask_near = Some(self.ask_near.map_or(d, |n| n.min(d)));
        }
    }

    fn delta(&self, f: impl Fn(&Counts) -> u64) -> u64 {
        f(&self.counts_end).saturating_sub(f(&self.counts_start))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Pass,
    Skip,
    Warn,
    Fail,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Pass => "PASS",
            Verdict::Skip => "SKIP",
            Verdict::Warn => "WARN",
            Verdict::Fail => "FAIL",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    pub verdict: Verdict,
    pub detail: String,
}

fn check(name: &str, verdict: Verdict, detail: impl Into<String>) -> Check {
    Check { name: name.to_owned(), verdict, detail: detail.into() }
}

fn pass_if(name: &str, ok: bool, yes: &str, no: &str) -> Check {
    if ok { check(name, Verdict::Pass, yes) } else { check(name, Verdict::Fail, no) }
}

fn median(v: &[f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    Some(s[s.len() / 2])
}

fn ratio(n: u32, of: u32) -> f32 {
    if of == 0 { 0.0 } else { n as f32 / of as f32 }
}

/// The steps a tour must have run (the bot's `TOUR` when it joins).
pub const EXPECTED: &[&str] = &[
    "walking", "running", "jumping", "aiming", "shooting", "hurt", "wanted", "wanted gone", "waypoint", "down", "riding", "quick line", "ping", "gift", "bring", "fast car", "loading screen",
    "swimming", "diving", "melee", "mission", "free roam", "boom ask", "fire ask", "done",
];

/// `boom ask` / `fire ask`: the bot (the guest) sent exactly one ask in the
/// step. PASS proves the guest's ask crossed the link, was taken once (three
/// copies are sent) and was handed to the features; with `made` (once a
/// feature counts what it makes) it also proves the game made it. It does
/// not prove the game drew it or what it hurt.
fn judge_ask(name: &str, what: &str, asked: u32, near: Option<f32>, made: Option<u64>) -> Check {
    let at = near.map_or_else(String::new, |d| format!(", {d:.1} m from this player"));
    match (asked, made) {
        (0, _) => check(name, Verdict::Fail, format!("the guest's {what} ask never reached the features")),
        (_, Some(0)) => check(name, Verdict::Fail, format!("the guest's {what} ask arrived{at}, but the game made none")),
        (n, _) if n > 1 => check(name, Verdict::Warn, format!("the guest's one {what} ask arrived {n} times (taken more than once?){at}")),
        _ if near.is_some_and(|d| d < ASK_NEAR) => check(name, Verdict::Warn, format!("the guest's {what} ask arrived{at}: too near this player")),
        (_, Some(n)) => check(name, Verdict::Pass, format!("the guest's {what} ask arrived once{at}, and the game made {n}")),
        (_, None) => check(name, Verdict::Pass, format!("the guest's {what} ask arrived once{at} (what the game made is not counted yet)")),
    }
}

/// Every check, from the steps as they ran.
pub fn judge(steps: &[Tally]) -> Vec<Check> {
    let mut out = Vec::new();
    let find = |name: &str| steps.iter().find(|t| t.name == name);
    for name in EXPECTED {
        if find(name).is_none() {
            out.push(check(name, Verdict::Fail, "the step never ran (the tour stopped before it, or the bot's tour changed)"));
        }
    }

    // The whole run: the link, and the stand-in there.
    let (frames, fresh, there) = steps.iter().filter(|t| t.name != "loading screen").fold((0, 0, 0), |(f, r, s), t| (f + t.frames, r + t.fresh, s + t.stand_in));
    let fr = ratio(fresh, frames);
    out.push(match fr {
        _ if frames == 0 => check("link", Verdict::Fail, "no frames were seen during the tour"),
        r if r >= 0.9 => check("link", Verdict::Pass, format!("their state was fresh in {:.0}% of frames", r * 100.0)),
        r if r >= 0.7 => check("link", Verdict::Warn, format!("their state was fresh in only {:.0}% of frames", r * 100.0)),
        r => check("link", Verdict::Fail, format!("their state was fresh in only {:.0}% of frames", r * 100.0)),
    });
    let sr = ratio(there, frames);
    out.push(match sr {
        r if r >= 0.95 => check("stand-in", Verdict::Pass, format!("there in {:.0}% of frames", r * 100.0)),
        r if r >= 0.8 => check("stand-in", Verdict::Warn, format!("there in only {:.0}% of frames", r * 100.0)),
        r => check("stand-in", Verdict::Fail, format!("there in only {:.0}% of frames", r * 100.0)),
    });
    let failures: u64 = steps.iter().map(|t| t.delta(|c| c.ped_spawn_failures) + t.delta(|c| c.car_spawn_failures)).sum();
    if failures > 0 {
        out.push(check("spawns", Verdict::Warn, format!("{failures} stand-in or car spawn(s) failed")));
    }

    for t in steps {
        let name = t.name.as_str();
        let c = match name {
            "walking" | "running" => match median(&t.dist) {
                None => check(name, Verdict::Fail, "no stand-in position to compare with theirs"),
                Some(d) if d <= 2.5 => check(name, Verdict::Pass, format!("the stand-in keeps {d:.1} m from where they are (median)")),
                Some(d) if d <= 5.0 => check(name, Verdict::Warn, format!("the stand-in lags {d:.1} m behind (median)")),
                Some(d) => check(name, Verdict::Fail, format!("the stand-in is {d:.1} m from where they are (median)")),
            },
            "jumping" => match (t.flags & flags::JUMPING != 0, t.delta(|c| c.jumps)) {
                (false, _) => check(name, Verdict::Fail, "their jump never came through"),
                (true, 0) => check(name, Verdict::Warn, "their jump came through, but the stand-in did not jump"),
                (true, n) => check(name, Verdict::Pass, format!("the stand-in jumped ({n})")),
            },
            "aiming" => match (t.flags & flags::AIMING != 0, t.delta(|c| c.aims)) {
                (false, _) => check(name, Verdict::Fail, "their aim never came through"),
                (true, 0) => check(name, Verdict::Warn, "their aim came through, but the stand-in did not aim"),
                (true, n) => check(name, Verdict::Pass, format!("the stand-in took their aim ({n} order(s); a bare-handed stand-in only faces the spot)")),
            },
            "shooting" => match t.delta(|c| c.shots) {
                0 => check(name, Verdict::Fail, "the stand-in fired no shots"),
                n => check(name, Verdict::Pass, format!("the stand-in fired {n} shot(s)")),
            },
            "hurt" => match t.health_min {
                Some(h) if h <= 90 => check(name, Verdict::Pass, format!("their health came through ({h})")),
                h => check(name, Verdict::Fail, format!("their health never dropped to 90 (lowest {h:?})")),
            },
            "wanted" => match (t.wanted_max, t.my_wanted_max) {
                (0, _) => check(name, Verdict::Fail, "their stars never came through"),
                (w, 0) => check(name, Verdict::Warn, format!("their {w} stars came through, but this player got none (shared wanted)")),
                (w, mine) => check(name, Verdict::Pass, format!("their {w} stars came through, and this player got {mine}")),
            },
            "waypoint" => pass_if(name, t.waypoint, "their waypoint came through", "their waypoint never came through"),
            "down" => match (t.flags & flags::DOWNED != 0, t.flags_last & flags::DOWNED != 0) {
                (false, _) => check(name, Verdict::Fail, "their going down never came through"),
                (true, true) => check(name, Verdict::Warn, "they went down, but pressing the interact key did not revive them (too far away?)"),
                (true, false) => check(name, Verdict::Pass, "they went down and were revived"),
            },
            "riding" => check(name, Verdict::Skip, "needs this player to drive a car"),
            "quick line" | "ping" => pass_if(name, t.signals > 0, "their signal arrived", "their signal never arrived"),
            "gift" => pass_if(name, t.gifts > 0, "their gift arrived", "their gift never arrived"),
            "bring" => pass_if(name, t.asks > 0, "their ask to come arrived (and was accepted)", "their ask to come never arrived"),
            "fast car" => {
                let snaps = t.delta(|c| c.car_snaps);
                match median(&t.car_dist) {
                    None if t.their_car == 0 => check(name, Verdict::Skip, "no copy of their car (the bot needs a car model: -BotCar)"),
                    None => check(name, Verdict::Warn, "a copy of their car, but no position to compare"),
                    Some(d) if snaps > 10 || d > 15.0 => check(name, Verdict::Fail, format!("the car copy jumped {snaps} time(s), {d:.1} m off (median)")),
                    Some(d) if snaps > 3 || d > 6.0 => check(name, Verdict::Warn, format!("the car copy jumped {snaps} time(s), {d:.1} m off (median)")),
                    Some(d) => check(name, Verdict::Pass, format!("the car copy glides: {snaps} jump(s), {d:.1} m off (median)")),
                }
            }
            "loading screen" => {
                // `deletes` also counts the car copy let go when they come
                // back on foot: the stand-in itself is what must stay.
                let made = t.delta(|c| c.ped_spawns);
                if made > 0 || t.ped_start != t.ped_end {
                    check(name, Verdict::Fail, format!("the stand-in was made again through their silence ({made} spawned)"))
                } else if ratio(t.stand_in, t.frames) < 0.95 {
                    check(name, Verdict::Fail, "the stand-in was gone during their silence")
                } else {
                    check(name, Verdict::Pass, "the stand-in waited through their silence")
                }
            }
            "swimming" => pass_if(name, t.flags & flags::SWIMMING != 0, "their swimming came through", "their swimming never came through"),
            "diving" => pass_if(name, t.flags & flags::DIVING != 0, "their diving came through", "their diving never came through"),
            "melee" => pass_if(name, t.flags & flags::MELEE != 0, "their fighting came through", "their fighting never came through"),
            "mission" => pass_if(name, t.activities & (1 << activity::MISSION) != 0, "their mission came through", "their mission never came through"),
            "free roam" => pass_if(name, t.activities & (1 << activity::FREE) != 0, "their free roam came through", "their free roam never came through"),
            "boom ask" => judge_ask(name, "explosion", t.boom_asks, t.ask_near, t.booms_made),
            "fire ask" => judge_ask(name, "fire", t.fire_asks, t.ask_near, t.fires_made),
            _ => continue,
        };
        out.push(c);
    }
    out
}

enum Phase {
    /// Not asked for.
    Off,
    /// Waiting for this player to stand in the world.
    World { stable_since: Option<Instant> },
    /// Hosting, waiting for the bot.
    Hosting { since: Instant },
    /// The tour is running.
    Running,
    /// Judged and written.
    Done,
}

pub struct AutoTest {
    plan: Plan,
    phase: Phase,
    started: Instant,
    steps: Vec<Tally>,
    /// When the tour's last step began.
    last_step_at: Option<Instant>,
    last_press: Option<Instant>,
    result_path: PathBuf,
}

impl Default for AutoTest {
    fn default() -> AutoTest {
        AutoTest { plan: Plan::default(), phase: Phase::Off, started: Instant::now(), steps: Vec::new(), last_step_at: None, last_press: None, result_path: PathBuf::new() }
    }
}

impl AutoTest {
    /// Reads and deletes `autotest.txt`, if there is one.
    pub fn load(m: &Mod) -> AutoTest {
        let dir = m.data_dir();
        let ask = dir.join(ASK_FILE);
        let mut t = AutoTest { result_path: dir.join(RESULT_FILE), ..AutoTest::default() };
        let Ok(text) = std::fs::read_to_string(&ask) else { return t };
        if let Err(e) = std::fs::remove_file(&ask) {
            dlog!(Warn, "autotest", "can't delete {}: {e} (the next game would test again)", ask.display());
        }
        let _ = std::fs::remove_file(&t.result_path);
        t.plan = parse_plan(&text);
        t.phase = Phase::World { stable_since: None };
        dlog!(Info, "autotest", "asked for by {}: {:?}. Waiting for this player to stand in the world", ask.display(), t.plan);
        m.notify("co-op: unattended test: waiting for the world, then hosting for the bot", 8000);
        t
    }

    /// The test is running.
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Off | Phase::Done)
    }

    /// A mark from the partner: the bot's tour marks each step.
    pub fn on_mark(&mut self, note: &str, counts: &Counts, stand_in: Option<Guid>) {
        if !matches!(self.phase, Phase::Running) {
            return;
        }
        let Some(name) = step_of_mark(note) else { return };
        dlog!(Info, "autotest", "step: {name}");
        if name == LAST_STEP {
            self.last_step_at = Some(Instant::now());
        }
        self.steps.push(Tally::new(name, counts, stand_in));
    }

    /// One frame: what this game sees, and the partner's events this frame.
    pub fn step(&mut self, m: &Mod, look: &Look, events: &[Event]) -> Vec<Want> {
        let mut want = Vec::new();
        let now = Instant::now();
        match &mut self.phase {
            Phase::Off | Phase::Done => {}
            Phase::World { stable_since } => {
                let ready = look.protagonist && look.me.is_some_and(|s| s.activity == activity::FREE && !s.scene && !s.dead);
                match (*stable_since, ready) {
                    (_, false) => *stable_since = None,
                    (None, true) => {
                        *stable_since = Some(now);
                        dlog!(Info, "autotest", "this player stands in the world: hosting in {} s if it stays so", SETTLE.as_secs());
                    }
                    (Some(at), true) if now.duration_since(at) >= SETTLE => {
                        dlog!(Info, "autotest", "hosting for the bot");
                        want.push(Want::Host);
                        self.phase = Phase::Hosting { since: now };
                    }
                    _ => {}
                }
                if matches!(self.phase, Phase::World { .. }) && self.started.elapsed() >= self.plan.world_wait {
                    let why = format!("this player never stood in the world in {} min (a menu, the title screen or a loading screen?)", self.plan.world_wait.as_secs() / 60);
                    self.finish(m, Some(&why), &mut want);
                }
            }
            Phase::Hosting { since } => {
                if look.connected {
                    dlog!(Info, "autotest", "the bot is here: waiting for its tour");
                    want.extend(self.plan.runs.iter().cloned().map(Want::Command));
                    self.phase = Phase::Running;
                } else if now.duration_since(*since) >= self.plan.join_wait {
                    let why = format!("the bot never joined in {} min", self.plan.join_wait.as_secs() / 60);
                    self.finish(m, Some(&why), &mut want);
                }
            }
            Phase::Running => self.running(m, look, events, now, &mut want),
        }
        if self.active() && self.started.elapsed() >= self.plan.total {
            let why = format!("the test did not end in {} min", self.plan.total.as_secs() / 60);
            self.finish(m, Some(&why), &mut want);
        }
        want
    }

    fn running(&mut self, m: &Mod, look: &Look, events: &[Event], now: Instant, want: &mut Vec<Want>) {
        if let Some(t) = self.steps.last_mut() {
            t.sample(look);
            for e in events {
                match e {
                    Event::Signal(_) => t.signals += 1,
                    Event::Gift(_) => t.gifts += 1,
                    Event::Asked { .. } => {
                        t.asks += 1;
                        want.push(Want::Command(vec!["accept".into()]));
                    }
                    Event::BoomAsked(b) => {
                        t.boom_asks += 1;
                        t.ask_from(look.me, b.pos);
                    }
                    Event::HazardAsked(h) => {
                        t.fire_asks += 1;
                        t.ask_from(look.me, h.pos);
                    }
                    _ => {}
                }
            }
            // The bot is down: press the key to revive it (the prompt shows
            // only near it; it follows this player, so it is near).
            if t.name == "down" && look.them.is_some_and(|s| s.has(flags::DOWNED)) && self.last_press.is_none_or(|p| now.duration_since(p) >= PRESS_EVERY) {
                self.last_press = Some(now);
                want.push(Want::Press);
            }
        }
        if self.last_step_at.is_some_and(|t| now.duration_since(t) >= AFTER_LAST) {
            self.finish(m, None, want);
        } else if !look.connected {
            let at = self.steps.last().map_or("before the tour began".to_owned(), |t| format!("during \"{}\"", t.name));
            self.finish(m, Some(&format!("the bot left {at}")), want);
        }
    }

    /// Judges, writes it all down, and leaves the session.
    fn finish(&mut self, m: &Mod, broke: Option<&str>, want: &mut Vec<Want>) {
        let mut checks = Vec::new();
        if let Some(why) = broke {
            checks.push(check("run", Verdict::Fail, why));
        }
        if !self.steps.is_empty() || broke.is_none() {
            checks.extend(judge(&self.steps));
        }
        let worst = checks.iter().map(|c| c.verdict).max().unwrap_or(Verdict::Fail);
        let result = if worst == Verdict::Fail { "FAIL" } else { "PASS" };
        let count = |v: Verdict| checks.iter().filter(|c| c.verdict == v).count();
        let summary = format!(
            "AUTOTEST RESULT: {result} ({} passed, {} warned, {} skipped, {} failed, in {:.0} s)",
            count(Verdict::Pass),
            count(Verdict::Warn),
            count(Verdict::Skip),
            count(Verdict::Fail),
            self.started.elapsed().as_secs_f32()
        );
        let mut text = format!("result {result}\n");
        for c in &checks {
            dlog!(Info, "autotest", "CHECK {} {}: {}", c.verdict.word(), c.name, c.detail);
            text.push_str(&format!("check {} {}: {}\n", c.verdict.word(), c.name, c.detail));
        }
        dlog!(Info, "autotest", "{summary}");
        text.push_str(&format!("log {}\n", debug::path().map_or_else(String::new, |p| p.display().to_string())));
        debug::flush();
        if let Err(e) = std::fs::write(&self.result_path, text) {
            dlog!(Warn, "autotest", "can't write {}: {e}", self.result_path.display());
        }
        m.notify(&format!("co-op: unattended test {result}"), 10_000);
        want.push(Want::Leave);
        self.phase = Phase::Done;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(name: &str) -> Tally {
        Tally { name: name.into(), frames: 100, fresh: 100, stand_in: 100, ..Tally::default() }
    }

    fn all_good() -> Vec<Tally> {
        EXPECTED
            .iter()
            .map(|n| {
                let mut t = tally(n);
                match *n {
                    "walking" | "running" => t.dist = vec![1.0; 10],
                    "jumping" => {
                        t.flags = flags::JUMPING;
                        t.counts_end.jumps = 1;
                    }
                    "aiming" => {
                        t.flags = flags::AIMING;
                        t.counts_end.aims = 1;
                    }
                    "shooting" => t.counts_end.shots = 5,
                    "hurt" => t.health_min = Some(90),
                    "wanted" => {
                        t.wanted_max = 2;
                        t.my_wanted_max = 2;
                    }
                    "waypoint" => t.waypoint = true,
                    "down" => t.flags = flags::DOWNED,
                    "quick line" | "ping" => t.signals = 1,
                    "gift" => t.gifts = 1,
                    "bring" => t.asks = 1,
                    "fast car" => {
                        t.their_car = 100;
                        t.car_dist = vec![2.0; 10];
                    }
                    "swimming" => t.flags = flags::SWIMMING,
                    "diving" => t.flags = flags::DIVING,
                    "melee" => t.flags = flags::MELEE,
                    "mission" => t.activities = 1 << activity::MISSION,
                    "free roam" => t.activities = 1 << activity::FREE,
                    "boom ask" => {
                        t.boom_asks = 1;
                        t.ask_near = Some(15.0);
                    }
                    "fire ask" => {
                        t.fire_asks = 1;
                        t.ask_near = Some(11.0);
                    }
                    _ => {}
                }
                t
            })
            .collect()
    }

    fn verdict_of(checks: &[Check], name: &str) -> Verdict {
        checks.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no check {name}: {checks:?}")).verdict
    }

    #[test]
    fn a_good_tour_passes() {
        let checks = judge(&all_good());
        let bad: Vec<_> = checks.iter().filter(|c| c.verdict >= Verdict::Warn).collect();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(verdict_of(&checks, "riding"), Verdict::Skip);
    }

    #[test]
    fn a_missing_step_fails() {
        let steps: Vec<Tally> = all_good().into_iter().filter(|t| t.name != "gift").collect();
        assert_eq!(verdict_of(&judge(&steps), "gift"), Verdict::Fail);
    }

    #[test]
    fn a_stand_in_made_again_in_silence_fails() {
        let mut steps = all_good();
        let t = steps.iter_mut().find(|t| t.name == "loading screen").unwrap();
        t.counts_end.ped_spawns = 1;
        assert_eq!(verdict_of(&judge(&steps), "loading screen"), Verdict::Fail);
    }

    #[test]
    fn a_car_copy_let_go_in_silence_is_fine() {
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "loading screen").unwrap().counts_end.deletes = 1;
        assert_eq!(verdict_of(&judge(&steps), "loading screen"), Verdict::Pass);
    }

    #[test]
    fn a_jumping_car_copy_fails_and_no_car_skips() {
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "fast car").unwrap().counts_end.car_snaps = 40;
        assert_eq!(verdict_of(&judge(&steps), "fast car"), Verdict::Fail);
        let mut steps = all_good();
        let t = steps.iter_mut().find(|t| t.name == "fast car").unwrap();
        t.their_car = 0;
        t.car_dist.clear();
        assert_eq!(verdict_of(&judge(&steps), "fast car"), Verdict::Skip);
    }

    #[test]
    fn a_lagging_stand_in_warns_then_fails() {
        let mut steps = all_good();
        steps[0].dist = vec![4.0; 10];
        assert_eq!(verdict_of(&judge(&steps), "walking"), Verdict::Warn);
        steps[0].dist = vec![9.0; 10];
        assert_eq!(verdict_of(&judge(&steps), "walking"), Verdict::Fail);
    }

    #[test]
    fn a_stale_link_fails() {
        let mut steps = all_good();
        for t in &mut steps {
            t.fresh = 50;
        }
        assert_eq!(verdict_of(&judge(&steps), "link"), Verdict::Fail);
    }

    #[test]
    fn marks_name_their_step() {
        assert_eq!(step_of_mark("tour 3/23: jumping"), Some("jumping"));
        assert_eq!(step_of_mark("tour 12/23: quick line"), Some("quick line"));
        assert_eq!(step_of_mark("car vanished"), None);
        assert_eq!(step_of_mark("tour x/23: jumping"), None);
    }

    #[test]
    fn the_plan_reads_its_file() {
        let p = parse_plan("world_minutes 5\nnonsense\nminutes 0\njoin_minutes 2");
        assert_eq!(p.world_wait, Duration::from_secs(300));
        assert_eq!(p.join_wait, Duration::from_secs(120));
        assert_eq!(p.total, Plan::default().total, "0 is not a length");
        assert_eq!(parse_plan(""), Plan::default());
        let p = parse_plan("run objects booms on\nrun\nrun objects fires on");
        assert_eq!(p.runs, vec![vec!["objects", "booms", "on"], vec!["objects", "fires", "on"]], "an empty run is no command");
    }

    #[test]
    fn the_bots_tour_is_what_the_test_expects() {
        // The bot's tour lives in crates/coop-bot; this list must follow it
        // (coop-bot's own test checks the other side).
        assert_eq!(EXPECTED.last(), Some(&LAST_STEP));
        assert_eq!(EXPECTED.len(), 25);
    }

    #[test]
    fn the_guests_asks_are_judged_on_arrival_and_later_on_what_was_made() {
        let at = |name: &str, steps: &[Tally]| verdict_of(&judge(steps), name);
        let mut steps = all_good();
        assert_eq!(at("boom ask", &steps), Verdict::Pass);
        let t = steps.iter_mut().find(|t| t.name == "boom ask").unwrap();
        t.boom_asks = 0;
        assert_eq!(at("boom ask", &steps), Verdict::Fail, "never arrived");
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "fire ask").unwrap().fire_asks = 3;
        assert_eq!(at("fire ask", &steps), Verdict::Warn, "taken three times");
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "fire ask").unwrap().ask_near = Some(2.0);
        assert_eq!(at("fire ask", &steps), Verdict::Warn, "too near this player");
        // Once a feature counts what it made, nothing made fails.
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "boom ask").unwrap().booms_made = Some(0);
        assert_eq!(at("boom ask", &steps), Verdict::Fail);
        steps.iter_mut().find(|t| t.name == "boom ask").unwrap().booms_made = Some(1);
        assert_eq!(at("boom ask", &steps), Verdict::Pass);
        // An ask in another step is not this step's.
        let mut steps = all_good();
        steps.iter_mut().find(|t| t.name == "fire ask").unwrap().fire_asks = 0;
        steps.iter_mut().find(|t| t.name == "boom ask").unwrap().fire_asks = 1;
        assert_eq!(at("fire ask", &steps), Verdict::Fail);
    }

    #[test]
    fn what_was_made_is_counted_from_the_steps_first_frame() {
        let counts = Counts::default();
        let look = |booms_made, fires_made| Look {
            me: None,
            protagonist: true,
            connected: true,
            them: None,
            them_age: None,
            stand_in: None,
            stand_in_pos: None,
            their_car: None,
            their_car_pos: None,
            counts: &counts,
            booms_made,
            fires_made,
        };
        let mut t = tally("boom ask");
        t.sample(&look(4, 7));
        assert_eq!((t.booms_made, t.fires_made), (Some(0), Some(0)), "made before the step");
        t.sample(&look(5, 7));
        assert_eq!((t.booms_made, t.fires_made), (Some(1), Some(0)));
    }

    #[test]
    fn an_ask_is_measured_from_this_player() {
        let mut t = tally("boom ask");
        let me = PlayerState { pos: [0.0, 0.0, 0.0], ..PlayerState::default() };
        t.ask_from(Some(&me), [3.0, 4.0, 9.0]);
        t.ask_from(Some(&me), [30.0, 40.0, 0.0]);
        t.ask_from(None, [0.0, 0.0, 0.0]);
        assert_eq!(t.ask_near, Some(5.0));
    }
}
