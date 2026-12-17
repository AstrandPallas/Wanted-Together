//! The two-player link for gta6coop.
//!
//! One game hosts (it listens on a UDP port), the other joins it by address.
//! There is no separate server: two players need none. What goes over the
//! link is small JSON messages ([`Msg`]): a handshake, each player's state
//! about 20 times a second, the host's clock, weather and rules once a
//! second, and a few one-off events (a hit, a revive, a payout).
//!
//! The shape follows SixM's (`crates/larp-net`, GPL-3.0-or-later): each game
//! simulates its own player and draws a stand-in for the other one from the
//! states it receives. It is much smaller: two players, no zones, no shared
//! objects, no resources.

mod session;

use serde::{Deserialize, Serialize};

pub use session::{Drive, Event, Me, NetStats, PartnerView, Session, Status, Timing, View};

/// Longest version string kept, in characters.
pub const MAX_VERSION: usize = 48;
/// The most health, armour or ammo one gift may carry.
pub const MAX_GIFT: i32 = 10_000;
/// The longest text in a [`Test`] message, in bytes.
pub const MAX_TEST_TEXT: usize = 120;

/// Bumped whenever a message changes shape. Host and guest must match.
pub const PROTOCOL: u32 = 4;
/// The UDP port a host listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 30140;
/// The largest packet sent or read. Well under a typical path MTU.
pub const MAX_PACKET: usize = 1200;
/// Longest display name kept, in characters.
pub const MAX_NAME: usize = 24;
/// Longest session code kept, in characters.
pub const MAX_CODE: usize = 32;
/// Longest bug-marker note kept, in characters.
pub const MAX_NOTE: usize = 200;

/// Which protagonist a player is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Jason,
    Lucia,
}

impl Role {
    pub fn other(self) -> Role {
        match self {
            Role::Jason => Role::Lucia,
            Role::Lucia => Role::Jason,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Jason => "Jason",
            Role::Lucia => "Lucia",
        }
    }

    /// `jason` or `lucia`, any case.
    pub fn parse(text: &str) -> Option<Role> {
        match text.trim().to_ascii_lowercase().as_str() {
            "jason" => Some(Role::Jason),
            "lucia" => Some(Role::Lucia),
            _ => None,
        }
    }
}

/// What a player's body is doing, a bit each ([`PlayerState::flags`]).
pub mod flags {
    pub const WALKING: u16 = 1;
    pub const RUNNING: u16 = 1 << 1;
    pub const SPRINTING: u16 = 1 << 2;
    pub const JUMPING: u16 = 1 << 3;
    pub const CLIMBING: u16 = 1 << 4;
    pub const FALLING: u16 = 1 << 5;
    pub const SWIMMING: u16 = 1 << 6;
    pub const RAGDOLL: u16 = 1 << 7;
    /// The aim button is held.
    pub const AIMING: u16 = 1 << 8;
    /// Shots left since the last state ([`super::PlayerState::shots`]).
    pub const SHOOTING: u16 = 1 << 9;
    pub const RELOADING: u16 = 1 << 10;
    /// Down and waiting for the other player to help them up.
    pub const DOWNED: u16 = 1 << 11;
    /// Watching the partner through a spectator camera (down or dead).
    pub const SPECTATING: u16 = 1 << 12;
}

/// What the story has a player doing ([`PlayerState::activity`]).
pub mod activity {
    /// Free roam.
    pub const FREE: u8 = 0;
    /// In a story mission.
    pub const MISSION: u8 = 1;
    /// Watching a cutscene.
    pub const CUTSCENE: u8 = 2;
    /// The pause menu or map is open.
    pub const PAUSED: u8 = 3;
    /// A loading screen or fade.
    pub const LOADING: u8 = 4;
    /// The highest value; anything above is read as [`FREE`].
    pub const MAX: u8 = 4;

    pub fn name(a: u8) -> &'static str {
        match a {
            MISSION => "in a mission",
            CUTSCENE => "in a cutscene",
            PAUSED => "paused",
            LOADING => "loading",
            _ => "free roaming",
        }
    }
}

/// Quick lines a player can send ([`Signal::Line`]), by index.
pub const LINES: &[&str] = &["Wait for me", "Follow me", "Need help!", "Go, go, go", "On my way", "Got it", "Look here", "Get in"];

