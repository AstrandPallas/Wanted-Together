//! coop-bot: a fake second player, for testing gta6coop alone.
//!
//! It speaks the mod's own link (coop-net), so to the game it is just
//! another player: it joins a game that hosts (or hosts, for a game to
//! join), plays the other protagonist and moves around the real player,
//! from the positions the game sends it. Typed commands make trouble on
//! purpose (lag, lost updates, a frozen PC, a cutscene, death) and the bot
//! keeps a log in the mod's format, so `tools/merge_logs.py` merges it
//! with the game's.
//!
//!     coop-bot join [ADDRESS]   the game hosts (default 127.0.0.1:30140)
//!     coop-bot host [PORT]      the game joins this PC
//!
//! It runs no game code, so it tests the link and the game's side of it,
//! not a second copy of the game.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, Write};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use coop_net::{DEFAULT_PORT, Drive, Event, Me, PROTOCOL, PlayerState, Role, Rules, Session, Status, Timing, Vehicle, WorldState, clean_code, clean_name, clean_note, flags, wall_ms};

/// Story protagonist model hashes, as the mod has them (`world.rs`).
const JASON: u64 = 0xfbf1_dae4_1545_b75d;
const LUCIA: u64 = 0x6b13_b6b4_3f95_9856;

/// How often the bot reads the link: often, so its round trips are not
/// longer than the game's.
const TICK: Duration = Duration::from_millis(10);
/// How often it sends its state: 20 a second, as the game does.
const SEND_EVERY: Duration = Duration::from_millis(50);
/// How often the clock offset goes in the log (merge_logs.py needs it).
const OFFSET_EVERY: Duration = Duration::from_secs(5);
/// How often a status line is printed.
const STATUS_EVERY: Duration = Duration::from_secs(15);
/// Farther than this from where it should be, the bot jumps there.
const CATCH_UP: f32 = 60.0;
/// How long `teleport` keeps the bot away.
const AWAY: Duration = Duration::from_secs(5);
/// The bot's health, as the game's players have it.
const MAX_HEALTH: i32 = 200;
/// How long a `jump` lasts.
const JUMP_FOR: Duration = Duration::from_millis(700);
/// A pistol, for `weapon` without a hash.
const PISTOL: u32 = 0x362c_337e;

/// One step of the `tour`: the commands it runs, how long it lasts, and
/// what the player should see.
struct Step {
    name: &'static str,
    cmds: &'static [&'static str],
    secs: u64,
    see: &'static str,
}

/// Every co-op feature in turn, for a player testing alone: they watch,
/// and press the mark key when something looks wrong.
const TOUR: &[Step] = &[
    Step { name: "walking", cmds: &["calm", "dead off", "down off", "health 200", "aim off", "wanted 0", "waypoint off", "follow"], secs: 12, see: "it walks up behind you. Walk, then run: it keeps up at your pace" },
    Step { name: "running", cmds: &["circle"], secs: 12, see: "it runs circles round you" },
    Step { name: "jumping", cmds: &["still", "jump"], secs: 6, see: "it jumps once" },
    Step { name: "aiming", cmds: &["aim on"], secs: 10, see: "it raises a pistol, aimed ahead of it" },
    Step { name: "shooting", cmds: &["shoot 5"], secs: 8, see: "five shots: flash, tracers, sound. Nobody is hurt" },
    Step { name: "hurt", cmds: &["aim off", "health 90"], secs: 8, see: "the health bar in the corner panel drops below half" },
    Step { name: "wanted", cmds: &["health 200", "wanted 2"], secs: 15, see: "two stars on it; you get police stars within a few seconds (shared wanted on)" },
    Step { name: "wanted gone", cmds: &["wanted 0"], secs: 12, see: "its stars go, and yours with them" },
    Step { name: "waypoint", cmds: &["waypoint"], secs: 10, see: "a waypoint blip 60 m north of you, with its name" },
    Step { name: "down", cmds: &["waypoint off", "down on"], secs: 30, see: "it kneels, DOWN over its head; walk up and press H to revive it" },
    Step { name: "riding", cmds: &["down off", "ride"], secs: 30, see: "get in a car and drive: it sits beside you in it" },
    Step { name: "done", cmds: &["follow"], secs: 1, see: "back to following. Send both logs" },
];

fn model_of(role: Role) -> u64 {
    match role {
        Role::Jason => JASON,
        Role::Lucia => LUCIA,
    }
}

// ---------------------------------------------------------------- movement

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// A few metres behind the player.
    Follow,
    /// Walking circles around the player.
    Circle,
    /// Driving circles in a car (one the player was seen in, or `--car`).
    Drive,
    /// A copy of the player, beside them: walks, drives, gets in and out.
    Mirror,
    /// In the passenger seat of the car the player drives; following on
    /// foot.
    Ride,
    /// Standing where it was.
    Still,
}

impl Mode {
    fn parse(text: &str) -> Option<Mode> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "follow" => Mode::Follow,
            "circle" => Mode::Circle,
            "drive" => Mode::Drive,
            "mirror" => Mode::Mirror,
            "ride" => Mode::Ride,
            "still" | "stand" => Mode::Still,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Mode::Follow => "follow",
            Mode::Circle => "circle",
            Mode::Drive => "drive",
            Mode::Mirror => "mirror",
            Mode::Ride => "ride",
            Mode::Still => "still",
        }
    }
}

/// The gait flag for a speed on foot, as the game would set it.
fn gait_flag(speed: f32) -> u16 {
    if speed < 0.35 {
        0
    } else if speed < 2.2 {
        flags::WALKING
    } else if speed < 5.2 {
        flags::RUNNING
    } else {
        flags::SPRINTING
    }
}

/// The unit vector a heading faces (the game's: degrees, 0 north, counter-
/// clockwise, so 90 is west).
fn forward(heading: f32) -> (f32, f32) {
    let r = heading.to_radians();
    (-r.sin(), r.cos())
}

/// The heading of a movement on the ground.
fn heading_of(vx: f32, vy: f32) -> f32 {
    (-vx).atan2(vy).to_degrees().rem_euclid(360.0)
}

/// Distance on the ground.
fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

// ---------------------------------------------------------------- commands

#[derive(Clone, Debug, PartialEq)]
enum Cmd {
    Help,
    Status,
    Mode(Mode),
    Lag(u32),
    Jitter(u32),
    Loss(u32),
    Calm,
    Freeze(f32),
    Quiet(f32),
    Scene(Option<bool>),
    Dead(Option<bool>),
    Role(Role),
    Model(u64),
    Car(u64),
    Mark(String),
    Teleport,
    Insane,
    Time(u8, u8),
    Aim(Option<bool>),
    Shoot(u8),
    Weapon(u32),
    Jump,
    Wanted(u8),
    /// `None`: no waypoint; `Some(None)`: 60 m north of the player.
    Waypoint(Option<Option<[f32; 2]>>),
    Down(Option<bool>),
    Health(i32),
    Hurt(i32),
    Revive,
    Money(i32),
    Rule(String, bool),
    Tour(bool),
    Rejoin,
    Quit,
}