/// Something one player asks the other, who must agree ([`Msg::Ask`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Ask {
    /// "Come to me": the receiver is moved to `pos` if they say yes.
    BringYou { pos: [f32; 3] },
    /// The sender, riding in the receiver's car, asks to drive it.
    TakeWheel,
}

/// A ping on the map or a quick line ([`Msg::Signal`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Signal {
    /// "Look here": a point in the world.
    Spot { pos: [f32; 3] },
    /// One of [`LINES`].
    Line { line: u8 },
}

/// Something one player gives the other ([`Msg::Give`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Gift {
    Health { amount: i32 },
    Armour { amount: i32 },
    Ammo { weapon: u32, amount: i32 },
    Weapon { weapon: u32, ammo: i32 },
}

/// The two-player field test ([`Msg::Test`]). The host runs it: it says
/// when each step starts, both games do their part of it, and each sends
/// the other what it saw, so both show the whole report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Test {
    /// The host starts the test, which has `steps` steps.
    Start { steps: u16 },
    /// Both games do step `n` now.
    Step { n: u16 },
    /// One check of step `n` on the sender's side: `outcome` 0 passed,
    /// 1 failed, 2 skipped.
    Result { n: u16, check: String, outcome: u8, note: String },
    /// The test is over: stopped, or done (`why`).
    Stop { why: String },
}

impl Test {
    pub fn is_sane(&self) -> bool {
        let ok = |t: &str| t.len() <= MAX_TEST_TEXT;
        match self {
            Test::Start { steps } => (1..=200).contains(steps),
            Test::Step { n } => *n < 200,
            Test::Result { n, check, outcome, note } => *n < 200 && *outcome <= 2 && ok(check) && ok(note),
            Test::Stop { why } => ok(why),
        }
    }
}

impl Ask {
    pub fn is_sane(&self) -> bool {
        match self {
            Ask::BringYou { pos } => pos.iter().all(|c| c.is_finite() && c.abs() < 100_000.0),
            Ask::TakeWheel => true,
        }
    }
}

impl Signal {
    pub fn is_sane(&self) -> bool {
        match self {
            Signal::Spot { pos } => pos.iter().all(|c| c.is_finite() && c.abs() < 100_000.0),
            Signal::Line { line } => usize::from(*line) < LINES.len(),
        }
    }
}

impl Gift {
    pub fn is_sane(&self) -> bool {
        let ok = |a: i32| (1..=MAX_GIFT).contains(&a);
        match *self {
            Gift::Health { amount } | Gift::Armour { amount } | Gift::Ammo { amount, .. } => ok(amount),
            Gift::Weapon { ammo, .. } => (0..=MAX_GIFT).contains(&ammo),
        }
    }
}

/// The car (or boat, or aircraft) a player is in.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Vehicle {
    /// 64-bit model hash.
    pub model: u64,
    /// -1 is the driver's seat.
    pub seat: i8,
    pub pos: [f32; 3],
    /// Pitch, roll, yaw in degrees.
    pub rot: [f32; 3],
    /// Metres a second, world axes.
    pub vel: [f32; 3],
    /// Open doors, a bit each (door 0 the driver's).
    #[serde(default)]
    pub doors: u8,
    #[serde(default)]
    pub engine: bool,
    /// Body health, 0 to 1, as the game reads it; `None` unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<f32>,
    #[serde(default)]
    pub siren: bool,
}

/// One player's state, as sampled by their own game.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PlayerState {
    pub pos: [f32; 3],
    /// Metres a second, world axes.
    pub vel: [f32; 3],
    /// Degrees, 0 to 360 (0 north, counter-clockwise).
    pub heading: f32,
    /// The player's 64-bit model hash.
    pub model: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vehicle: Option<Vehicle>,
    /// Watching a cutscene (or the screen is faded out): not to be drawn.
    #[serde(default)]
    pub scene: bool,
    #[serde(default)]
    pub dead: bool,
    /// [`flags`] bits.
    #[serde(default)]
    pub flags: u16,
    /// The weapon in hand (a 32-bit hash; 0 unknown).
    #[serde(default)]
    pub weapon: u32,
    /// The point aimed at, while aiming or shooting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<[f32; 3]>,
    /// Shots fired since the previous state.
    #[serde(default)]
    pub shots: u8,
    /// Health and its most; 0 unread.
    #[serde(default)]
    pub health: i32,
    #[serde(default)]
    pub max_health: i32,
    /// Police stars.
    #[serde(default)]
    pub wanted: u8,
    /// Where their map's waypoint is, if they set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waypoint: Option<[f32; 3]>,
    /// What the story has them doing: an [`activity`] value.
    #[serde(default)]
    pub activity: u8,
    /// Armour, 0 unread.
    #[serde(default)]
    pub armour: i32,
}