const HELP: &str = "\
commands:
  follow | circle | drive | mirror | ride | still   how the bot moves (ride: beside you in your car)
  aim [on|off] / shoot [N] / weapon [HEX]    raise a weapon, fire N shots, hold a weapon (pistol)
  jump                                       jump once
  wanted N                                   have N police stars (shared wanted level)
  waypoint [X Y | off]                       set a waypoint (60 m north of you without X Y)
  down [on|off] / health N                   be down (needs reviving) / have N health of 200
  hurt N                                     hit YOU for N health (friendly fire)
  revive                                     revive YOU when you are down
  money N                                    send you $N (shared money)
  rule ff|wanted|revive|money on|off         the rules, when the bot hosts
  tour [off]                                 every co-op feature in turn (about 3 minutes), marked in both logs
  lag MS / jitter MS / loss PCT              slow, uneven or lost position updates
  calm                                       lag, jitter and loss back to 0
  freeze SECS                                the bot's PC hangs: nothing sent or answered
  quiet SECS                                 no positions, but still answers (a loading screen)
  scene [on|off] / dead [on|off]             in a cutscene / dead
  role jason|lucia                           play the other one
  model HEX / car HEX                        send this model hash / drive this car (0 for none)
  teleport                                   jump 300 m away for 5 s
  insane                                     send one impossible position
  mark [NOTE]                                mark a moment in both logs
  time HH:MM                                 the clock sent to a guest (when hosting)
  status / rejoin / quit                     (quit leaves cleanly; Ctrl+C makes the game time out)";

fn parse_hex(text: &str) -> Option<u64> {
    let t = text.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    u64::from_str_radix(&t.replace('_', ""), 16).ok()
}

fn parse_switch(arg: &str) -> Result<Option<bool>, String> {
    match arg {
        "" => Ok(None),
        "on" | "yes" | "1" => Ok(Some(true)),
        "off" | "no" | "0" => Ok(Some(false)),
        _ => Err(format!("\"{arg}\": on or off")),
    }
}

fn parse_time(text: &str) -> Option<(u8, u8)> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

fn parse_cmd(line: &str) -> Result<Cmd, String> {
    let line = line.trim();
    let (word, arg) = line.split_once(char::is_whitespace).map_or((line, ""), |(w, a)| (w, a.trim()));
    let word = word.to_ascii_lowercase();
    let num = |what: &str| arg.parse::<u32>().map_err(|_| format!("{word} needs {what}"));
    let secs = || arg.parse::<f32>().ok().filter(|s| s.is_finite() && *s > 0.0 && *s <= 3600.0).ok_or_else(|| format!("{word} needs seconds, up to 3600"));
    if let Some(mode) = Mode::parse(&word) {
        return Ok(Cmd::Mode(mode));
    }
    Ok(match word.as_str() {
        "help" | "?" => Cmd::Help,
        "status" | "s" => Cmd::Status,
        "lag" => Cmd::Lag(num("milliseconds")?.min(10_000)),
        "jitter" => Cmd::Jitter(num("milliseconds")?.min(10_000)),
        "loss" => Cmd::Loss(num("a percentage")?.min(100)),
        "calm" => Cmd::Calm,
        "freeze" => Cmd::Freeze(secs()?),
        "quiet" => Cmd::Quiet(secs()?),
        "scene" => Cmd::Scene(parse_switch(arg)?),
        "dead" => Cmd::Dead(parse_switch(arg)?),
        "role" => Cmd::Role(Role::parse(arg).ok_or("role jason or role lucia")?),
        "model" => Cmd::Model(parse_hex(arg).ok_or("model needs a hex hash")?),
        "car" => Cmd::Car(parse_hex(arg).ok_or("car needs a hex hash")?),
        "mark" => Cmd::Mark(arg.to_owned()),
        "teleport" | "tp" => Cmd::Teleport,
        "insane" => Cmd::Insane,
        "time" => {
            let (h, m) = parse_time(arg).ok_or("time HH:MM")?;
            Cmd::Time(h, m)
        }
        "aim" => Cmd::Aim(parse_switch(arg)?),
        "shoot" | "fire" => Cmd::Shoot(if arg.is_empty() { 1 } else { num("a number of shots")?.clamp(1, 30) as u8 }),
        "weapon" | "gun" => Cmd::Weapon(if arg.is_empty() { PISTOL } else { parse_hex(arg).and_then(|w| u32::try_from(w).ok()).ok_or("weapon needs a hex hash (32 bits)")? }),
        "jump" => Cmd::Jump,
        "wanted" | "stars" => Cmd::Wanted(num("a number of stars")?.min(5) as u8),
        "waypoint" | "wp" => match arg {
            "off" | "none" => Cmd::Waypoint(None),
            "" => Cmd::Waypoint(Some(None)),
            xy => {
                let mut it = xy.split_whitespace().map(str::parse::<f32>);
                match (it.next(), it.next()) {
                    (Some(Ok(x)), Some(Ok(y))) if x.is_finite() && y.is_finite() => Cmd::Waypoint(Some(Some([x, y]))),
                    _ => return Err("waypoint X Y, waypoint, or waypoint off".into()),
                }
            }
        },
        "down" => Cmd::Down(parse_switch(arg)?),
        "health" | "hp" => Cmd::Health(num("health, 0 to 200")?.min(MAX_HEALTH as u32) as i32),
        "hurt" | "hit" => Cmd::Hurt(num("the health to take")?.clamp(1, 1000) as i32),
        "revive" => Cmd::Revive,
        "money" | "pay" => Cmd::Money(num("dollars")?.clamp(1, coop_net::MAX_PAYOUT as u32) as i32),
        "rule" => {
            let (which, on) = arg.split_once(char::is_whitespace).ok_or("rule ff|wanted|revive|money on|off")?;
            let which = which.to_ascii_lowercase();
            if !matches!(which.as_str(), "ff" | "wanted" | "revive" | "money") {
                return Err("rule ff, wanted, revive or money".into());
            }
            Cmd::Rule(which, parse_switch(on.trim())?.ok_or("rule ... on or off")?)
        }
        "tour" | "demo" => Cmd::Tour(parse_switch(arg)?.unwrap_or(true)),
        "rejoin" | "reconnect" => Cmd::Rejoin,
        "quit" | "exit" | "bye" | "q" => Cmd::Quit,
        _ => return Err(format!("unknown command \"{word}\" (help lists them)")),
    })
}

// ---------------------------------------------------------------- the log

/// A log in the mod's own line format, so merge_logs.py reads it.
struct Log {
    file: Option<File>,
    path: Option<PathBuf>,
    start: Instant,
}

/// `2026-12-14T00:50:12.345Z` (as the mod's `debug::utc`).
fn utc(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", rest / 3600, rest % 3600 / 60, rest % 60, unix_ms % 1000)
}

impl Log {
    fn open(dir: &std::path::Path) -> Log {
        let now = utc(wall_ms());
        let stamp = format!("{}{}{}-{}{}{}", &now[0..4], &now[5..7], &now[8..10], &now[11..13], &now[14..16], &now[17..19]);
        let path = dir.join(format!("coop-bot-{stamp}.log"));
        let file = std::fs::create_dir_all(dir).and_then(|()| File::create(&path));
        match file {
            Ok(f) => Log { file: Some(f), path: Some(path), start: Instant::now() },
            Err(e) => {
                eprintln!("no log: could not write {}: {e}", path.display());
                Log { file: None, path: None, start: Instant::now() }
            }
        }
    }