impl PlayerState {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    /// Every number is finite and within the map's plausible range.
    pub fn is_sane(&self) -> bool {
        let ok = |v: &[f32; 3], limit: f32| v.iter().all(|c| c.is_finite() && c.abs() < limit);
        ok(&self.pos, 100_000.0)
            && ok(&self.vel, 1_000.0)
            && self.heading.is_finite()
            && self.vehicle.as_ref().is_none_or(|v| {
                ok(&v.pos, 100_000.0) && ok(&v.vel, 1_000.0) && ok(&v.rot, 100_000.0) && v.body.is_none_or(|b| b.is_finite() && (-0.5..=1.5).contains(&b))
            })
            && self.aim.as_ref().is_none_or(|a| ok(a, 100_000.0))
            && self.waypoint.as_ref().is_none_or(|w| ok(w, 100_000.0))
            && (-100_000..=100_000).contains(&self.health)
            && (0..=100_000).contains(&self.max_health)
            && self.wanted <= 10
    }
}

/// How the two players play together. The host chooses; a guest plays by
/// the host's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// Your shots and hits hurt the other player.
    pub friendly_fire: bool,
    /// Police stars are shared: if one of you is wanted, both are; one of
    /// you losing them loses them for both.
    pub shared_wanted: bool,
    /// A player about to die goes down instead, and the other can help
    /// them up.
    pub revive: bool,
    /// Money either of you makes is split between you.
    pub share_money: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { friendly_fire: false, shared_wanted: true, revive: true, share_money: false }
    }
}

/// The host's time of day, weather and rules.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorldState {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// The weather blend the host's game reports: from-key, to-key and how far
    /// between them (0 to 1). `None` when it could not be read.
    #[serde(default)]
    pub weather: Option<(u32, u32, f32)>,
    #[serde(default)]
    pub rules: Rules,
}

impl WorldState {
    pub fn is_sane(&self) -> bool {
        self.hour < 24
            && self.minute < 60
            && self.second < 60
            && self.weather.is_none_or(|(_, _, f)| f.is_finite() && (0.0..=1.0).contains(&f))
    }
}

/// Everything sent over the link.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// Guest to host, repeated until answered.
    Hello {
        protocol: u32,
        name: String,
        role: Option<Role>,
        code: String,
        /// The sender's mod version and build, to name both when they differ.
        #[serde(default)]
        version: String,
    },
    /// Host to guest: you are in. `session` names this session in both
    /// players' logs.
    Welcome {
        name: String,
        role: Option<Role>,
        session: u64,
        #[serde(default)]
        version: String,
    },
    /// Host to guest: you are not, and why.
    Reject { reason: String },
    /// Either way, about 20 a second. Carries the sender's role so a change
    /// reaches the other side without a separate message.
    State { seq: u32, role: Option<Role>, state: PlayerState },
    /// Host to guest, once a second.
    World { world: WorldState },
    /// Either way, once a second, so a game on a loading screen is not
    /// taken for gone. `wall` is the sender's clock (Unix ms).
    Ping { id: u32, wall: u64 },
    /// The answer to a ping, with the answerer's clock: the round trip and
    /// how far apart the two PCs' clocks are, for lining up the two logs.
    Pong { id: u32, wall: u64 },
    /// A player marked a moment (a bug seen): it goes in both logs.
    Mark { id: u32, note: String },
    /// With friendly fire: the sender's player hurt the receiver's stand-in
    /// by `amount` health, with `weapon`. Applied where the victim plays.
    Hit { id: u32, amount: i32, weapon: u32 },
    /// The sender helped the receiver, who is down, back up.
    Revive { id: u32 },
    /// The sender made money and gives the receiver `amount` of it.
    Payout { id: u32, amount: i32 },
    /// The sender asks the receiver something they must agree to; the
    /// answer is an [`Msg::Answer`] naming `id`.
    Ask { id: u32, ask: Ask },
    /// The answer to the [`Msg::Ask`] numbered `to`.
    Answer { id: u32, to: u32, yes: bool },
    /// A ping on the map or a quick line.
    Signal { id: u32, signal: Signal },
    /// The sender gives the receiver something.
    Give { id: u32, gift: Gift },
    /// The field test (see [`Test`]).
    Test { id: u32, test: Test },
    /// Hole punching: sent to the other side's address before the link is
    /// up, so each router lets the other's packets in. Ignored on arrival.
    Punch,
    /// Leaving on purpose.
    Bye,
}