    fn line(&mut self, level: &str, area: &str, msg: &str) {
        let Some(f) = &mut self.file else { return };
        let since = self.start.elapsed().as_millis() as u64;
        let _ = writeln!(f, "{} +{}.{:03} {level} {area:<8} {msg}", utc(wall_ms()), since / 1000, since % 1000);
    }

    fn debug(&mut self, area: &str, msg: &str) {
        self.line("DEBUG", area, msg);
    }

    fn info(&mut self, area: &str, msg: &str) {
        self.line("INFO ", area, msg);
    }

    fn warn(&mut self, area: &str, msg: &str) {
        self.line("WARN ", area, msg);
    }

    /// Logged and printed.
    fn say(&mut self, area: &str, msg: &str) {
        self.info(area, msg);
        println!("{msg}");
    }
}

// ---------------------------------------------------------------- the bot

#[derive(Clone, Debug)]
struct Settings {
    /// `None`: join `target`. `Some(port)`: host on it.
    host_port: Option<u16>,
    target: SocketAddr,
    name: String,
    role: Role,
    code: String,
    mode: Mode,
    car: Option<u64>,
    time: (u8, u8),
    log_dir: PathBuf,
}

struct Bot {
    set: Settings,
    session: Option<Session>,
    log: Log,
    role: Role,
    model: u64,
    mode: Mode,

    /// The real player, as last heard.
    anchor: Option<PlayerState>,
    pos: [f32; 3],
    vel: [f32; 3],
    heading: f32,
    placed: bool,
    angle: f32,
    centre: Option<[f32; 3]>,
    still_at: Option<[f32; 3]>,
    away: Option<(Instant, [f32; 3])>,
    car: Option<u64>,
    told_no_car: bool,
    scene: bool,
    dead: bool,
    aiming: bool,
    weapon: u32,
    shots: u8,
    jump_until: Option<Instant>,
    wanted: u8,
    waypoint: Option<[f32; 3]>,
    down: bool,
    health: i32,
    rules: Rules,
    /// The tour: the next step, and when it is due.
    tour: Option<(usize, Instant)>,

    lag_ms: u32,
    jitter_ms: u32,
    loss_pct: u32,
    queue: VecDeque<(Instant, PlayerState)>,
    frozen_until: Option<Instant>,
    quiet_until: Option<Instant>,
    insane: bool,
    rng: u64,

    mark_id: u32,
    game_secs: f32,
    last_world: Instant,
    last_step: Instant,
    last_offset: Option<Instant>,
    last_status: Instant,
    session_id: Option<u64>,
    told_waiting: bool,
    told_closed: bool,
    sent: u64,
    dropped: u64,
}

fn timing() -> Timing {
    // As the game under ViceHook: a minute of silence before giving up, so
    // a loading screen on either side does not end the session.
    Timing { peer_timeout: Duration::from_secs(60), give_up: Duration::from_secs(60), ..Timing::default() }
}

impl Bot {
    fn new(set: Settings) -> Bot {
        let mut log = Log::open(&set.log_dir);
        log.info("bot", &format!("gta6coop test bot {}, protocol {PROTOCOL}", env!("CARGO_PKG_VERSION")));
        log.info("bot", &format!("settings: name \"{}\", role {}, mode {}", set.name, set.role.name(), set.mode.name()));
        let now = Instant::now();
        let mut bot = Bot {
            role: set.role,
            model: model_of(set.role),
            mode: set.mode,
            car: set.car,
            game_secs: f32::from(set.time.0) * 3600.0 + f32::from(set.time.1) * 60.0,
            set,
            session: None,
            log,
            anchor: None,
            pos: [0.0; 3],
            vel: [0.0; 3],
            heading: 0.0,
            placed: false,
            angle: 0.0,
            centre: None,
            still_at: None,
            away: None,
            told_no_car: false,
            scene: false,
            dead: false,
            aiming: false,
            weapon: 0,
            shots: 0,
            jump_until: None,
            wanted: 0,
            waypoint: None,
            down: false,
            health: MAX_HEALTH,
            rules: Rules::default(),
            tour: None,
            lag_ms: 0,
            jitter_ms: 0,
            loss_pct: 0,
            queue: VecDeque::new(),
            frozen_until: None,
            quiet_until: None,
            insane: false,
            rng: wall_ms() | 1,
            mark_id: 0,
            last_world: now,
            last_step: now,
            last_offset: None,
            last_status: now,
            session_id: None,
            told_waiting: false,
            told_closed: false,
            sent: 0,
            dropped: 0,
        };
        bot.connect();
        bot
    }

    /// A bot that opens no link (for tests).
    #[cfg(test)]
    fn new_offline(set: Settings) -> Bot {
        let mut bot = Bot::new(set);
        bot.close();
        bot
    }

    fn me(&self) -> Me {
        Me { name: self.set.name.clone(), role: Some(self.role), code: self.set.code.clone() }
    }

    fn connect(&mut self) {
        let made = match self.set.host_port {
            Some(port) => Session::host_on(port, self.me(), timing(), Drive::Polled),
            None => Session::join_on(self.set.target, self.me(), timing(), Drive::Polled),
        };
        match made {
            Ok(s) => {
                let msg = match self.set.host_port {
                    Some(_) => format!("hosting on UDP port {}: in the game, join this PC's address (127.0.0.1 on this PC)", s.port()),
                    None => format!("joining {} as {} (\"{}\")", self.set.target, self.role.name(), self.set.name),
                };
                self.log.say("net", &msg);
                self.session = Some(s);
            }
            Err(e) => {
                let msg = format!("could not open the link: {e}");
                self.log.warn("net", &msg);
                println!("{msg}");
            }
        }
        self.session_id = None;
        self.told_waiting = false;
        self.told_closed = false;
        self.queue.clear();
    }

    fn close(&mut self) {
        if let Some(mut s) = self.session.take() {
            s.close();
            self.drain(&s);
        }
    }

    fn random(&mut self) -> u32 {
        // xorshift64: good enough for dropping packets.
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 32) as u32
    }

    /// The link's trace and events, into the log.
    fn drain(&mut self, s: &Session) {
        for line in s.trace() {
            self.log.debug("net", &line);
        }
        for e in s.events() {
            match e {
                Event::Joined { name, role } => self.log.say("net", &format!("{name} joined, playing {}", role.map_or("nobody yet", Role::name))),
                Event::Left { name, reason } => self.log.say("net", &format!("{name} left: {reason}")),
                Event::RoleChanged { name, role } => self.log.say("net", &format!("{name} now plays {}", role.map_or("nobody", Role::name))),
                Event::Mark { name, id, note } => {
                    let note = if note.is_empty() { "(no note)".to_owned() } else { note };
                    self.log.say("mark", &format!("MARK #{id} by {name} (received): {note}"));
                }
                Event::Failed(why) => self.log.say("net", &format!("the link failed: {why}")),
                Event::Hit { amount, weapon } => {
                    if self.down || self.dead {
                        self.log.say("team", &format!("you hit the bot for {amount} (weapon {weapon:08x}), but it is already down"));
                        continue;
                    }
                    self.health = (self.health - amount).max(0);
                    self.log.say("team", &format!("you hit the bot for {amount} (weapon {weapon:08x}): health {} of {MAX_HEALTH}", self.health));
                    if self.health <= MAX_HEALTH / 2 + 10 {
                        if self.rules.revive {
                            self.down = true;
                            self.health = MAX_HEALTH / 2 + 10;
                            self.log.say("team", "the bot is DOWN: walk up to it and press the interact key (H) to revive it");
                        } else {
                            self.dead = true;
                            self.log.say("team", "the bot died (revive is off)");
                        }
                    }
                }
                Event::Revived => {
                    if self.down {
                        self.down = false;
                        self.health = MAX_HEALTH * 3 / 4;
                        self.log.say("team", "you revived the bot");
                    } else {
                        self.log.say("team", "you sent a revive, but the bot is not down");
                    }
                }
                Event::Payout { amount } => self.log.say("team", &format!("you shared ${amount} with the bot")),
            }
        }
    }

    /// Carries out a typed command. False: quit.
    fn command(&mut self, cmd: Cmd, now: Instant) -> bool {
        self.log.info("cmd", &format!("{cmd:?}"));
        match cmd {
            Cmd::Help => println!("{HELP}"),
            Cmd::Status => self.status(),
            Cmd::Mode(mode) => {
                self.mode = mode;
                self.centre = None;
                self.still_at = Some(self.pos);
                self.told_no_car = false;
                self.log.say("bot", &format!("mode {}", mode.name()));
            }
            Cmd::Lag(ms) => {
                self.lag_ms = ms;
                self.log.say("bot", &format!("position updates now {ms} ms late"));
            }
            Cmd::Jitter(ms) => {
                self.jitter_ms = ms;
                self.log.say("bot", &format!("position updates now up to {ms} ms uneven"));
            }
            Cmd::Loss(pct) => {
                self.loss_pct = pct;
                self.log.say("bot", &format!("{pct}% of position updates now lost"));
            }
            Cmd::Calm => {
                (self.lag_ms, self.jitter_ms, self.loss_pct) = (0, 0, 0);
                self.log.say("bot", "no more lag, jitter or loss");
            }
            Cmd::Freeze(secs) => {
                self.frozen_until = Some(now + Duration::from_secs_f32(secs));
                self.log.say("bot", &format!("frozen for {secs} s: nothing sent or answered (the game gives up after 60 s)"));
            }
            Cmd::Quiet(secs) => {
                self.quiet_until = Some(now + Duration::from_secs_f32(secs));
                self.log.say("bot", &format!("no positions for {secs} s; pings still answered"));
            }
            Cmd::Scene(on) => {
                self.scene = on.unwrap_or(!self.scene);
                self.log.say("bot", &format!("in a cutscene: {}", self.scene));
            }
            Cmd::Dead(on) => {
                self.dead = on.unwrap_or(!self.dead);
                self.log.say("bot", &format!("dead: {}", self.dead));
            }
            Cmd::Role(role) => {
                self.role = role;
                self.model = model_of(role);
                if let Some(s) = &self.session {
                    s.set_role(Some(role));
                }
                self.log.say("bot", &format!("now playing {} (model {:016x})", role.name(), self.model));
            }
            Cmd::Model(model) => {
                self.model = model;
                self.log.say("bot", &format!("now sending model {model:016x}"));
            }
            Cmd::Car(car) => {
                self.car = (car != 0).then_some(car);
                self.log.say("bot", &format!("car {car:016x}"));
            }
            Cmd::Mark(note) => {
                self.mark_id += 1;
                let id = self.mark_id;
                let note = clean_note(&note);
                let told = self.session.as_ref().is_some_and(|s| s.send_mark(id, &note));
                let shown = if note.is_empty() { "(no note)" } else { &note };
                self.log.say("mark", &format!("MARK #{id} by {} (here): {shown}{}", self.set.name, if told { "" } else { " [not connected: only in this log]" }));
            }
            Cmd::Teleport => {
                let mut far = self.pos;
                far[0] += 300.0;
                self.away = Some((now + AWAY, far));
                self.log.say("bot", "300 m away for 5 s");
            }
            Cmd::Insane => {
                self.insane = true;
                self.log.say("bot", "the next position is impossible (the game should drop it and count it)");
            }
            Cmd::Time(h, m) => {
                self.game_secs = f32::from(h) * 3600.0 + f32::from(m) * 60.0;
                let note = if self.set.host_port.is_some() { "" } else { " (sent only when hosting)" };
                self.log.say("bot", &format!("clock {h:02}:{m:02}{note}"));
            }
            Cmd::Aim(on) => {
                self.aiming = on.unwrap_or(!self.aiming);
                if self.aiming && self.weapon == 0 {
                    self.weapon = PISTOL;
                }
                self.log.say("bot", &format!("aiming: {} (weapon {:08x})", self.aiming, self.weapon));
            }
            Cmd::Shoot(n) => {
                if self.weapon == 0 {
                    self.weapon = PISTOL;
                }
                self.shots = self.shots.saturating_add(n);
                self.log.say("bot", &format!("{n} shot(s) ahead (seen and heard only: they hurt nobody)"));
            }
            Cmd::Weapon(w) => {
                self.weapon = w;
                self.log.say("bot", &format!("holding {w:08x}"));
            }
            Cmd::Jump => {
                self.jump_until = Some(now + JUMP_FOR);
                self.log.say("bot", "jump");
            }
            Cmd::Wanted(n) => {
                self.wanted = n;
                self.log.say("bot", &format!("{n} police stars{}", if self.rules.shared_wanted { "" } else { " (shared wanted is off in the rules the bot knows)" }));
            }
            Cmd::Waypoint(w) => {
                self.waypoint = match w {
                    None => None,
                    Some(Some([x, y])) => Some([x, y, 0.0]),
                    Some(None) => self.anchor.as_ref().map(|a| [a.pos[0], a.pos[1] + 60.0, a.pos[2]]),
                };
                self.log.say("bot", &format!("waypoint {:?}", self.waypoint));
            }
            Cmd::Down(on) => {
                self.down = on.unwrap_or(!self.down);
                if self.down {
                    self.health = MAX_HEALTH / 2 + 10;
                }
                self.log.say("team", &format!("down: {}{}", self.down, if self.down { " (revive it with the interact key, H)" } else { "" }));
            }
            Cmd::Health(h) => {
                self.health = h;
                self.log.say("bot", &format!("health {h} of {MAX_HEALTH}"));
            }
            Cmd::Hurt(n) => {
                let sent = self.session.as_ref().is_some_and(|s| s.send_hit(n, PISTOL));
                self.log.say("team", &format!("hit you for {n}{}", if sent { " (counts only with friendly fire on)" } else { " [not connected]" }));
            }
            Cmd::Revive => {
                let sent = self.session.as_ref().is_some_and(|s| s.send_revive());
                self.log.say("team", &format!("revive sent{}", if sent { "" } else { " [not connected]" }));
            }
            Cmd::Money(n) => {
                let sent = self.session.as_ref().is_some_and(|s| s.send_payout(n));
                self.log.say("team", &format!("${n} sent{}", if sent { " (counts only with shared money on)" } else { " [not sent]" }));
            }
            Cmd::Rule(which, on) => {
                match which.as_str() {
                    "ff" => self.rules.friendly_fire = on,
                    "wanted" => self.rules.shared_wanted = on,
                    "revive" => self.rules.revive = on,
                    _ => self.rules.share_money = on,
                }
                let note = if self.set.host_port.is_some() { "" } else { " (the bot joined: the game's rules count; this only changes how the bot acts)" };
                self.log.say("bot", &format!("rules now {:?}{note}", self.rules));
            }
            Cmd::Tour(on) => {
                if on {
                    let total: u64 = TOUR.iter().map(|s| s.secs).sum();
                    self.tour = Some((0, now));
                    self.log.say("tour", &format!("starting: {} steps, about {} s. Watch the bot; press the mark key (Home on VODKA) when something looks wrong", TOUR.len(), total));
                } else if self.tour.take().is_some() {
                    self.log.say("tour", "stopped");
                }
            }
            Cmd::Rejoin => {
                self.close();
                self.log.say("net", "starting the link again");
                self.connect();
            }
            Cmd::Quit => {
                self.close();
                self.log.say("bot", "bye");
                return false;
            }
        }
        true
    }

    fn status(&mut self) {
        let Some(s) = &self.session else {
            println!("status: no link (rejoin to try again)");
            return;
        };
        let view = s.view();
        let st = s.stats();
        let who = match &view.partner {
            Some(p) => format!("\"{}\" ({}) at {}, heard {:.1} s ago", p.name, p.role.map_or("?", Role::name), p.addr, p.heard_ago.as_secs_f32()),
            None => "nobody".to_owned(),
        };
        let rtt = st.rtt_avg_ms.map_or("-".to_owned(), |r| format!("{r:.1} ms"));
        let line = format!(
            "status: {:?} with {who} | round trip {rtt} | sent {} positions, {} lost on purpose, got {} | bot {} at ({:.1}, {:.1}, {:.1}) | lag {} ms, jitter {} ms, loss {}%",
            view.status, self.sent, self.dropped, st.states, self.mode.name(), self.pos[0], self.pos[1], self.pos[2], self.lag_ms, self.jitter_ms, self.loss_pct
        );
        self.log.info("status", &line);
        println!("{line}");
    }

    /// One frame. `dt` is the time since the last one.
    fn tick(&mut self, now: Instant, dt: f32) {
        if let Some(until) = self.frozen_until {
            if now < until {
                return;
            }
            self.frozen_until = None;
            self.log.say("bot", "unfrozen");
        }
        self.tour_tick(now);
        let Some(s) = self.session.take() else { return };
        s.poll();
        self.drain(&s);
        let view = s.view();
        let stats = s.stats();

        match &view.status {
            Status::Closed(why) => {
                if !self.told_closed {
                    self.told_closed = true;
                    self.log.say("net", &format!("the link is closed ({why}): type rejoin to start it again"));
                }
                self.session = Some(s);
                return;
            }
            Status::Connected => {}
            _ => {
                if !self.told_waiting && self.set.host_port.is_some() {
                    self.told_waiting = true;
                    println!("waiting for the game to join...");
                }
            }
        }
        if let Some(id) = stats.session_id
            && view.status == Status::Connected
            && self.session_id != Some(id)
        {
            self.session_id = Some(id);
            self.log.say("net", &format!("connected, session {id:016x}"));
        }

        if let Some(p) = view.partner.as_ref().and_then(|p| p.state.clone()) {
            if self.anchor.is_none() {
                self.log.say("bot", &format!("got your position: ({:.1}, {:.1}, {:.1}); {} from here", p.pos[0], p.pos[1], p.pos[2], self.mode.name()));
            }
            if p.has(flags::DOWNED) && !self.anchor.as_ref().is_some_and(|a| a.has(flags::DOWNED)) {
                self.log.say("team", "you are DOWN: type revive to get up");
            }
            if p.wanted != self.anchor.as_ref().map_or(0, |a| a.wanted) {
                self.log.info("team", &format!("you have {} police stars", p.wanted));
            }
            if p.shots > 0 {
                self.log.debug("bot", &format!("you fired {} shot(s) at {:?}", p.shots, p.aim));
            }
            if let Some(v) = &p.vehicle
                && self.car != Some(v.model)
            {
                self.car = Some(v.model);
                self.log.info("bot", &format!("you are in {:016x}: drive mode will use it", v.model));
            }
            self.anchor = Some(p);
        }

        // The host's clock, about 30 times real time as the game runs it.
        self.game_secs = (self.game_secs + dt * 30.0).rem_euclid(86_400.0);
        if s.hosting() && now.duration_since(self.last_world) >= Duration::from_secs(1) {
            self.last_world = now;
            let t = self.game_secs as u32;
            s.send_world(&WorldState { hour: (t / 3600) as u8, minute: (t / 60 % 60) as u8, second: (t % 60) as u8, weather: None, rules: self.rules });
        } else if !s.hosting()
            && let Some(r) = view.partner.as_ref().and_then(|p| p.world.as_ref()).map(|w| w.rules)
            && r != self.rules
        {
            self.rules = r;
            self.log.info("bot", &format!("the game's rules: {r:?}"));
        }

        if now.duration_since(self.last_step) >= SEND_EVERY {
            let step_dt = now.duration_since(self.last_step).as_secs_f32().min(0.5);
            self.last_step = now;
            if let Some(state) = self.step(now, step_dt) {
                self.send(&s, state, now);
            }
        }
        while let Some((due, _)) = self.queue.front() {
            if *due > now {
                break;
            }
            let Some((_, state)) = self.queue.pop_front() else { break };
            if s.send_state(&state).is_some() {
                self.sent += 1;
            }
        }

        if let Some(offset) = stats.clock_offset_ms
            && self.last_offset.is_none_or(|t| now.duration_since(t) >= OFFSET_EVERY)
        {
            self.last_offset = Some(now);
            self.log.info(
                "clock",
                &format!(
                    "clock-offset offset_ms={offset} rtt_ms={:.1} session={:016x} (partner's clock minus this PC's)",
                    stats.clock_offset_rtt_ms.unwrap_or(0.0),
                    stats.session_id.unwrap_or(0)
                ),
            );
        }
        self.session = Some(s);
        if now.duration_since(self.last_status) >= STATUS_EVERY && view.status == Status::Connected {
            self.last_status = now;
            self.status();
        }
    }

    /// The tour's next step, when it is due: its commands, a mark in both
    /// logs, and what to look for.
    fn tour_tick(&mut self, now: Instant) {
        let Some((i, due)) = self.tour else { return };
        if now < due {
            return;
        }
        let Some(step) = TOUR.get(i) else {
            self.tour = None;
            self.log.say("tour", "over");
            return;
        };
        for line in step.cmds {
            match parse_cmd(line) {
                Ok(cmd) => {
                    self.command(cmd, now);
                }
                Err(e) => self.log.warn("tour", &format!("step {:?}: {e}", step.name)),
            }
        }
        self.command(Cmd::Mark(format!("tour {}/{}: {}", i + 1, TOUR.len(), step.name)), now);
        self.log.say("tour", &format!("{}/{} {} ({} s): {}", i + 1, TOUR.len(), step.name.to_uppercase(), step.secs, step.see));
        self.tour = Some((i + 1, now + Duration::from_secs(step.secs)));
    }

    /// Queues a state to send, after any lag; or drops it on purpose.
    fn send(&mut self, s: &Session, state: PlayerState, now: Instant) {
        if self.quiet_until.is_some_and(|t| now < t) {
            return;
        }
        if self.quiet_until.take().is_some() {
            self.log.say("bot", "sending positions again");
        }
        if self.insane {
            self.insane = false;
            let bad = PlayerState { pos: [1.0e9, 0.0, 0.0], ..state };
            if s.send_state(&bad).is_some() {
                self.sent += 1;
            }
            return;
        }
        if self.loss_pct > 0 && self.random() % 100 < self.loss_pct {
            self.dropped += 1;
            return;
        }
        let extra = if self.jitter_ms > 0 { self.random() % (self.jitter_ms + 1) } else { 0 };
        self.queue.push_back((now + Duration::from_millis(u64::from(self.lag_ms + extra)), state));
    }

    /// Moves the bot and gives the state to send, once it knows where the
    /// player is.
    fn step(&mut self, now: Instant, dt: f32) -> Option<PlayerState> {
        let a = self.anchor.clone()?;
        if !self.placed {
            self.placed = true;
            let (fx, fy) = forward(a.heading);
            self.pos = [a.pos[0] - fx * 3.0, a.pos[1] - fy * 3.0, a.pos[2]];
            self.heading = a.heading;
            self.still_at = Some(self.pos);
        }
        let mut vehicle = None;
        let before = self.pos;

        if let Some((until, far)) = self.away {
            if now < until {
                self.pos = far;
                self.vel = [0.0; 3];
                return Some(self.state(None, now));
            }
            self.away = None;
            self.log.say("bot", "back from far away");
        }

        match self.mode {
            Mode::Follow => {
                let (fx, fy) = forward(a.heading);
                let target = [a.pos[0] - fx * 3.0, a.pos[1] - fy * 3.0, a.pos[2]];
                let d = dist2(self.pos, target);
                if d > CATCH_UP {
                    self.log.info("bot", &format!("{d:.0} m behind: jumping to you"));
                    self.pos = target;
                } else if d > 0.3 {
                    let speed = (d * 2.0).min(7.0);
                    let step = (speed * dt).min(d);
                    self.pos[0] += (target[0] - self.pos[0]) / d * step;
                    self.pos[1] += (target[1] - self.pos[1]) / d * step;
                }
                self.pos[2] = a.pos[2];
                let (dx, dy) = (a.pos[0] - self.pos[0], a.pos[1] - self.pos[1]);
                if dx.abs() + dy.abs() > 0.1 {
                    self.heading = heading_of(dx, dy);
                }
            }
            Mode::Circle => self.circle(a.pos, 5.0, 2.0, dt),
            Mode::Drive => {
                let centre = *self.centre.get_or_insert(a.pos);
                match self.car {
                    Some(model) => {
                        self.circle(centre, 20.0, 12.0, dt);
                        // Engine running, driver's door shut, a light dent.
                        vehicle = Some(Vehicle { model, seat: -1, pos: self.pos, rot: [0.0, 0.0, self.heading], vel: [0.0; 3], doors: 0, engine: true, body: Some(0.9), siren: false });
                    }
                    None => {
                        if !self.told_no_car {
                            self.told_no_car = true;
                            self.log.say("bot", "drive needs a car: get in one in the game once (the bot remembers it), or type car HEX. Walking circles until then.");
                        }
                        self.circle(a.pos, 5.0, 2.0, dt);
                    }
                }
            }
            Mode::Mirror => {
                // Four metres to the player's right.
                let (fx, fy) = forward(a.heading);
                self.pos = [a.pos[0] + fy * 4.0, a.pos[1] - fx * 4.0, a.pos[2]];
                self.heading = a.heading;
                vehicle = a.vehicle.as_ref().map(|v| {
                    let (fx, fy) = forward(v.rot[2]);
                    let pos = [v.pos[0] + fy * 4.0, v.pos[1] - fx * 4.0, v.pos[2]];
                    Vehicle { pos, ..v.clone() }
                });
                if let Some(v) = &vehicle {
                    self.pos = v.pos;
                }
            }
            Mode::Ride => match a.vehicle.as_ref().filter(|v| v.seat == -1) {
                // Beside the player, in their car.
                Some(v) => {
                    self.pos = v.pos;
                    self.heading = v.rot[2];
                    vehicle = Some(Vehicle { seat: 0, doors: 0, engine: false, body: None, siren: false, ..v.clone() });
                }
                None => {
                    let (fx, fy) = forward(a.heading);
                    self.pos = [a.pos[0] + fy * 1.5, a.pos[1] - fx * 1.5, a.pos[2]];
                    self.heading = a.heading;
                }
            },
            Mode::Still => {
                self.pos = *self.still_at.get_or_insert(self.pos);
            }
        }
        if self.down || self.dead {
            // Down or dead where it fell.
            self.pos = before;
            vehicle = None;
        }
        if dt > 0.0 {
            self.vel = [(self.pos[0] - before[0]) / dt, (self.pos[1] - before[1]) / dt, 0.0];
            if self.vel[0].hypot(self.vel[1]) > 100.0 {
                self.vel = [0.0; 3];
            }
        }
        if let Some(v) = &mut vehicle {
            v.vel = self.vel;
        }
        Some(self.state(vehicle, now))
    }

    /// Counter-clockwise round `centre`.
    fn circle(&mut self, centre: [f32; 3], radius: f32, speed: f32, dt: f32) {
        self.angle = (self.angle + speed / radius * dt).rem_euclid(std::f32::consts::TAU);
        let (c, s) = (self.angle.cos(), self.angle.sin());
        self.pos = [centre[0] + radius * c, centre[1] + radius * s, centre[2]];
        // The tangent is (-sin, cos).
        self.heading = heading_of(-s, c);
    }

    /// What goes out: where it is, and what it does. Shots are sent once.
    fn state(&mut self, vehicle: Option<Vehicle>, now: Instant) -> PlayerState {
        let mut f = 0;
        let on_foot = vehicle.is_none();
        if on_foot {
            f |= gait_flag(self.vel[0].hypot(self.vel[1]));
        }
        if self.jump_until.is_some_and(|t| now < t) {
            f |= flags::JUMPING;
        } else {
            self.jump_until = None;
        }
        let shots = std::mem::take(&mut self.shots);
        if self.aiming {
            f |= flags::AIMING;
        }
        if shots > 0 {
            f |= flags::SHOOTING;
        }
        if self.down {
            f |= flags::DOWNED;
        }
        // Ten metres ahead, at chest height.
        let (fx, fy) = forward(self.heading);
        let aim = (self.aiming || shots > 0).then(|| [self.pos[0] + fx * 10.0, self.pos[1] + fy * 10.0, self.pos[2] + 0.5]);
        PlayerState {
            pos: self.pos,
            vel: if self.down { [0.0; 3] } else { self.vel },
            heading: self.heading,
            model: self.model,
            vehicle,
            scene: self.scene,
            dead: self.dead,
            flags: f,
            weapon: self.weapon,
            aim,
            shots,
            health: if self.dead { 0 } else { self.health },
            max_health: MAX_HEALTH,
            wanted: self.wanted,
            waypoint: self.waypoint,
        }
    }
}