pub fn encode(msg: &Msg) -> Vec<u8> {
    serde_json::to_vec(msg).unwrap_or_default()
}

/// `None` for anything that is not one well-formed message.
pub fn decode(bytes: &[u8]) -> Option<Msg> {
    if bytes.len() > MAX_PACKET {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

/// A display name fit to show: printable, trimmed, at most [`MAX_NAME`]
/// characters, `Player` if nothing is left.
pub fn clean_name(raw: &str) -> String {
    let name: String = raw.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    let name = name.trim();
    if name.is_empty() { "Player".to_owned() } else { name.to_owned() }
}

/// A session code as compared: trimmed, at most [`MAX_CODE`] characters.
pub fn clean_code(raw: &str) -> String {
    raw.trim().chars().filter(|c| !c.is_control()).take(MAX_CODE).collect()
}

/// This PC's clock, in milliseconds since 1970 (UTC).
pub fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A version string fit to send and show.
pub fn clean_version(raw: &str) -> String {
    raw.trim().chars().filter(|c| !c.is_control()).take(MAX_VERSION).collect()
}

/// A bug-marker note fit to send: printable, at most [`MAX_NOTE`] characters.
pub fn clean_note(raw: &str) -> String {
    raw.trim().chars().filter(|c| !c.is_control()).take(MAX_NOTE).collect()
}

/// The most one payout may be: more is someone's bug.
pub const MAX_PAYOUT: i32 = 10_000_000;
/// The most health one hit may take.
pub const MAX_HIT: i32 = 10_000;

/// Whether sequence number `a` comes after `b`, allowing for wrap-around.
pub fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_wire() {
        let state = PlayerState {
            pos: [1.0, 2.0, 3.0],
            vel: [0.5, 0.0, 0.0],
            heading: 90.0,
            model: 0xfbf1_dae4_1545_b75d,
            vehicle: Some(Vehicle { model: 0x3d45_e1e6_9ec0_9232, seat: -1, doors: 0b101, engine: true, body: Some(0.75), siren: true, ..Default::default() }),
            scene: false,
            dead: false,
            flags: flags::RUNNING | flags::AIMING,
            weapon: 0x362c_337e,
            aim: Some([10.0, 20.0, 3.0]),
            shots: 2,
            health: 150,
            max_health: 200,
            wanted: 3,
            waypoint: Some([-1000.5, 2000.25, 30.0]),
            activity: activity::MISSION,
            armour: 50,
        };
        for msg in [
            Msg::Hello { protocol: PROTOCOL, name: "A".into(), role: Some(Role::Jason), code: "x".into(), version: "0.2.0+1765000000".into() },
            Msg::Welcome { name: "B".into(), role: None, session: u64::MAX, version: "0.2.0".into() },
            Msg::Reject { reason: "no".into() },
            Msg::State { seq: 7, role: Some(Role::Lucia), state },
            Msg::World { world: WorldState { hour: 23, minute: 59, second: 1, weather: Some((1, 2, 0.5)), rules: Rules { friendly_fire: true, ..Rules::default() } } },
            Msg::Ping { id: 3, wall: 1_765_000_000_000 },
            Msg::Pong { id: 3, wall: 1_765_000_000_123 },
            Msg::Mark { id: 1, note: "x".repeat(MAX_NOTE) },
            Msg::Hit { id: 4, amount: 25, weapon: 0x362c_337e },
            Msg::Revive { id: 5 },
            Msg::Payout { id: 6, amount: 1500 },
            Msg::Ask { id: 7, ask: Ask::BringYou { pos: [1.0, 2.0, 3.0] } },
            Msg::Ask { id: 8, ask: Ask::TakeWheel },
            Msg::Answer { id: 9, to: 7, yes: true },
            Msg::Signal { id: 10, signal: Signal::Spot { pos: [-1000.0, 2000.0, 30.5] } },
            Msg::Signal { id: 11, signal: Signal::Line { line: 2 } },
            Msg::Give { id: 12, gift: Gift::Health { amount: 50 } },
            Msg::Give { id: 13, gift: Gift::Weapon { weapon: 0x362c_337e, ammo: 60 } },
            Msg::Test { id: 14, test: Test::Start { steps: 16 } },
            Msg::Test { id: 15, test: Test::Result { n: 3, check: "stand-in moved".into(), outcome: 1, note: "2.1 m of 10".into() } },
            Msg::Punch,
            Msg::Bye,
        ] {
            let bytes = encode(&msg);
            assert!(bytes.len() <= MAX_PACKET, "{msg:?} is too big");
            assert_eq!(decode(&bytes), Some(msg));
        }
    }

    #[test]
    fn a_full_64_bit_model_hash_is_kept_exactly() {
        let state = PlayerState { model: u64::MAX - 1, ..Default::default() };
        let back = decode(&encode(&Msg::State { seq: 1, role: None, state })).unwrap();
        let Msg::State { state, .. } = back else { panic!() };
        assert_eq!(state.model, u64::MAX - 1);
    }

    #[test]
    fn junk_is_not_a_message() {
        assert_eq!(decode(b""), None);
        assert_eq!(decode(b"{\"t\":\"nope\"}"), None);
        assert_eq!(decode(&[0xff; 40]), None);
        assert_eq!(decode(&vec![b' '; MAX_PACKET + 1]), None);
    }

    #[test]
    fn roles_parse_and_pair() {
        assert_eq!(Role::parse(" LUCIA "), Some(Role::Lucia));
        assert_eq!(Role::parse("michael"), None);
        assert_eq!(Role::Jason.other(), Role::Lucia);
    }

    #[test]
    fn names_and_codes_are_cleaned() {
        assert_eq!(clean_name("  \u{7}  "), "Player");
        assert_eq!(clean_name("Ana\nBel"), "AnaBel");
        assert_eq!(clean_name(&"x".repeat(100)).len(), MAX_NAME);
        assert_eq!(clean_code(" abc "), "abc");
    }

    #[test]
    fn sequence_numbers_wrap() {
        assert!(newer(2, 1));
        assert!(!newer(1, 2));
        assert!(!newer(5, 5));
        assert!(newer(0, u32::MAX));
    }

    #[test]
    fn insane_states_are_caught() {
        assert!(PlayerState::default().is_sane());
        assert!(!PlayerState { pos: [f32::NAN, 0.0, 0.0], ..Default::default() }.is_sane());
        assert!(!PlayerState { pos: [1e9, 0.0, 0.0], ..Default::default() }.is_sane());
        assert!(!PlayerState { aim: Some([f32::INFINITY, 0.0, 0.0]), ..Default::default() }.is_sane());
        assert!(!PlayerState { waypoint: Some([0.0, 1e9, 0.0]), ..Default::default() }.is_sane());
        assert!(!PlayerState { wanted: 200, ..Default::default() }.is_sane());
        assert!(!PlayerState { vehicle: Some(Vehicle { body: Some(f32::NAN), ..Default::default() }), ..Default::default() }.is_sane());
        let w = |hour, weather| WorldState { hour, minute: 0, second: 0, weather, rules: Rules::default() };
        assert!(w(1, None).is_sane());
        assert!(!w(24, None).is_sane());
        assert!(!w(1, Some((1, 1, 2.0))).is_sane());
    }

    #[test]
    fn states_and_worlds_without_the_new_fields_still_read() {
        let old = br#"{"t":"state","seq":1,"role":"jason","state":{"pos":[1,2,3],"vel":[0,0,0],"heading":0,"model":5}}"#;
        let Some(Msg::State { state, .. }) = decode(old) else { panic!() };
        assert_eq!((state.flags, state.aim, state.waypoint, state.activity), (0, None, None, activity::FREE));
        let old_hello = br#"{"t":"hello","protocol":3,"name":"A","role":null,"code":""}"#;
        let Some(Msg::Hello { version, .. }) = decode(old_hello) else { panic!() };
        assert_eq!(version, "");
        let old_world = br#"{"t":"world","world":{"hour":1,"minute":2,"second":3}}"#;
        let Some(Msg::World { world }) = decode(old_world) else { panic!() };
        assert_eq!(world.rules, Rules::default());
    }
}