// ---------------------------------------------------------------- start

const USAGE: &str = "\
coop-bot: a fake second player for testing gta6coop alone.

  coop-bot join [ADDRESS]   the game hosts; the bot joins (default 127.0.0.1:30140)
  coop-bot host [PORT]      the bot hosts (default port 30140); the game joins 127.0.0.1

options:
  --role jason|lucia        who the bot plays (default lucia)
  --name NAME               its name (default \"<role> bot\")
  --code CODE               the session code, if the host has one
  --mode follow|circle|drive|mirror|still   how it moves (default follow)
  --car HEX                 the car drive mode uses (default: the last one you were in)
  --time HH:MM              when hosting: the game clock it starts at (default 12:00)
  --log DIR                 where its log goes (default bot-logs, beside where it runs)";

fn parse_addr(text: &str) -> Result<SocketAddr, String> {
    let t = text.trim();
    if let Ok(a) = t.parse::<SocketAddr>() {
        return Ok(a);
    }
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    let with_port = if t.contains(':') { t.to_owned() } else { format!("{t}:{DEFAULT_PORT}") };
    with_port.to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or_else(|| format!("\"{t}\" is not an address"))
}

fn parse_args(args: &[String]) -> Result<Settings, String> {
    let mut it = args.iter();
    let verb = it.next().ok_or("join or host?")?;
    let hosting = match verb.as_str() {
        "join" => false,
        "host" => true,
        "help" | "-h" | "--help" => return Err(String::new()),
        other => return Err(format!("\"{other}\": join or host")),
    };
    let mut set = Settings {
        host_port: hosting.then_some(DEFAULT_PORT),
        target: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
        name: String::new(),
        role: Role::Lucia,
        code: String::new(),
        mode: Mode::Follow,
        car: None,
        time: (12, 0),
        log_dir: PathBuf::from("bot-logs"),
    };
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--role" => set.role = Role::parse(&value()?).ok_or("--role jason or lucia")?,
            "--name" => set.name = value()?,
            "--code" => set.code = clean_code(&value()?),
            "--mode" => set.mode = Mode::parse(&value()?).ok_or("--mode follow, circle, drive, mirror or still")?,
            "--car" => set.car = Some(parse_hex(&value()?).ok_or("--car needs a hex hash")?),
            "--time" => set.time = parse_time(&value()?).ok_or("--time HH:MM")?,
            "--log" => set.log_dir = PathBuf::from(value()?),
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other if hosting => set.host_port = Some(other.parse::<u16>().map_err(|_| format!("\"{other}\" is not a port"))?),
            other => set.target = parse_addr(other)?,
        }
    }
    if set.name.is_empty() {
        set.name = format!("{} bot", set.role.name());
    }
    set.name = clean_name(&set.name);
    Ok(set)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let set = match parse_args(&args) {
        Ok(s) => s,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}\n");
            }
            eprintln!("{USAGE}");
            std::process::exit(if e.is_empty() { 0 } else { 2 });
        }
    };

    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut bot = Bot::new(set);
    if let Some(p) = &bot.log.path {
        println!("log: {}", p.display());
    }
    println!("type help for commands, quit to leave");
    let mut last = Instant::now();
    loop {
        let now = Instant::now();
        while let Ok(line) = rx.try_recv() {
            if line.trim().is_empty() {
                continue;
            }
            match parse_cmd(&line) {
                Ok(cmd) => {
                    if !bot.command(cmd, now) {
                        return;
                    }
                }
                Err(e) => println!("{e}"),
            }
        }
        bot.tick(now, now.duration_since(last).as_secs_f32().min(0.5));
        last = now;
        let spent = now.elapsed();
        if spent < TICK {
            std::thread::sleep(TICK - spent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_match_the_game() {
        let (x, y) = forward(0.0);
        assert!(x.abs() < 1e-6 && (y - 1.0).abs() < 1e-6, "0 is north");
        let (x, y) = forward(90.0);
        assert!((x + 1.0).abs() < 1e-6 && y.abs() < 1e-6, "90 is west");
        for h in [0.0, 45.0, 90.0, 180.0, 270.0, 359.0] {
            let (x, y) = forward(h);
            assert!((heading_of(x, y) - h).abs() < 1e-3, "{h}");
        }
    }

    #[test]
    fn commands_parse() {
        assert_eq!(parse_cmd("lag 200"), Ok(Cmd::Lag(200)));
        assert_eq!(parse_cmd(" LOSS 150 "), Ok(Cmd::Loss(100)));
        assert_eq!(parse_cmd("circle"), Ok(Cmd::Mode(Mode::Circle)));
        assert_eq!(parse_cmd("scene"), Ok(Cmd::Scene(None)));
        assert_eq!(parse_cmd("dead off"), Ok(Cmd::Dead(Some(false))));
        assert_eq!(parse_cmd("role jason"), Ok(Cmd::Role(Role::Jason)));
        assert_eq!(parse_cmd("model 0x6b13_b6b4_3f95_9856"), Ok(Cmd::Model(LUCIA)));
        assert_eq!(parse_cmd("mark car vanished"), Ok(Cmd::Mark("car vanished".into())));
        assert_eq!(parse_cmd("time 21:30"), Ok(Cmd::Time(21, 30)));
        assert!(parse_cmd("time 25:00").is_err());
        assert!(parse_cmd("freeze").is_err());
        assert!(parse_cmd("fly").is_err());
    }

    #[test]
    fn coop_commands_parse() {
        assert_eq!(parse_cmd("ride"), Ok(Cmd::Mode(Mode::Ride)));
        assert_eq!(parse_cmd("aim on"), Ok(Cmd::Aim(Some(true))));
        assert_eq!(parse_cmd("shoot"), Ok(Cmd::Shoot(1)));
        assert_eq!(parse_cmd("shoot 99"), Ok(Cmd::Shoot(30)));
        assert_eq!(parse_cmd("weapon"), Ok(Cmd::Weapon(PISTOL)));
        assert_eq!(parse_cmd("wanted 9"), Ok(Cmd::Wanted(5)));
        assert_eq!(parse_cmd("waypoint"), Ok(Cmd::Waypoint(Some(None))));
        assert_eq!(parse_cmd("waypoint 10 -20.5"), Ok(Cmd::Waypoint(Some(Some([10.0, -20.5])))));
        assert_eq!(parse_cmd("waypoint off"), Ok(Cmd::Waypoint(None)));
        assert!(parse_cmd("waypoint here").is_err());
        assert_eq!(parse_cmd("hurt 40"), Ok(Cmd::Hurt(40)));
        assert_eq!(parse_cmd("money 500"), Ok(Cmd::Money(500)));
        assert_eq!(parse_cmd("rule ff on"), Ok(Cmd::Rule("ff".into(), true)));
        assert!(parse_cmd("rule speed on").is_err());
        assert!(parse_cmd("rule ff").is_err());
        assert_eq!(parse_cmd("tour"), Ok(Cmd::Tour(true)));
        assert_eq!(parse_cmd("tour off"), Ok(Cmd::Tour(false)));
    }

    #[test]
    fn every_tour_step_is_a_command_the_bot_knows() {
        for step in TOUR {
            for line in step.cmds {
                assert!(parse_cmd(line).is_ok(), "step {:?}: {line:?}", step.name);
            }
        }
    }

    #[test]
    fn the_tour_runs_its_steps_in_order() {
        let mut bot = Bot::new_offline(settings("tour"));
        let now = Instant::now();
        bot.command(Cmd::Tour(true), now);
        bot.tour_tick(now);
        assert_eq!(bot.mode, Mode::Follow);
        assert_eq!(bot.tour.map(|(i, _)| i), Some(1));
        bot.tour_tick(now);
        assert_eq!(bot.tour.map(|(i, _)| i), Some(1), "not due yet");
        let mut t = now;
        for _ in 1..TOUR.len() {
            t += Duration::from_secs(60);
            bot.tour_tick(t);
        }
        assert_eq!(bot.mode, Mode::Follow, "the last step follows again");
        bot.tour_tick(t + Duration::from_secs(60));
        assert!(bot.tour.is_none(), "over");
    }

    #[test]
    fn the_state_says_what_the_bot_does() {
        let mut bot = Bot::new_offline(settings("state"));
        let now = Instant::now();
        bot.vel = [0.0, 6.0, 0.0];
        assert!(bot.state(None, now).has(flags::SPRINTING));
        bot.vel = [0.0, 1.0, 0.0];
        assert!(bot.state(None, now).has(flags::WALKING));
        bot.command(Cmd::Shoot(3), now);
        let s = bot.state(None, now);
        assert_eq!(s.shots, 3);
        assert!(s.has(flags::SHOOTING) && s.aim.is_some() && s.weapon == PISTOL);
        assert_eq!(bot.state(None, now).shots, 0, "shots go out once");
        bot.command(Cmd::Down(Some(true)), now);
        let s = bot.state(None, now);
        assert!(s.has(flags::DOWNED) && s.vel == [0.0; 3]);
        bot.command(Cmd::Wanted(2), now);
        assert_eq!(bot.state(None, now).wanted, 2);
        assert!(bot.state(None, now).is_sane());
    }

    #[test]
    fn arguments_parse() {
        let a = |s: &str| parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        let s = a("join").unwrap();
        assert_eq!((s.host_port, s.target.port(), s.role, s.name.as_str()), (None, DEFAULT_PORT, Role::Lucia, "Lucia bot"));
        let s = a("join 192.168.1.20 --role jason --mode circle").unwrap();
        assert_eq!((s.target.to_string().as_str(), s.role, s.mode), ("192.168.1.20:30140", Role::Jason, Mode::Circle));
        let s = a("host 31000 --time 06:15").unwrap();
        assert_eq!((s.host_port, s.time), (Some(31000), (6, 15)));
        assert!(a("join --mode fly").is_err());
        assert!(a("watch").is_err());
    }

    #[test]
    fn log_times_are_right() {
        assert_eq!(utc(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc(1_765_673_412_345), "2025-12-14T00:50:12.345Z");
    }

    fn settings(dir: &str) -> Settings {
        Settings {
            host_port: None,
            target: SocketAddr::from(([127, 0, 0, 1], 0)),
            name: "Lucia bot".into(),
            role: Role::Lucia,
            code: String::new(),
            mode: Mode::Follow,
            car: None,
            time: (12, 0),
            log_dir: std::env::temp_dir().join(format!("coop-bot-test-{dir}-{}", std::process::id())),
        }
    }

    fn quick() -> Timing {
        Timing { peer_timeout: Duration::from_millis(400), give_up: Duration::from_secs(5), hello_every: Duration::from_millis(50), ping_every: Duration::from_millis(100), rejoin_after: Duration::from_millis(100) }
    }

    /// Runs the bot against a host that stands at `at`, until `done` or 5 s.
    fn run(bot: &mut Bot, host: &Session, at: [f32; 3], mut done: impl FnMut(&Session, &mut Vec<Event>) -> bool) -> bool {
        let start = Instant::now();
        let mut last = start;
        let mut events = Vec::new();
        let me = PlayerState { pos: at, heading: 0.0, model: JASON, ..Default::default() };
        while start.elapsed() < Duration::from_secs(5) {
            host.send_state(&me);
            let now = Instant::now();
            bot.tick(now, now.duration_since(last).as_secs_f32());
            last = now;
            events.extend(host.events());
            if done(host, &mut events) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn the_bot_joins_and_follows_the_player() {
        let host = Session::host_on(0, Me { name: "Jason".into(), role: Some(Role::Jason), code: String::new() }, quick(), Drive::Thread).unwrap();
        let mut set = settings("follow");
        set.target = SocketAddr::from(([127, 0, 0, 1], host.port()));
        let dir = set.log_dir.clone();
        let mut bot = Bot::new(set);

        let at = [100.0, 200.0, 10.0];
        let followed = run(&mut bot, &host, at, |h, _| {
            h.view().partner.and_then(|p| p.state.map(|s| (p.role, s))).is_some_and(|(role, s)| {
                role == Some(Role::Lucia) && s.model == LUCIA && dist2(s.pos, [100.0, 197.0, 10.0]) < 1.0 && (s.pos[2] - 10.0).abs() < 1e-3
            })
        });
        assert!(followed, "the host never saw the bot behind it: {:?}", host.view());

        // Every update lost: nothing new arrives.
        bot.command(Cmd::Loss(100), Instant::now());
        std::thread::sleep(Duration::from_millis(100));
        let seq = host.view().partner.and_then(|p| p.state_seq);
        let start = Instant::now();
        let mut last = start;
        while start.elapsed() < Duration::from_millis(300) {
            let now = Instant::now();
            bot.tick(now, now.duration_since(last).as_secs_f32());
            last = now;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.view().partner.and_then(|p| p.state_seq), seq);
        assert!(bot.dropped > 0);

        // A mark reaches the host.
        bot.command(Cmd::Calm, Instant::now());
        bot.command(Cmd::Mark("test".into()), Instant::now());
        let marked = run(&mut bot, &host, at, |_, ev| ev.iter().any(|e| matches!(e, Event::Mark { note, .. } if note == "test")));
        assert!(marked);

        // A frozen bot is timed out.
        bot.command(Cmd::Freeze(2.0), Instant::now());
        let left = run(&mut bot, &host, at, |_, ev| ev.iter().any(|e| matches!(e, Event::Left { .. })));
        assert!(left, "the host never timed out the frozen bot");

        bot.command(Cmd::Quit, Instant::now());
        let log = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("settings: name \"Lucia bot\""));
        assert!(text.contains("MARK #1 by Lucia bot (here): test"));
        assert!(text.contains("connected, session "));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hosting_bot_sends_the_clock() {
        let mut set = settings("host");
        set.host_port = Some(0);
        set.time = (21, 30);
        let dir = set.log_dir.clone();
        let mut bot = Bot::new(set);
        let port = bot.session.as_ref().unwrap().port();
        let guest = Session::join_on(SocketAddr::from(([127, 0, 0, 1], port)), Me { name: "Jason".into(), role: Some(Role::Jason), code: String::new() }, quick(), Drive::Thread).unwrap();

        let start = Instant::now();
        let mut last = start;
        let mut world = None;
        while start.elapsed() < Duration::from_secs(5) && world.is_none() {
            guest.send_state(&PlayerState { pos: [5.0, 5.0, 5.0], model: JASON, ..Default::default() });
            let now = Instant::now();
            bot.tick(now, now.duration_since(last).as_secs_f32());
            last = now;
            world = guest.view().partner.and_then(|p| p.world);
            std::thread::sleep(Duration::from_millis(10));
        }
        let world = world.expect("the guest never got the clock");
        assert_eq!((world.hour, world.minute), (21, 30));
        bot.command(Cmd::Quit, Instant::now());
        let _ = std::fs::remove_dir_all(dir);
    }
}
