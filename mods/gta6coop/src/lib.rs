//! gta6coop: story co-op for Larp. One player hosts, the other joins; each
//! plays their own story save, one as Jason and one as Lucia, and sees the
//! other in their world. The guest follows the host's time and weather.
//!
//! Console (F9): `mod coop host`, `mod coop join <address>`, `mod coop
//! leave`, `mod coop role jason|lucia|auto`, `mod coop tp`, `mod coop`
//! for the status. F7 opens the same as a menu.
//!
//! Under ViceHook (VODKA and other larp forks; the file is then
//! `gta6coop.asi`) there is no console: the menu (F1 there; F7 under larp) does all of it, with
//! fields to type the address, name and code into. See `vicehook.rs`.
//!
//! For testing: every game session writes a detailed log (`mod coop log`),
//! F8 (or `mod coop mark <note>`) marks a moment in both players' logs, and
//! `mod coop dump` writes everything the mod knows into it.

mod companion;
mod crowd;
mod debug;
mod feature;
mod fieldtest;
mod follow;
mod hud;
mod partner;
mod logshare;
mod mission_sync;
mod missions;
mod moves;
mod objects;
mod phone;
mod savesync;
mod selftest;
mod share;
mod signals;
mod spectate;
mod story;
mod summary;
mod sync;
mod team;
mod together;
mod vicehook;
mod wheel;
mod world;

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use coop_net::{DEFAULT_PORT, Drive, Event, Me, NetStats, PROTOCOL, PlayerState, Role, Rules, Session, Status, Timing, View, flags};
use larp_mod_api::menu::Menu;
use larp_mod_api::panel::{Panel, Surface};
use larp_mod_api::store::Store;
use larp_mod_api::{Mod, Tone, Vector3, game, larp_mod, vk};

use debug::{Level, dlog};
#[allow(unused_imports)]
use feature::Feature;
use partner::Partner;
use sync::WorldSync;

larp_mod!("gta6coop", main);

/// How often this player's state goes out (about 20 a second).
const SEND_EVERY: Duration = Duration::from_millis(50);
/// How often the role is worked out again from the player's model.
const ROLE_EVERY: Duration = Duration::from_secs(1);
/// How often both players' positions go in the log (at debug).
const SNAPSHOT_EVERY: Duration = Duration::from_secs(1);
/// How often the link's and the frame's numbers go in the log (at debug).
const STATS_EVERY: Duration = Duration::from_secs(5);
/// How often the clock offset goes in the log (always), for merging logs.
const OFFSET_EVERY: Duration = Duration::from_secs(10);
/// Silence from the partner worth a line, well before the link gives up.
const QUIET_AFTER: Duration = Duration::from_secs(2);
/// A key by name (`F1`..`F12`, `Home`, `End`, `Insert`, `Delete`,
/// `PageUp`, `PageDown`, `Pause`, or a letter or digit), and back.
fn key_by_name(name: &str) -> Option<u32> {
    let n = name.trim().to_ascii_lowercase();
    let named = [
        ("home", vk::HOME),
        ("end", vk::END),
        ("insert", vk::INSERT),
        ("delete", vk::DELETE),
        ("pageup", vk::PAGE_UP),
        ("pagedown", vk::PAGE_DOWN),
        ("pause", 0x13),
    ];
    if let Some((_, k)) = named.iter().find(|(w, _)| *w == n) {
        return Some(*k);
    }
    if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()).filter(|f| (1..=12).contains(f)) {
        return Some(vk::F1 + f - 1);
    }
    let mut chars = n.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(vk::key(c)),
        _ => None,
    }
}

fn key_name(key: u32) -> String {
    match key {
        k if (vk::F1..=vk::F12).contains(&k) => format!("F{}", k - vk::F1 + 1),
        vk::HOME => "Home".into(),
        vk::END => "End".into(),
        vk::INSERT => "Insert".into(),
        vk::DELETE => "Delete".into(),
        vk::PAGE_UP => "PageUp".into(),
        vk::PAGE_DOWN => "PageDown".into(),
        0x13 => "Pause".into(),
        k => char::from_u32(k).filter(char::is_ascii_alphanumeric).map_or(format!("key {k:#x}"), String::from),
    }
}

/// The menu and mark keys when `settings.txt` names none. VODKA keeps F5
/// to F10 for itself (F7 its first-person view, F8 the vehicle camera)
/// and Kerosene takes F2-F4, F11 and F12 there, so under ViceHook they are
/// F1 and Home; under larp F7 and F8.
fn default_keys() -> (u32, u32) {
    if vicehook::active() { (vk::F1, vk::HOME) } else { (vk::F7, vk::F8) }
}

/// Who reads the link, and how long the partner may be silent.
///
/// Under ViceHook the game reads it once a frame: a thread of ours would
/// outlive the plugin on hot reload (Insert), and Windows would hang
/// waiting for it in DllMain. The game stops our frames on loading
/// screens (a story load can take over a minute), so the partner is given
/// two minutes before the link gives up.
fn link() -> (Drive, Timing) {
    if vicehook::active() {
        (Drive::Polled, Timing { peer_timeout: Duration::from_secs(120), give_up: Duration::from_secs(120), ..Timing::default() })
    } else {
        (Drive::Thread, Timing::default())
    }
}

/// How long the partner's stand-in waits, frozen, after the link drops,
/// for them to come back (the guest's link keeps trying this long too).
const HOLD_FOR: Duration = Duration::from_secs(120);

/// A field typed into from the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Address,
    Name,
    Code,
    /// Hosting without port forwarding: the friend's address.
    PunchFriend,
    /// Joining without port forwarding: the host's address.
    PunchHost,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Field::Address => "Join: type the host's address",
            Field::Name => "Your name",
            Field::Code => "Session code (empty: none)",
            Field::PunchFriend => "No port forwarding: your friend's public IP",
            Field::PunchHost => "No port forwarding: the host's public IP",
        }
    }

    fn max(self) -> usize {
        match self {
            Field::Address => 80,
            Field::Name => 24,
            Field::Code => 32,
            Field::PunchFriend | Field::PunchHost => 80,
        }
    }

    /// What Enter does with the text.
    fn action(self, text: &str) -> Option<Action> {
        let text = text.trim();
        match self {
            Field::Address if text.is_empty() => None,
            Field::Address => Some(Action::Join { address: text.to_owned(), code: None }),
            Field::Name if text.is_empty() => None,
            Field::Name => Some(Action::Name(text.to_owned())),
            Field::Code => Some(Action::Code(text.to_owned())),
            Field::PunchFriend | Field::PunchHost if text.is_empty() => None,
            Field::PunchFriend => Some(Action::HostPunch { friend: text.to_owned() }),
            Field::PunchHost => Some(Action::JoinPunch { address: text.to_owned() }),
        }
    }
}

/// Text being typed into a field.
#[derive(Clone, Debug, PartialEq)]
struct Typing {
    field: Field,
    text: String,
}

#[derive(Debug, PartialEq)]
enum Edit {
    Going,
    Done,
    Cancelled,
}

/// Applies typed characters: Enter is done, Escape cancels, Backspace
/// takes one back.
fn edit(t: &mut Typing, keys: &[char]) -> Edit {
    for &k in keys {
        match k {
            '\r' => return Edit::Done,
            '\u{1b}' => return Edit::Cancelled,
            '\u{8}' => {
                t.text.pop();
            }
            c if !c.is_control() && t.text.chars().count() < t.field.max() => t.text.push(c),
            _ => {}
        }
    }
    Edit::Going
}

fn show_typing(m: &Mod, t: &Typing) {
    let mut p = Panel::new(46);
    p.title(format!("Story co-op > {}", t.field.label()));
    p.text(format!(" {}_", t.text), Tone::Value);
    p.rule();
    p.text(" Enter ok  Esc cancel  Bksp delete", Tone::Dim);
    m.show_panel(Surface::Menu, &p);
}

/// What is kept between games, in `settings.txt` in the mod's data folder.
#[derive(Clone, Debug, PartialEq)]
struct Settings {
    name: String,
    /// `None`: from the character this game plays.
    role: Option<Role>,
    code: String,
    port: u16,
    last_join: Option<String>,
    world_sync: bool,
    log_level: Level,
    menu_key: u32,
    mark_key: u32,
    /// The rules this player hosts with (a guest plays by the host's).
    friendly_fire: bool,
    shared_wanted: bool,
    revive: bool,
    share_money: bool,
    /// Revive your partner, get into their car.
    interact_key: u32,
    /// Partner on the map, over their head and in the corner panel.
    hud: bool,
    /// The health to go down at (0: at 1 health, or when a hit would kill), and
    /// how long a downed player lasts (s).
    down_health: i32,
    bleed_out_secs: u32,
    /// Pings the spot this player looks at for the partner.
    ping_key: u32,
    /// Watch the partner through a camera while down or dead.
    spectate: bool,
    /// After a cutscene or mission start, offer to jump to the host.
    catch_up: bool,
    /// The car and police car models the field test spawns (0: none saved).
    test_car: u64,
    test_police: u64,
    /// The co-op menu as an app on the game's phone (needs VISE).
    phone_app: bool,
    /// Where the phone's screen is, in thousandths of the window (x, y, w,
    /// h), when set by hand; None: VISE's, made right for the screen's shape.
    phone_screen: Option<[u16; 4]>,
    /// The IDA-only PERSCHAR lookup of the story's companion (companion.rs).
    companion_perschar: companion::Perschar,
    /// On VODKA, ending the guest's own mission scripts (follow.rs).
    follow_strict_vodka: follow::Vodka,
}

/// A setting that can be changed in the game (Settings menu, `mod coop set`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Set {
    Port(u16),
    DownHealth(i32),
    BleedOut(u32),
    Spectate(bool),
    CatchUp(bool),
    PhoneApp(bool),
    PhoneScreen(Option<[u16; 4]>),
    Key(KeyFor, u32),
    CompanionPerschar(companion::Perschar),
    FollowStrictVodka(follow::Vodka),
}

/// Which key a [`Set::Key`] changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyFor {
    Menu,
    Mark,
    Interact,
    Ping,
}

impl KeyFor {
    const ALL: [KeyFor; 4] = [KeyFor::Menu, KeyFor::Mark, KeyFor::Interact, KeyFor::Ping];

    fn name(self) -> &'static str {
        match self {
            KeyFor::Menu => "menu_key",
            KeyFor::Mark => "mark_key",
            KeyFor::Interact => "interact_key",
            KeyFor::Ping => "ping_key",
        }
    }

    fn label(self) -> &'static str {
        match self {
            KeyFor::Menu => "Menu key (after a restart)",
            KeyFor::Mark => "Mark-a-bug key",
            KeyFor::Interact => "Interact key (revive, ride, accept)",
            KeyFor::Ping => "Ping key (look here)",
        }
    }
}

/// Keys offered in the Settings menu; `mod coop set` takes any key name.
const MENU_KEYS: &[&str] = &["F1", "F2", "F3", "F4", "F9", "Home", "End", "Insert", "Delete", "PageUp", "PageDown", "B", "E", "G", "H", "J", "K", "L", "N", "U", "Y", "Z"];

/// `mod coop set <setting> <value>`.
fn parse_set(name: &str, value: &str) -> Result<Set, String> {
    let on = |v: &str| match v.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => Err(format!("{name} on or off")),
    };
    let key = |v: &str| key_by_name(v).ok_or_else(|| format!("{v:?} is not a key: F1-F12, Home, End, Insert, Delete, PageUp, PageDown, Pause, a letter or a digit"));
    Ok(match name.to_ascii_lowercase().as_str() {
        "port" => Set::Port(value.parse::<u16>().ok().filter(|p| *p != 0).ok_or("the port is a number, 1 to 65535")?),
        "down_health" => Set::DownHealth(value.parse::<i32>().ok().filter(|h| (0..=10_000).contains(h)).ok_or("down_health is 0 (at 1 health) to 10000")?),
        "bleed_out" => Set::BleedOut(value.parse::<u32>().ok().filter(|s| (10..=600).contains(s)).ok_or("bleed_out is 10 to 600 seconds")?),
        "spectate" => Set::Spectate(on(value)?),
        "catch_up" => Set::CatchUp(on(value)?),
        "phone_app" => Set::PhoneApp(on(value)?),
        "phone_screen" if value.eq_ignore_ascii_case("auto") => Set::PhoneScreen(None),
        "phone_screen" => Set::PhoneScreen(Some(phone::parse_rect(value).ok_or("phone_screen is auto, or x,y,w,h as fractions of the window (0.705,0.445,0.130,0.485)")?)),
        "companion_perschar" => Set::CompanionPerschar(companion::Perschar::parse(value).ok_or("companion_perschar is off, log or use")?),
        "follow_strict_vodka" => Set::FollowStrictVodka(follow::Vodka::parse(value).ok_or("follow_strict_vodka is off, log, exit or terminate")?),
        n => match KeyFor::ALL.iter().find(|k| k.name() == n) {
            Some(k) => Set::Key(*k, key(value)?),
            None => return Err("set port|down_health|bleed_out|spectate|catch_up|phone_app|phone_screen|companion_perschar|follow_strict_vodka|menu_key|mark_key|interact_key|ping_key <value>".into()),
        },
    })
}

impl Settings {
    fn key(&self, k: KeyFor) -> u32 {
        match k {
            KeyFor::Menu => self.menu_key,
            KeyFor::Mark => self.mark_key,
            KeyFor::Interact => self.interact_key,
            KeyFor::Ping => self.ping_key,
        }
    }

    /// Applies `set`; gives what changed, for the player.
    fn apply(&mut self, set: Set) -> String {
        match set {
            Set::Port(p) => {
                self.port = p;
                format!("you host on UDP port {p} from the next session")
            }
            Set::DownHealth(h) => {
                self.down_health = h;
                if h == 0 { "you go down at 1 health, or when a hit would kill you".into() } else { format!("you go down at {h} health, or when a hit would kill you") }
            }
            Set::BleedOut(s) => {
                self.bleed_out_secs = s;
                format!("a downed player lasts {s} s")
            }
            Set::Spectate(on) => {
                self.spectate = on;
                format!("watching your partner while down: {}", on_off(on))
            }
            Set::CatchUp(on) => {
                self.catch_up = on;
                format!("offer to jump to the host after cutscenes: {}", on_off(on))
            }
            Set::PhoneApp(on) => {
                self.phone_app = on;
                format!("the Co-op app on the phone: {} (needs VISE)", on_off(on))
            }
            Set::PhoneScreen(r) => {
                self.phone_screen = r;
                match r {
                    Some(r) => format!("the Co-op app is drawn at {}", phone::rect_text(r)),
                    None => "the Co-op app is drawn where VISE says the phone's screen is".into(),
                }
            }
            Set::CompanionPerschar(p) => {
                self.companion_perschar = p;
                match p {
                    companion::Perschar::Off => "the story companion's PERSCHAR lookup: off".into(),
                    _ => format!("the story companion's PERSCHAR lookup: {} (IDA-only natives that may crash the game: save first)", p.word()),
                }
            }
            Set::FollowStrictVodka(v) => {
                self.follow_strict_vodka = v;
                format!("as the guest, your own mission scripts the host isn't running: {}{}", v.describe(), if v == follow::Vodka::Terminate { " (save first)" } else { "" })
            }
            Set::Key(k, code) => {
                match k {
                    KeyFor::Menu => self.menu_key = code,
                    KeyFor::Mark => self.mark_key = code,
                    KeyFor::Interact => self.interact_key = code,
                    KeyFor::Ping => self.ping_key = code,
                }
                format!("{} is now {}{}", k.name(), key_name(code), if k == KeyFor::Menu { " (after the game restarts)" } else { "" })
            }
        }
    }
}

/// One of the host's rules, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    FriendlyFire,
    Wanted,
    Revive,
    Money,
}

impl Rule {
    fn parse(word: &str) -> Option<Rule> {
        match word.to_ascii_lowercase().as_str() {
            "ff" | "friendlyfire" | "friendly-fire" => Some(Rule::FriendlyFire),
            "wanted" | "police" => Some(Rule::Wanted),
            "revive" | "down" => Some(Rule::Revive),
            "money" | "cash" => Some(Rule::Money),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Rule::FriendlyFire => "friendly fire",
            Rule::Wanted => "shared wanted level",
            Rule::Revive => "revive instead of dying",
            Rule::Money => "shared money",
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn describe_rules(r: Rules) -> String {
    format!("friendly fire {}, shared wanted {}, revive {}, shared money {}", on_off(r.friendly_fire), on_off(r.shared_wanted), on_off(r.revive), on_off(r.share_money))
}

/// The rules in play: the host's own, or what the host sent.
fn rules_now(c: &Coop, view: &View) -> Rules {
    if view.hosting || c.session.is_none() {
        c.settings.rules()
    } else {
        view.partner.as_ref().and_then(|p| p.world.as_ref()).map(|w| w.rules).unwrap_or_default()
    }
}

fn role_word(role: Option<Role>) -> &'static str {
    match role {
        None => "auto",
        Some(Role::Jason) => "jason",
        Some(Role::Lucia) => "lucia",
    }
}

impl Settings {
    fn load(m: &Mod) -> Settings {
        let s = Store::open(m, "settings");
        Settings {
            name: s.get("name").map(coop_net::clean_name).unwrap_or_else(|| "Player".into()),
            role: s.get("role").and_then(Role::parse),
            code: s.get("code").map(coop_net::clean_code).unwrap_or_default(),
            port: s.get_parsed("port").filter(|p| *p != 0).unwrap_or(DEFAULT_PORT),
            last_join: s.get("last_join").map(str::to_owned).filter(|a| !a.is_empty()),
            world_sync: s.get_parsed("world_sync").unwrap_or(true),
            log_level: s.get("log_level").and_then(Level::parse).unwrap_or(Level::Debug),
            menu_key: s.get("menu_key").and_then(key_by_name).unwrap_or(default_keys().0),
            mark_key: s.get("mark_key").and_then(key_by_name).unwrap_or(default_keys().1),
            friendly_fire: s.get_parsed("friendly_fire").unwrap_or(Rules::default().friendly_fire),
            shared_wanted: s.get_parsed("shared_wanted").unwrap_or(Rules::default().shared_wanted),
            revive: s.get_parsed("revive").unwrap_or(Rules::default().revive),
            share_money: s.get_parsed("share_money").unwrap_or(Rules::default().share_money),
            interact_key: s.get("interact_key").and_then(key_by_name).unwrap_or(vk::key('h')),
            hud: s.get_parsed("hud").unwrap_or(true),
            down_health: s.get_parsed::<i32>("down_health").unwrap_or(0).clamp(0, 10_000),
            bleed_out_secs: s.get_parsed::<u32>("bleed_out").unwrap_or(team::BLEED_OUT.as_secs() as u32).clamp(10, 600),
            ping_key: s.get("ping_key").and_then(key_by_name).unwrap_or(vk::key('j')),
            spectate: s.get_parsed("spectate").unwrap_or(true),
            catch_up: s.get_parsed("catch_up").unwrap_or(true),
            test_car: s.get("test_car").and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok()).unwrap_or(0),
            test_police: s.get("test_police").and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok()).unwrap_or(0),
            phone_app: s.get_parsed("phone_app").unwrap_or(true),
            phone_screen: s.get("phone_screen").and_then(phone::parse_rect),
            companion_perschar: s.get("companion_perschar").and_then(companion::Perschar::parse).unwrap_or_default(),
            follow_strict_vodka: s.get("follow_strict_vodka").and_then(follow::Vodka::parse).unwrap_or_default(),
        }
    }

    fn rules(&self) -> Rules {
        Rules { friendly_fire: self.friendly_fire, shared_wanted: self.shared_wanted, revive: self.revive, share_money: self.share_money }
    }

    fn set_rule(&mut self, rule: Rule, on: bool) {
        match rule {
            Rule::FriendlyFire => self.friendly_fire = on,
            Rule::Wanted => self.shared_wanted = on,
            Rule::Revive => self.revive = on,
            Rule::Money => self.share_money = on,
        }
    }

    fn save(&self, m: &Mod) {
        let mut s = Store::open(m, "settings");
        s.set("name", &self.name);
        s.set("role", role_word(self.role));
        s.set("code", &self.code);
        s.set("port", self.port);
        s.set("last_join", self.last_join.clone().unwrap_or_default());
        s.set("world_sync", self.world_sync);
        s.set("log_level", self.log_level.name());
        s.set("menu_key", key_name(self.menu_key));
        s.set("mark_key", key_name(self.mark_key));
        s.set("friendly_fire", self.friendly_fire);
        s.set("shared_wanted", self.shared_wanted);
        s.set("revive", self.revive);
        s.set("share_money", self.share_money);
        s.set("interact_key", key_name(self.interact_key));
        s.set("hud", self.hud);
        s.set("down_health", self.down_health);
        s.set("bleed_out", self.bleed_out_secs);
        s.set("ping_key", key_name(self.ping_key));
        s.set("spectate", self.spectate);
        s.set("catch_up", self.catch_up);
        s.set("test_car", format!("{:016x}", self.test_car));
        s.set("test_police", format!("{:016x}", self.test_police));
        s.set("phone_app", self.phone_app);
        match self.phone_screen {
            Some(r) => s.set("phone_screen", phone::rect_text(r)),
            None => s.remove("phone_screen"),
        }
        s.set("companion_perschar", self.companion_perschar.word());
        s.set("follow_strict_vodka", self.follow_strict_vodka.word());
        if let Err(e) = s.save() {
            dlog!(Warn, "mod", "settings not saved: {e}");
        }
    }

    /// For the log. The session code itself is left out.
    fn describe(&self) -> String {
        format!(
            "name {:?}, role {}, session code {}, port {}, last join {:?}, follow host world {}, log level {}, menu key {}, mark key {}, interact key {}, ping key {}, hud {}, down at {} health, bleed out {} s, spectate {}, catch up {}, phone app {}, phone screen {}, companion_perschar {}, follow_strict_vodka {}; rules when hosting: {}",
            self.name,
            role_word(self.role),
            if self.code.is_empty() { "none" } else { "set" },
            self.port,
            self.last_join,
            self.world_sync,
            self.log_level.name(),
            key_name(self.menu_key),
            key_name(self.mark_key),
            key_name(self.interact_key),
            key_name(self.ping_key),
            on_off(self.hud),
            if self.down_health > 0 { self.down_health.to_string() } else { "1 (auto)".into() },
            self.bleed_out_secs,
            on_off(self.spectate),
            on_off(self.catch_up),
            on_off(self.phone_app),
            self.phone_screen.map_or_else(|| "auto".into(), phone::rect_text),
            self.companion_perschar.word(),
            self.follow_strict_vodka.word(),
            describe_rules(self.rules())
        )
    }
}

/// What a player is doing, to log when it changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen {
    model: u64,
    vehicle: Option<(u64, i8)>,
    scene: bool,
    dead: bool,
}

impl Seen {
    fn of(s: &PlayerState) -> Seen {
        Seen { model: s.model, vehicle: s.vehicle.as_ref().map(|v| (v.model, v.seat)), scene: s.scene, dead: s.dead }
    }
}

/// Logs what changed between `was` and `now` for `who`.
fn note_changes(who: &str, was: &mut Option<Seen>, now: Option<Seen>) {
    match (*was, now) {
        (None, Some(n)) => dlog!(Info, "state", "{who}: model {:016x}, vehicle {:?}, cutscene {}, dead {}", n.model, n.vehicle, n.scene, n.dead),
        (Some(_), None) => dlog!(Info, "state", "{who}: no longer in the world"),
        (Some(o), Some(n)) => {
            if o.model != n.model {
                dlog!(Info, "state", "{who}: model {:016x} -> {:016x}", o.model, n.model);
            }
            if o.vehicle != n.vehicle {
                match (o.vehicle, n.vehicle) {
                    (None, Some((model, seat))) => dlog!(Info, "state", "{who}: got into vehicle {model:016x}, seat {seat}"),
                    (Some(_), None) => dlog!(Info, "state", "{who}: on foot"),
                    (_, Some((model, seat))) => dlog!(Info, "state", "{who}: now vehicle {model:016x}, seat {seat}"),
                    _ => {}
                }
            }
            if o.scene != n.scene {
                dlog!(Info, "state", "{who}: {}", if n.scene { "cutscene or fade started" } else { "cutscene or fade over" });
            }
            if o.dead != n.dead {
                dlog!(Info, "state", "{who}: {}", if n.dead { "died" } else { "alive again" });
            }
        }
        (None, None) => {}
    }
    *was = now;
}

/// Frame timing: how often the game ticks the mod, and how long the mod's
/// own work takes.
#[derive(Default)]
struct Perf {
    last_tick: Option<Instant>,
    ticks: u32,
    gap_sum_ms: f64,
    gap_max_ms: f32,
    work_sum_ms: f64,
    work_max_ms: f32,
    last_slow: Option<Instant>,
}

impl Perf {
    fn tick(&mut self) {
        if let Some(t) = self.last_tick {
            let gap = t.elapsed().as_secs_f32() * 1000.0;
            if gap > 1000.0 {
                dlog!(Info, "perf", "no tick for {:.1} s (a loading screen, the pause menu or a freeze)", gap / 1000.0);
            } else if gap > 250.0 {
                dlog!(Debug, "perf", "hitch: {gap:.0} ms between ticks");
            }
            self.ticks += 1;
            self.gap_sum_ms += f64::from(gap);
            self.gap_max_ms = self.gap_max_ms.max(gap);
        }
        self.last_tick = Some(Instant::now());
    }

    fn work(&mut self, ms: f32) {
        self.work_sum_ms += f64::from(ms);
        self.work_max_ms = self.work_max_ms.max(ms);
        if ms > 10.0 && self.last_slow.is_none_or(|t| t.elapsed() > STATS_EVERY) {
            self.last_slow = Some(Instant::now());
            dlog!(Debug, "perf", "slow tick: the mod's own work took {ms:.1} ms");
        }
    }

    /// The numbers since the last report, and starts again.
    fn report(&mut self) -> String {
        let n = f64::from(self.ticks.max(1));
        let line = format!(
            "{} ticks, {:.1} ms apart on average (worst {:.0} ms); mod work {:.2} ms average, worst {:.1} ms",
            self.ticks,
            self.gap_sum_ms / n,
            self.gap_max_ms,
            self.work_sum_ms / n,
            self.work_max_ms
        );
        *self = Perf { last_tick: self.last_tick, last_slow: self.last_slow, ..Perf::default() };
        line
    }
}

struct Coop {
    settings: Settings,
    session: Option<Session>,
    session_started: Option<Instant>,
    partner: Partner,
    world: WorldSync,
    latch: sync::Latch,
    team: team::Team,
    hud: hud::Hud,
    /// The rules last seen in play, to log when they change.
    rules_seen: Option<Rules>,
    selftest: Option<selftest::SelfTest>,
    /// Getting together, spectating, story, signals, gifts, driver swap.
    features: feature::Features,
    last_send: Option<Instant>,
    last_role_check: Option<Instant>,
    /// The role this game plays now (chosen, or from its model).
    role: Option<Role>,
    /// The same-role warning has been shown for this pairing.
    warned_same_role: bool,
    // What the log needs.
    natives_checked: bool,
    marks: u32,
    perf: Perf,
    last_snapshot: Option<Instant>,
    last_stats: Option<Instant>,
    last_offset: Option<Instant>,
    stats_before: NetStats,
    /// This player's latest sample.
    me_state: Option<PlayerState>,
    me_seen: Option<Seen>,
    them_seen: Option<Seen>,
    had_player: Option<bool>,
    local_scene: bool,
    /// The partner has been quiet since then.
    quiet_since: Option<Instant>,
    /// The partner's name, as last heard (for the summary).
    partner_name: String,
    /// The log's error and warning counts when the session started.
    counts_at_start: [u64; 5],
    /// When the link dropped with the stand-in kept waiting (see `HOLD_FOR`).
    held_since: Option<Instant>,
    field: fieldtest::FieldTest,
    /// The field test pressed the interact key: counts next frame.
    press_interact: bool,
    /// Last look for a police car to save for the field test.
    police_look: Option<Instant>,
    /// The menu as an app on the game's phone (with VISE).
    phone: phone::Phone,
}

static COOP: Mutex<Option<Coop>> = Mutex::new(None);

fn coop() -> MutexGuard<'static, Option<Coop>> {
    COOP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Something asked for from the menu or the console.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Host { port: Option<u16>, code: Option<String> },
    Join { address: String, code: Option<String> },
    /// Host with hole punching towards the friend's address (no port
    /// forwarding needed when their router plays along).
    HostPunch { friend: String },
    /// Join from the default port, so the host's punches reach this end.
    JoinPunch { address: String },
    Leave,
    Role(Option<Role>),
    Name(String),
    Code(String),
    WorldSync(bool),
    Rule(Rule, bool),
    Hud(bool),
    ResetMe,
    SelfTest,
    /// The two-player field test (see `fieldtest.rs`).
    FieldTest,
    FieldTestStop,
    /// Saves the model of the car you sit in for the field test (police: true for the police car).
    FieldTestLearn { police: bool },
    GoToPartner,
    /// Words for one of the features (see `feature.rs`).
    Feature(Vec<String>),
    /// A setting changed from the Settings menu or `mod coop set`.
    Set(Set),
    Status,
    LogInfo,
    LogLevel(Level),
    LogTail(usize),
    LogNew,
    Mark(String),
    Dump,
}

fn main(m: Mod) {
    let settings = Settings::load(&m);
    let path = debug::open(&m, settings.log_level);
    debug::install_panic_hook();
    let c = Coop {
        settings,
        session: None,
        session_started: None,
        partner: Partner::default(),
        world: WorldSync::default(),
        latch: sync::Latch::default(),
        team: team::Team::default(),
        hud: hud::Hud::default(),
        rules_seen: None,
        selftest: None,
        features: feature::Features::default(),
        last_send: None,
        last_role_check: None,
        role: None,
        warned_same_role: false,
        natives_checked: false,
        marks: 0,
        perf: Perf::default(),
        last_snapshot: None,
        last_stats: None,
        last_offset: None,
        stats_before: NetStats::default(),
        me_state: None,
        me_seen: None,
        them_seen: None,
        had_player: None,
        local_scene: false,
        quiet_since: None,
        partner_name: String::new(),
        counts_at_start: [0; 5],
        held_since: None,
        field: fieldtest::FieldTest::default(),
        press_interact: false,
        police_look: None,
        phone: phone::Phone::default(),
    };
    header(&m, &c);
    let menu_key = c.settings.menu_key;
    *coop() = Some(c);
    m.log(&format!(
        "gta6coop loaded: {} for the menu{}. Log: {}",
        key_name(menu_key),
        if vicehook::active() { "" } else { ", or `mod coop` in the console" },
        path.map_or_else(|| "(none: see above)".into(), |p| p.display().to_string())
    ));

    let t = m.clone();
    let mut menu = Menu::new("Story co-op").key(menu_key).width(46);
    let mut typing = None;
    m.on_tick(move || tick(&t, &mut menu, &mut typing));

    let c = m.clone();
    m.on_command("coop", move |args| {
        let reply = match parse_command(args) {
            Ok(action) => run(&c, action),
            Err(usage) => Err(usage),
        };
        match &reply {
            Ok(text) => dlog!(Info, "command", "`mod coop {}` -> {}", args.trim(), text.lines().next().unwrap_or("")),
            Err(text) => dlog!(Info, "command", "`mod coop {}` refused: {text}", args.trim()),
        }
        match reply {
            Ok(text) => text.lines().for_each(|l| c.reply(l)),
            Err(text) => c.reply(&format!("coop: {text}")),
        }
    });

    let u = m.clone();
    m.on_unload(move || {
        dlog!(Info, "mod", "unloading (the game is closing, or a new build was copied in)");
        if let Some(mut c) = coop().take() {
            c.phone.unload();
            end_session(&u, &mut c, "the mod unloaded");
        }
        debug::close("the mod unloaded");
        debug::remove_panic_hook();
    });
}

/// The first lines of a log: what runs, where, with what settings.
fn header(m: &Mod, c: &Coop) {
    let build = env!("COOP_BUILD_UNIX").parse::<u64>().unwrap_or(0) * 1000;
    dlog!(Info, "mod", "gta6coop {} (protocol {PROTOCOL}), built {}", env!("CARGO_PKG_VERSION"), debug::utc(build));
    dlog!(Info, "mod", "this PC's clock {}, {} {}, process {}", debug::utc(debug::unix_ms()), std::env::consts::OS, std::env::consts::ARCH, std::process::id());
    match vicehook::describe() {
        Some(host) => dlog!(Info, "mod", "running as a ViceHook plugin: {host}; the link is read each frame"),
        None => dlog!(Info, "mod", "running as a larp mod (larp-mod-api {})", larp_mod_api::VERSION),
    }
    dlog!(Info, "mod", "data folder {}", m.data_dir().display());
    dlog!(Info, "mod", "settings: {}", c.settings.describe());
    dlog!(Info, "mod", "log level {}; {} opens the menu, {} marks a moment in both players' logs", debug::level().name(), key_name(c.settings.menu_key), key_name(c.settings.mark_key));
}

/// This build: the package version and when it was built, sent in the
/// handshake so two different builds are named when they meet.
fn version() -> String {
    format!("{}+{}", env!("CARGO_PKG_VERSION"), env!("COOP_BUILD_UNIX"))
}

/// The first words of the built-in commands; any other first word goes to
/// the features.
const BUILT_IN: &[&str] = &["fieldtest", "field-test", "punch", "set", "status", "host", "join", "leave", "role", "name", "code", "sync", "rule", "hud", "reset", "unstick", "selftest", "self-test", "test", "tp", "mark", "dump", "log"];

const USAGE: &str = "mod coop [status | set <setting> <value> | punch host <friend ip> | punch join <host ip> | bring | accept | decline | catchup | ping | say <n> | give health|ammo|weapon | wheel | switch | spectate on|off | host [port] [code] | join <address[:port]> [code] | leave | role jason|lucia|auto | name <name> | code <code>|none | sync on|off | rule ff|wanted|revive|money on|off | hud on|off | reset | selftest | fieldtest [stop | learn car|police] | missions [status|now|list|tag <hex> mission|ambient|unknown [name]|name <hex> <name>] | companion [status|off|watch|drive|probe] | objects [status|on|off|booms on|off|spawn on|off] | tp | mark [note] | dump | log [level <error|warn|info|debug|trace> | tail [lines] | new | send [last|current]]]";

fn parse_command(args: &str) -> Result<Action, String> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let usage = || USAGE.to_owned();
    let port = |p: &str| p.parse::<u16>().map_err(|_| "the port is a number, 1 to 65535".to_owned());
    Ok(match words.as_slice() {
        [] | ["status"] => Action::Status,
        ["host"] => Action::Host { port: None, code: None },
        ["host", p] => Action::Host { port: Some(port(p)?), code: None },
        ["host", p, code] => Action::Host { port: Some(port(p)?), code: Some((*code).to_owned()) },
        ["join", address] => Action::Join { address: (*address).to_owned(), code: None },
        ["join", address, code] => Action::Join { address: (*address).to_owned(), code: Some((*code).to_owned()) },
        ["punch", "host", friend] => Action::HostPunch { friend: (*friend).to_owned() },
        ["punch", "join", address] => Action::JoinPunch { address: (*address).to_owned() },
        ["punch", ..] => return Err("punch host <your friend's IP> | punch join <the host's IP>: both of you at the same time, no port forwarding".into()),
        ["leave"] => Action::Leave,
        ["role", "auto"] => Action::Role(None),
        ["role", who] => Action::Role(Some(Role::parse(who).ok_or_else(|| "role jason, lucia or auto".to_owned())?)),
        ["name", rest @ ..] if !rest.is_empty() => Action::Name(rest.join(" ")),
        ["code", "none"] => Action::Code(String::new()),
        ["code", code] => Action::Code((*code).to_owned()),
        ["sync", "on"] => Action::WorldSync(true),
        ["sync", "off"] => Action::WorldSync(false),
        ["rule", which, on @ ("on" | "off")] => Action::Rule(Rule::parse(which).ok_or_else(|| "rule ff, wanted, revive or money".to_owned())?, *on == "on"),
        ["hud", on @ ("on" | "off")] => Action::Hud(*on == "on"),
        ["reset" | "unstick"] => Action::ResetMe,
        ["selftest" | "self-test" | "test"] => Action::SelfTest,
        ["fieldtest" | "field-test"] => Action::FieldTest,
        ["fieldtest" | "field-test", "stop"] => Action::FieldTestStop,
        ["fieldtest" | "field-test", "learn", "car"] => Action::FieldTestLearn { police: false },
        ["fieldtest" | "field-test", "learn", "police"] => Action::FieldTestLearn { police: true },
        ["fieldtest" | "field-test", ..] => return Err("fieldtest | fieldtest stop | fieldtest learn car|police".into()),
        ["tp"] => Action::GoToPartner,
        ["mark", rest @ ..] => Action::Mark(rest.join(" ")),
        ["dump"] => Action::Dump,
        ["log", "send", ..] => Action::Feature(words.iter().map(|w| (*w).to_owned()).collect()),
        ["log"] => Action::LogInfo,
        ["log", "level", l] => Action::LogLevel(Level::parse(l).ok_or_else(|| "log level error, warn, info, debug or trace".to_owned())?),
        ["log", "tail"] => Action::LogTail(20),
        ["log", "tail", n] => Action::LogTail(n.parse().map_err(|_| "log tail <number of lines>".to_owned())?),
        ["log", "new"] => Action::LogNew,
        ["set", name, value] => Action::Set(parse_set(name, value)?),
        ["set", ..] => return Err(parse_set("", "").unwrap_err()),
        [first, ..] if !BUILT_IN.contains(&first.to_ascii_lowercase().as_str()) => Action::Feature(words.iter().map(|w| (*w).to_owned()).collect()),
        _ => return Err(usage()),
    })
}

/// `host`, `host:port`, `1.2.3.4`, `1.2.3.4:port` or `[::1]:port`, with
/// `default_port` where none is given. Names are looked up.
fn parse_address(text: &str, default_port: u16) -> Result<SocketAddr, String> {
    let text = text.trim();
    if let Ok(a) = text.parse::<SocketAddr>() {
        return Ok(a);
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, default_port));
    }
    let found = if text.contains(':') { text.to_socket_addrs() } else { (text, default_port).to_socket_addrs() };
    let mut found = found.map_err(|e| format!("can't find {text}: {e}"))?;
    // Prefer IPv4: the host listens on IPv4.
    let all: Vec<SocketAddr> = found.by_ref().collect();
    all.iter().find(|a| a.is_ipv4()).or(all.first()).copied().ok_or_else(|| format!("can't find {text}"))
}

fn status_line(c: &Coop) -> String {
    let me = format!("you: {} as {}", c.settings.name, c.role.map_or("(not Jason or Lucia yet)", Role::name));
    let Some(s) = &c.session else {
        return format!("not in a session; {me}. `mod coop host` or `mod coop join <address>`");
    };
    let v = s.view();
    let link = match &v.status {
        Status::Waiting => format!("hosting on UDP port {}, waiting for your partner", v.port),
        Status::Connecting => "joining...".to_owned(),
        Status::Connected => {
            let p = v.partner.as_ref();
            let name = p.map_or("?", |p| p.name.as_str());
            let role = p.and_then(|p| p.role).map_or("someone", Role::name);
            let rtt = s.stats().rtt_avg_ms.map_or(String::new(), |r| format!(", ping {r:.0} ms"));
            format!("{} with {name} ({role}){rtt}", if v.hosting { "hosting" } else { "joined" })
        }
        Status::Closed(why) => format!("ended: {why}"),
    };
    format!("{link}; {me}")
}

fn run(m: &Mod, action: Action) -> Result<String, String> {
    let mut guard = coop();
    let c = guard.as_mut().ok_or("not loaded")?;
    match action {
        Action::Status => Ok(status_line(c)),
        Action::Host { port, code } => {
            end_session(m, c, "a new session was started");
            if let Some(port) = port {
                c.settings.port = port;
            }
            if let Some(code) = code {
                c.settings.code = coop_net::clean_code(&code);
            }
            c.settings.save(m);
            let me = Me { name: c.settings.name.clone(), role: c.role, code: c.settings.code.clone(), version: version() };
            let (drive, timing) = link();
            let s = Session::host_on(c.settings.port, me, timing, drive).map_err(|e| {
                dlog!(Warn, "net", "can't listen on UDP port {}: {e} ({:?})", c.settings.port, e.kind());
                format!("can't listen on UDP port {}: {e}", c.settings.port)
            })?;
            let port = s.port();
            dlog!(Info, "net", "hosting on UDP port {port} as {} ({:?}), session code {}", c.settings.name, c.role, if c.settings.code.is_empty() { "none" } else { "set" });
            start_session(c, s);
            Ok(format!(
                "hosting on UDP port {port}{}. Your partner joins with `mod coop join <your address>{}`. Over the internet, forward UDP {port} on your router.",
                if c.settings.code.is_empty() { String::new() } else { format!(" (code {})", c.settings.code) },
                if port == DEFAULT_PORT { String::new() } else { format!(":{port}") },
            ))
        }
        Action::Join { address, code } => {
            let addr = parse_address(&address, DEFAULT_PORT).inspect_err(|e| dlog!(Warn, "net", "join {address:?}: {e}"))?;
            end_session(m, c, "a new session was started");
            if let Some(code) = code {
                c.settings.code = coop_net::clean_code(&code);
            }
            c.settings.last_join = Some(address.clone());
            c.settings.save(m);
            let me = Me { name: c.settings.name.clone(), role: c.role, code: c.settings.code.clone(), version: version() };
            let (drive, timing) = link();
            let s = Session::join_on(addr, me, timing, drive).map_err(|e| {
                dlog!(Warn, "net", "can't open a UDP socket: {e} ({:?})", e.kind());
                format!("can't open a UDP socket: {e}")
            })?;
            dlog!(Info, "net", "joining {addr} ({address:?}) as {} ({:?}) from local UDP port {}", c.settings.name, c.role, s.port());
            start_session(c, s);
            Ok(format!("joining {addr}..."))
        }
        Action::HostPunch { friend } => {
            let peer = parse_address(&friend, DEFAULT_PORT).inspect_err(|e| dlog!(Warn, "net", "punch host {friend:?}: {e}"))?;
            end_session(m, c, "a new session was started");
            let me = Me { name: c.settings.name.clone(), role: c.role, code: c.settings.code.clone(), version: version() };
            let (drive, timing) = link();
            let s = Session::host_punch(c.settings.port, me, timing, drive, peer).map_err(|e| {
                dlog!(Warn, "net", "can't listen on UDP port {}: {e} ({:?})", c.settings.port, e.kind());
                format!("can't listen on UDP port {}: {e}", c.settings.port)
            })?;
            dlog!(Info, "net", "hosting on UDP port {} with hole punching towards the friend (address kept out of the log)", s.port());
            start_session(c, s);
            Ok("hosting without port forwarding: your friend picks \"Join without port forwarding\" with your public IP, now".into())
        }
        Action::JoinPunch { address } => {
            let addr = parse_address(&address, DEFAULT_PORT).inspect_err(|e| dlog!(Warn, "net", "punch join: {e}"))?;
            end_session(m, c, "a new session was started");
            c.settings.last_join = Some(address.clone());
            c.settings.save(m);
            let me = Me { name: c.settings.name.clone(), role: c.role, code: c.settings.code.clone(), version: version() };
            let (drive, timing) = link();
            let s = Session::join_punch(addr, DEFAULT_PORT, me, timing, drive).map_err(|e| {
                dlog!(Warn, "net", "can't open a UDP socket: {e} ({:?})", e.kind());
                format!("can't open a UDP socket: {e}")
            })?;
            dlog!(Info, "net", "joining with hole punching from local UDP port {}", s.port());
            start_session(c, s);
            Ok(format!("joining {addr} without port forwarding..."))
        }
        Action::Leave => {
            if c.session.is_none() {
                return Ok("not in a session".into());
            }
            end_session(m, c, "you left");
            Ok("left the session".into())
        }
        Action::Role(role) => {
            c.settings.role = role;
            c.settings.save(m);
            c.last_role_check = None;
            Ok(match role {
                Some(r) => format!("you play {} from now on", r.name()),
                None => "your role follows the character your story save plays".into(),
            })
        }
        Action::Name(name) => {
            c.settings.name = coop_net::clean_name(&name);
            c.settings.save(m);
            Ok(format!("your name is {} (used from the next session)", c.settings.name))
        }
        Action::Code(code) => {
            c.settings.code = coop_net::clean_code(&code);
            c.settings.save(m);
            Ok(if c.settings.code.is_empty() { "no session code".into() } else { format!("session code {} (used from the next session)", c.settings.code) })
        }
        Action::WorldSync(on) => {
            c.settings.world_sync = on;
            c.settings.save(m);
            if !on {
                c.world.release(m);
            }
            Ok(if on { "as a guest you follow the host's time and weather" } else { "you keep your own time and weather" }.into())
        }
        Action::Rule(rule, on) => {
            c.settings.set_rule(rule, on);
            c.settings.save(m);
            let guest = c.session.as_ref().is_some_and(|s| !s.view().hosting);
            dlog!(Info, "rules", "{} {} (as host){}", rule.name(), on_off(on), if guest { "; a guest now: the host's rules count" } else { "" });
            Ok(format!("{} {}{}", rule.name(), on_off(on), if guest { " when you host (the host's rules count now)" } else { "" }))
        }
        Action::Hud(on) => {
            c.settings.hud = on;
            c.settings.save(m);
            if !on {
                c.hud.clear(m);
            }
            Ok(format!("partner on the map and screen: {}", on_off(on)))
        }
        Action::ResetMe => {
            let me = game::player_ped(m).ok_or("you are not in the world yet")?;
            // A spectator camera left on would hold the view.
            c.features.spectate.reset(m, Some(me));
            Ok(c.team.reset_player(m, me))
        }
        Action::SelfTest => {
            if c.selftest.is_some() {
                return Err("the self-test is already running".into());
            }
            // Its results take the corner panel for a while.
            c.hud.clear(m);
            c.selftest = Some(selftest::SelfTest::default());
            dlog!(Info, "selftest", "asked for");
            Ok("self-test running: results top right in a few seconds".into())
        }
        Action::FieldTest => {
            let session = c.session.as_ref().ok_or("start a session first: the field test needs your partner")?;
            let view = session.view();
            if !view.hosting {
                return Err("the host starts the field test".into());
            }
            if view.status != Status::Connected || view.partner.as_ref().and_then(|p| p.state.as_ref()).is_none() {
                return Err("your partner isn't connected yet".into());
            }
            let me = game::player_ped(m).ok_or("you are not in the world yet")?;
            if world::vehicle_of(m, me).is_some() || c.team.downed() {
                return Err("get out of the car and up on your feet first".into());
            }
            c.hud.clear(m);
            c.field.start(m, session, me, c.settings.test_car, c.settings.test_police)
        }
        Action::FieldTestStop => {
            if !c.field.running() {
                return Err("the field test isn't running".into());
            }
            c.field.stop(m, c.session.as_ref(), "stopped by you");
            Ok("field test stopped".into())
        }
        Action::FieldTestLearn { police } => {
            let me = game::player_ped(m).ok_or("you are not in the world yet")?;
            let car = world::vehicle_of(m, me).ok_or(if police { "sit in a police car first" } else { "sit in a car first" })?;
            let model = world::model_of(m, car).filter(|m| *m != 0).ok_or("this car's model can't be read")?;
            if police {
                c.settings.test_police = model;
            } else {
                c.settings.test_car = model;
            }
            c.settings.save(m);
            dlog!(Info, "fieldtest", "saved {} model {model:016x}", if police { "police car" } else { "car" });
            Ok(format!("saved: the field test spawns this {} ({model:016x})", if police { "police car" } else { "car" }))
        }
        Action::GoToPartner => {
            let r = go_to_partner(m, c);
            match &r {
                Ok(t) => dlog!(Info, "tp", "{t}"),
                Err(t) => dlog!(Info, "tp", "not moved: {t}"),
            }
            r
        }
        Action::LogInfo => Ok(format!(
            "log: {}\nlevel {} (mod coop log level <error|warn|info|debug|trace>)\n{}",
            debug::path().map_or_else(|| "(no file)".into(), |p| p.display().to_string()),
            debug::level().name(),
            debug::summary()
        )),
        Action::LogLevel(level) => {
            debug::set_level(level);
            c.settings.log_level = level;
            c.settings.save(m);
            dlog!(Info, "log", "log level now {}", level.name());
            Ok(format!("log level {}", level.name()))
        }
        Action::LogTail(n) => {
            let lines = debug::recent(n.clamp(1, 200));
            Ok(if lines.is_empty() { "(nothing logged yet)".into() } else { lines.join("\n") })
        }
        Action::LogNew => {
            debug::close("a new log was asked for");
            let path = debug::open(m, c.settings.log_level);
            header(m, c);
            dlog!(Info, "log", "started on request; {}", status_line(c));
            Ok(format!("new log: {}", path.map_or_else(|| "(no file)".into(), |p| p.display().to_string())))
        }
        Action::Mark(note) => Ok(mark(m, c, &note)),
        Action::Set(set) => {
            let text = c.settings.apply(set);
            c.settings.save(m);
            dlog!(Info, "settings", "{set:?}: {text}");
            Ok(text)
        }
        Action::Feature(words) => {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            c.features.all().into_iter().find_map(|f| f.command(&words)).unwrap_or_else(|| Err(USAGE.to_owned()))
        }
        Action::Dump => {
            let d = dump(m, c);
            dlog!(Info, "dump", "asked for:\n{d}");
            Ok(d)
        }
    }
}

fn start_session(c: &mut Coop, s: Session) {
    c.session = Some(s);
    c.counts_at_start = debug::counts();
    c.session_started = Some(Instant::now());
    c.stats_before = NetStats::default();
    c.last_stats = Some(Instant::now());
    c.last_offset = None;
    c.them_seen = None;
    c.quiet_since = None;
}

fn end_session(m: &Mod, c: &mut Coop, why: &str) {
    if let Some(mut s) = c.session.take() {
        drain_trace(&s);
        dlog!(Info, "net", "session over ({why}) after {:.0} s; totals: {}", c.session_started.map_or(0.0, |t| t.elapsed().as_secs_f32()), stats_line(&s.stats(), s.send_errors()));
        dlog!(Info, "partner", "stand-in totals: {:?}", c.partner.counts);
        dlog!(Info, "team", "team totals: {:?}", c.team.counts);
        let counts = debug::counts();
        let input = summary::Input {
            secs: c.session_started.map_or(0.0, |t| t.elapsed().as_secs_f32()),
            me: &c.settings.name,
            partner: &c.partner_name,
            hosting: s.hosting(),
            net: &s.stats(),
            send_errors: s.send_errors(),
            team: &c.team.counts,
            stand_in: &c.partner.counts,
            features: c.features.all_ref().iter().map(|f| (f.name(), f.describe())).collect(),
            marks: c.marks,
            warnings: counts[1].saturating_sub(c.counts_at_start[1]),
            errors: counts[0].saturating_sub(c.counts_at_start[0]),
        };
        for line in summary::report(&input) {
            dlog!(Info, "summary", "{line}");
        }
        s.close();
        drain_trace(&s);
    }
    c.session_started = None;
    c.held_since = None;
    let me = game::player_ped(m);
    c.partner.remove(m, me);
    c.team.reset(m, me);
    for f in c.features.all() {
        f.reset(m, me);
    }
    c.hud.clear(m);
    c.world.release(m);
    c.warned_same_role = false;
    c.rules_seen = None;
}

fn drain_trace(s: &Session) {
    for line in s.trace() {
        dlog!(Info, "link", "{line}");
    }
}

fn stats_line(st: &NetStats, send_errors: u64) -> String {
    let ms = |v: Option<f32>| v.map_or("?".into(), |v| format!("{v:.1}"));
    format!(
        "rtt {} ms (avg {}, worst {:.1}); sent {} ({} B, {send_errors} refused by Windows); received {} ({} B); their states {} (missed {}, late {}, impossible {}); bad {}, foreign {}, refused hellos {}; pings {}/pongs {}",
        ms(st.rtt_last_ms),
        ms(st.rtt_avg_ms),
        st.rtt_max_ms,
        st.sent,
        st.sent_bytes,
        st.received,
        st.received_bytes,
        st.states,
        st.states_missed,
        st.states_late,
        st.states_insane,
        st.bad,
        st.foreign,
        st.refused,
        st.pings,
        st.pongs
    )
}

/// Marks this moment in both logs, with everything the mod knows.
fn mark(m: &Mod, c: &mut Coop, note: &str) -> String {
    c.marks += 1;
    let id = c.marks;
    let note = coop_net::clean_note(note);
    let sent = c.session.as_ref().is_some_and(|s| s.send_mark(id, &note));
    dlog!(Info, "mark", "MARK #{id} by {} (here): {}", c.settings.name, if note.is_empty() { "(no note)" } else { &note });
    let d = dump(m, c);
    dlog!(Info, "dump", "at mark #{id} by {}:\n{d}", c.settings.name);
    debug::flush();
    m.notify(&format!("co-op: marked #{id}{}", if sent { " in both logs" } else { "" }), 4000);
    format!("marked #{id}{}: note what you saw and when", if sent { " in both players' logs" } else { " in your log" })
}

fn describe_me(s: &PlayerState) -> String {
    let speed = (s.vel[0] * s.vel[0] + s.vel[1] * s.vel[1]).sqrt();
    let mut out = format!("at {} heading {:.0} speed {speed:.1} m/s model {:016x}", debug::a3(s.pos), s.heading, s.model);
    out.push_str(&format!(" health {}/{} flags {:#06x} weapon {:08x}", s.health, s.max_health, s.flags, s.weapon));
    if let Some(a) = s.aim {
        out.push_str(&format!(" aim {}", debug::a3(a)));
    }
    if s.shots > 0 {
        out.push_str(&format!(" shots {}", s.shots));
    }
    if s.wanted > 0 {
        out.push_str(&format!(" wanted {}", s.wanted));
    }
    if let Some(w) = s.waypoint {
        out.push_str(&format!(" waypoint {}", debug::a3(w)));
    }
    if let Some(v) = &s.vehicle {
        out.push_str(&format!(" in {:016x} seat {} at {} rot {}", v.model, v.seat, debug::a3(v.pos), debug::a3(v.rot)));
        if v.seat == -1 {
            out.push_str(&format!(" doors {:06b} engine {} body {:?} siren {}", v.doors, v.engine, v.body, v.siren));
        }
    }
    if s.scene {
        out.push_str(" [cutscene]");
    }
    if s.dead {
        out.push_str(" [dead]");
    }
    out
}

/// Everything the mod knows now, several lines.
fn dump(m: &Mod, c: &Coop) -> String {
    let mut out = Vec::new();
    out.push(format!("status: {}", status_line(c)));
    out.push(format!("settings: {}", c.settings.describe()));
    out.push(format!("role {:?}; local cutscene {}", c.role, c.local_scene));
    let me = game::player_ped(m);
    out.push(format!("me: ped {}; {}", me.map_or("none".into(), |g| g.to_string()), c.me_state.as_ref().map_or("no sample".into(), describe_me)));
    if let Some(s) = &c.session {
        let v = s.view();
        out.push(format!("link: {:?}, hosting {}, port {}, session {:?}", v.status, v.hosting, v.port, s.stats().session_id.map(|i| format!("{i:016x}"))));
        out.push(format!("net: {}", stats_line(&s.stats(), s.send_errors())));
        if let Some(p) = &v.partner {
            out.push(format!(
                "partner: {} ({:?}) at {}, heard {:.2} s ago, state #{:?} {:.2} s old",
                p.name,
                p.role,
                p.addr,
                p.heard_ago.as_secs_f32(),
                p.state_seq,
                p.state_age.map_or(-1.0, |a| a.as_secs_f32())
            ));
            out.push(format!("partner state: {}", p.state.as_ref().map_or("none".into(), describe_me)));
            out.push(format!("host world: {:?}", p.world));
            out.push(format!("stand-in: {}", c.partner.describe(m, p.state.as_ref())));
        }
    }
    out.push(format!("stand-in totals: {:?}", c.partner.counts));
    for f in c.features.all_ref() {
        out.push(format!("{}: {}", f.name(), f.describe()));
    }
    let field = c.field.describe();
    if !field.is_empty() {
        out.push(field);
    }
    out.push(format!("team: down {}, rules in play {:?}; totals {:?}", c.team.downed(), c.rules_seen.map(describe_rules), c.team.counts));
    out.push(format!("this game's clock {:?}, weather {:?}", world::clock(m), world::weather(m)));
    out.push(format!("log: {}", debug::summary().replace('\n', "; ")));
    out.join("\n")
}

fn go_to_partner(m: &Mod, c: &Coop) -> Result<String, String> {
    let me = game::player_ped(m).ok_or("you are not in the world yet")?;
    let p = c.session.as_ref().and_then(|s| s.view().partner).ok_or("no partner in this session")?;
    let s = p.state.ok_or("nothing heard from your partner yet")?;
    if s.vehicle.is_some() {
        return Err(format!("{} is in a vehicle: wait until they are on foot", p.name));
    }
    let (dx, dy) = world::forward(s.heading);
    // Two metres behind them, a little above the ground so we land on it.
    let to = Vector3::new(s.pos[0] - dx * 2.0, s.pos[1] - dy * 2.0, s.pos[2] + 0.5);
    let from = world::coords(m, me);
    game::teleport(m, me, to).ok_or("the game did not move you")?;
    Ok(format!("you are with {} (moved from {} to {})", p.name, from.map_or("?".into(), debug::v), debug::v(to)))
}

fn tick(m: &Mod, menu: &mut Menu, typing: &mut Option<Typing>) {
    let mut actions = Vec::new();
    {
        let mut guard = coop();
        let Some(c) = guard.as_mut() else { return };
        c.perf.tick();
        let started = Instant::now();
        if let Some(s) = &c.session {
            s.poll();
        }
        frame(m, c);
        c.perf.work(started.elapsed().as_secs_f32() * 1000.0);
        if typing.is_none() && m.key_pressed(c.settings.mark_key) {
            actions.push(Action::Mark(String::new()));
        }
        match typing {
            Some(t) => {
                let done = match edit(t, &m.typed()) {
                    Edit::Going => {
                        show_typing(m, t);
                        None
                    }
                    Edit::Done => Some(t.field.action(&t.text)),
                    Edit::Cancelled => Some(None),
                };
                if let Some(action) = done {
                    dlog!(Info, "menu", "typed into {:?}: {}", t.field, if done_is_private(t.field) { "(hidden)".into() } else { format!("{:?}", t.text) });
                    actions.extend(action);
                    *typing = None;
                    m.want_text(false);
                }
            }
            None => {
                let mut begin = None;
                menu.tick(m, |ui| build_menu(ui, c, &mut actions, &mut begin));
                if let Some(field) = begin {
                    let text = match field {
                        Field::Address => c.settings.last_join.clone().unwrap_or_default(),
                        Field::Name => c.settings.name.clone(),
                        Field::Code => c.settings.code.clone(),
                        Field::PunchFriend | Field::PunchHost => String::new(),
                    };
                    dlog!(Info, "menu", "typing into {field:?}");
                    m.want_text(true);
                    let t = Typing { field, text };
                    show_typing(m, &t);
                    *typing = Some(t);
                }
            }
        }
        let status = status_short(c);
        c.phone.tick(m, menu, c.settings.phone_app, c.settings.phone_screen, &status);
    }
    for action in actions {
        dlog!(Info, "menu", "{action:?}");
        let (text, tone) = match run(m, action) {
            Ok(t) => (t, Tone::Good),
            Err(t) => (t, Tone::Warn),
        };
        dlog!(Info, "menu", "-> {}", text.lines().next().unwrap_or(""));
        menu.status(m, text.lines().next().unwrap_or("").to_owned(), tone);
    }
}

/// The code and the address stay out of the log (logs get shared).
fn done_is_private(f: Field) -> bool {
    matches!(f, Field::Code | Field::Address | Field::PunchFriend | Field::PunchHost)
}

/// Every native this mod uses, looked up once in this game build. Takes
/// the mod's state from the caller: it runs inside a frame, which already
/// holds the lock (taking it again here would hang the game).
fn check_natives(m: &Mod, c: &Coop) {
    let mut all: Vec<(&str, u64)> = world::NATIVES.to_vec();
    all.extend_from_slice(sync::NATIVES);
    all.extend_from_slice(phone::NATIVES);
    all.extend_from_slice(moves::NATIVES);
    for f in c.features.all_ref() {
        all.extend_from_slice(f.natives());
    }
    all.sort_unstable();
    all.dedup();
    let missing: Vec<&str> = all.iter().filter(|(_, hash)| !m.native_exists(*hash)).map(|(name, _)| *name).collect();
    // ViceHook makes peds and cars itself (`spawnPed` / `spawnVehicle`).
    let missing: Vec<&str> = missing.into_iter().filter(|n| !(vicehook::active() && matches!(*n, "CREATE_PED" | "CREATE_VEHICLE"))).collect();
    if missing.is_empty() {
        dlog!(Info, "native", "all {} natives the mod uses are in this game build", all.len());
    } else {
        dlog!(Warn, "native", "{} of {} natives are missing in this game build: {}", missing.len(), all.len(), missing.join(", "));
    }
}

/// With no police car saved for the field test: the first car this player
/// drives with its siren on (only police cars have one) is saved as it.
/// Looked at once a second, and never once one is saved.
fn learn_police_car(m: &Mod, c: &mut Coop, me: larp_mod_api::Guid) {
    if c.settings.test_police != 0 || c.police_look.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    c.police_look = Some(Instant::now());
    let Some(car) = world::vehicle_of(m, me) else { return };
    if world::seat_of(m, me, car) != Some(-1) || !world::siren_on(m, car) {
        return;
    }
    let Some(model) = world::model_of(m, car).filter(|v| *v != 0) else { return };
    c.settings.test_police = model;
    c.settings.save(m);
    dlog!(Info, "fieldtest", "you drive with a siren on: saved {model:016x} as the field test's police car");
    m.notify("co-op: saved this police car for the field test", 4000);
}

fn frame(m: &Mod, c: &mut Coop) {
    if !c.natives_checked {
        c.natives_checked = true;
        check_natives(m, c);
    }
    let me = game::player_ped(m);
    if c.had_player != Some(me.is_some()) {
        c.had_player = Some(me.is_some());
        dlog!(Info, "state", "{}", if me.is_some() { "this game has a player in the world" } else { "no player in the world (loading?)" });
    }
    let local_scene = world::watching_scene(m);
    c.local_scene = local_scene;

    // Which protagonist this game plays: chosen, or read from its model.
    if c.last_role_check.is_none_or(|t| t.elapsed() >= ROLE_EVERY) {
        c.last_role_check = Some(Instant::now());
        let from_model = me.and_then(|p| world::model_of(m, p)).and_then(sync::role_of_model);
        let role = c.settings.role.or(from_model);
        if role != c.role {
            dlog!(Info, "state", "playing {:?} now ({})", role, if c.settings.role.is_some() { "chosen" } else { "from the player's model" });
            c.role = role;
            if let Some(s) = &c.session {
                s.set_role(role);
            }
        }
    }

    c.team.configure(c.settings.down_health, Duration::from_secs(u64::from(c.settings.bleed_out_secs)));
    if let Some(t) = &mut c.selftest
        && !t.step(m, me, c.settings.down_health)
    {
        c.selftest = None;
    }

    // This player's state, for sending and for the log. Shots and the aim
    // point are caught every frame.
    if let Some(p) = me {
        c.latch.frame(m, p);
        learn_police_car(m, c, p);
    }
    let mut sent_now = false;
    if c.last_send.is_none_or(|t| t.elapsed() >= SEND_EVERY) {
        c.last_send = Some(Instant::now());
        c.me_state = me.and_then(|p| sync::sample(m, p, &mut c.latch));
        if let Some(s) = c.me_state.as_mut()
            && c.team.downed()
        {
            s.flags |= flags::DOWNED;
        }
        note_changes("me", &mut c.me_seen, c.me_state.as_ref().map(Seen::of));
        sent_now = true;
    }

    let Some(session) = &c.session else {
        c.hud.clear(m);
        for f in c.features.all() {
            f.idle(m, me);
        }
        // The companion let go in its idle: the stand-in may show again.
        c.partner.stand_aside = false;
        snapshot(m, c, None);
        return;
    };
    drain_trace(session);
    let rules = rules_now(c, &session.view());
    let partner_name = session.view().partner.map_or_else(|| "your partner".to_owned(), |p| p.name);
    if partner_name != "your partner" {
        c.partner_name.clone_from(&partner_name);
    }
    // Events for the features, handed over once the frame is known.
    let mut for_features = Vec::new();
    for event in session.events() {
        match event {
            Event::Joined { name, role } => {
                let text = format!("co-op: {name} is here{}", role.map_or(String::new(), |r| format!(" as {}", r.name())));
                dlog!(Info, "net", "{name} joined as {role:?}");
                m.notify(&text, 6000);
                m.log(&text);
                c.warned_same_role = false;
                c.last_offset = None;
                if c.held_since.take().is_some() {
                    dlog!(Info, "net", "{name} came back: their stand-in carries on");
                }
                let theirs = session.view().partner.map(|p| p.version).unwrap_or_default();
                if theirs != version() {
                    let them = if theirs.is_empty() { "an older build".to_owned() } else { theirs };
                    dlog!(Warn, "net", "{name} runs gta6coop {them}, you run {}: same protocol, but not the same build", version());
                    m.notify(&format!("co-op: {name} runs a different build ({them}; you {}). It may misbehave: use the same one.", version()), 10_000);
                }
            }
            Event::Left { name, reason } => {
                let text = format!("co-op: {name} {reason}");
                dlog!(Info, "net", "{name} left: {reason}");
                m.notify(&text, 6000);
                m.log(&text);
                if reason == "connection lost" {
                    // They may come back: keep their stand-in waiting.
                    c.partner.hold(m);
                    c.held_since = Some(Instant::now());
                    dlog!(Info, "net", "keeping {name}'s stand-in waiting for {} s", HOLD_FOR.as_secs());
                } else {
                    c.partner.remove(m, me);
                    c.held_since = None;
                }
                c.hud.clear(m);
                c.world.release(m);
                c.them_seen = None;
                for f in c.features.all() {
                    f.reset(m, me);
                }
            }
            Event::Hit { amount, weapon } => c.team.on_hit(m, me, rules, amount, weapon, &partner_name),
            Event::Revived => c.team.on_revived(m, me, &partner_name),
            Event::Payout { amount } => c.team.on_payout(m, me, rules, amount, &partner_name),
            Event::RoleChanged { name, role } => {
                dlog!(Info, "net", "{name} now plays {role:?}");
                m.notify(&format!("co-op: {name} now plays {}", role.map_or("someone else", Role::name)), 5000);
                c.warned_same_role = false;
            }
            Event::Mark { name, id, note } => {
                dlog!(Info, "mark", "MARK #{id} by {name} (received): {}", if note.is_empty() { "(no note)" } else { &note });
                m.notify(&format!("co-op: {name} marked a moment (#{id})"), 4000);
                let d = dump(m, c);
                dlog!(Info, "dump", "at mark #{id} by {name}:\n{d}");
                debug::flush();
            }
            e @ Event::Test(_) => for_features.push(e),
            e @ (Event::Asked { .. }
            | Event::Answered { .. }
            | Event::Signal(_)
            | Event::Gift(_)
            | Event::Impact { .. }
            | Event::SaveAsked
            | Event::SaveOffered(_)
            | Event::SaveWanted { .. }
            | Event::SaveDone { .. }
            | Event::MissionStarted { .. }
            | Event::MissionEnded { .. }
            | Event::LogReceived { .. }
            | Event::Boom(_)
            | Event::Collected { .. }) => {
                match &e {
                    Event::LogReceived { name, bytes, missing } => dlog!(Debug, "net", "for the features: a log {name} ({} bytes, {missing} parts missing)", bytes.len()),
                    _ => dlog!(Debug, "net", "for the features: {e:?}"),
                }
                for_features.push(e);
            }
            Event::Failed(why) => {
                dlog!(Warn, "net", "session failed: {why}");
                m.notify(&format!("co-op: {why}"), 8000);
                m.log(&format!("co-op: {why}"));
            }
        }
    }
    let Some(session) = &c.session else { return };

    let view = session.view();
    if let Status::Closed(why) = &view.status {
        let why = why.clone();
        end_session(m, c, &why);
        return;
    }
    if view.status != Status::Connected {
        c.field.abandon(m);
        if let Some(since) = c.held_since
            && since.elapsed() >= HOLD_FOR
        {
            dlog!(Info, "net", "the partner did not come back in {} s: removing their stand-in", HOLD_FOR.as_secs());
            c.partner.remove(m, me);
            c.held_since = None;
        }
        c.hud.clear(m);
        if c.partner.held()
            && let Some(since) = c.held_since
        {
            let left = HOLD_FOR.saturating_sub(since.elapsed()).as_secs();
            let mut p = larp_mod_api::panel::Panel::new(30);
            p.text(format!(" Link lost: waiting for {} to come back ({left} s)", c.partner_name), Tone::Warn);
            m.show_panel(larp_mod_api::panel::Surface::Hud, &p);
        }
        for f in c.features.all() {
            f.idle(m, me);
        }
        // The companion let go in its idle: the stand-in may show again.
        c.partner.stand_aside = false;
        snapshot(m, c, None);
        return;
    }
    if c.rules_seen != Some(rules) {
        dlog!(Info, "rules", "in play ({}): {}", if view.hosting { "yours, as host" } else { "the host's" }, describe_rules(rules));
        if c.rules_seen.is_some() {
            m.notify(&format!("co-op rules: {}", describe_rules(rules)), 5000);
        }
        c.rules_seen = Some(rules);
    }

    if sent_now
        && let Some(state) = &c.me_state
        && let Some(seq) = session.send_state(state)
    {
        dlog!(Trace, "send", "state #{seq}: {}", describe_me(state));
    }

    let partner = view.partner.as_ref();

    // Quiet spells from the partner, long before the link gives up.
    if let Some(p) = partner {
        match c.quiet_since {
            None if p.heard_ago > QUIET_AFTER => {
                c.quiet_since = Some(Instant::now() - p.heard_ago);
                dlog!(Info, "net", "nothing from {} for {:.1} s", p.name, p.heard_ago.as_secs_f32());
            }
            Some(since) if p.heard_ago < Duration::from_millis(500) => {
                dlog!(Info, "net", "{} heard again after {:.1} s of silence", p.name, since.elapsed().as_secs_f32());
                c.quiet_since = None;
            }
            _ => {}
        }
        note_changes(&format!("partner {}", p.name), &mut c.them_seen, p.state.as_ref().map(Seen::of));
    }

    let partner_role = partner.and_then(|p| p.role);
    if !c.warned_same_role
        && let (Some(mine), Some(theirs)) = (c.role, partner_role)
        && mine == theirs
    {
        c.warned_same_role = true;
        dlog!(Warn, "state", "both players play {}", mine.name());
        m.notify(&format!("co-op: you both play {}. One of you should load a {} save.", mine.name(), mine.other().name()), 10_000);
    }

    if view.hosting {
        // The save and crowd the guest should follow: see savesync.rs and crowd.rs.
        let extras = sync::HostExtras {
            save: c.features.savesync.stamp(m),
            crowd: c.features.crowd.sharing(),
        };
        c.features.mission_sync.saw_save(extras.save);
        c.world.host_tick_with(m, session, rules, extras);
    } else if c.settings.world_sync {
        c.world.guest_tick(m, partner.and_then(|p| p.world.as_ref()), local_scene);
    }

    if let Some(p) = partner {
        c.partner.set_round_trip(session.stats().rtt_avg_ms);
        c.partner.stand_aside = c.features.companion.taken_ped().is_some();
        c.partner.step(m, me, p.state.as_ref(), p.state_age, p.role, local_scene, rules);
        for (amount, weapon) in c.partner.hits.drain(..) {
            let sent = session.send_hit(amount, weapon);
            dlog!(Debug, "team", "hit on {} for {amount} sent ({sent})", p.name);
        }
    }

    // Shared trouble, and what to show.
    let key = key_name(c.settings.interact_key);
    let them = partner.and_then(|p| p.state.as_ref());
    let ctx = team::Ctx {
        me,
        them,
        name: &partner_name,
        stand_in: c.partner.ped(),
        their_car: c.partner.car(),
        rules,
        interact: m.key_pressed(c.settings.interact_key) || std::mem::take(&mut c.press_interact),
        key: &key,
    };
    let mut prompt = c.team.step(m, session, &ctx);
    let companion = c.features.companion.taken_ped();
    // The crowd's mission entities, for their blips (mission_sync.rs).
    let mission_ents = c.features.crowd.mission_ents(view.hosting);
    c.features.mission_sync.feed(view.hosting, mission_ents);
    if let Some(p) = partner {
        let f = feature::Frame {
            me,
            me_state: c.me_state.as_ref(),
            session,
            partner: p,
            them,
            hosting: view.hosting,
            local_scene,
            stand_in: c.partner.ped(),
            their_car: c.partner.car(),
            companion,
            downed: c.team.downed(),
            rules,
            // The team's revive or ride prompt, when shown, has the key.
            interact: ctx.interact && prompt.is_none(),
            settings: &c.settings,
        };
        for feature in c.features.all() {
            for e in for_features.iter().filter(|e| !matches!(e, Event::Test(_))) {
                feature.on_event(m, &f, e);
            }
            // The most urgent line shows: the team's first, then each feature's.
            if let Some(line) = feature.step(m, &f)
                && prompt.as_ref().is_none_or(|p| line.1 && !p.1)
            {
                prompt = Some(line);
            }
        }
    }
    // The field test: its messages, the events its steps wait for, its frame.
    for e in &for_features {
        c.field.on_event(m, session, e);
    }
    let field_reqs = {
        let look = fieldtest::Look {
            me,
            them,
            them_age: partner.and_then(|p| p.state_age),
            stand_in: c.partner.ped(),
            their_car: c.partner.car(),
            downed: c.team.downed(),
            spectating: c.features.spectate.watching(),
            spectate_on: c.settings.spectate,
            revive_on: rules.revive,
        };
        c.field.step(m, session, &look)
    };
    for req in field_reqs {
        match req {
            fieldtest::Request::Press => c.press_interact = true,
            fieldtest::Request::ResetPlayer => {
                if let Some(p) = me {
                    c.features.spectate.reset(m, Some(p));
                    let text = c.team.reset_player(m, p);
                    dlog!(Info, "fieldtest", "reset: {text}");
                }
            }
            fieldtest::Request::Command(words) => {
                let w: Vec<&str> = words.iter().map(String::as_str).collect();
                let r = c.features.all().into_iter().find_map(|f| f.command(&w)).unwrap_or_else(|| Err("no feature knows it".into()));
                dlog!(Info, "fieldtest", "ran `{}`: {r:?}", words.join(" "));
            }
        }
    }
    // The self-test's and the field test's panels have the corner while they show.
    if c.selftest.is_none() && !c.field.showing() {
        let info = partner.map(|_| hud::Info { name: &partner_name, them, me: c.me_state.as_ref(), stand_in: c.partner.ped(), prompt });
        c.hud.step(m, c.settings.hud, info);
    }

    // The clock offset, always: tools/merge_logs.py lines the logs up by it.
    let stats = session.stats();
    if let Some(offset) = stats.clock_offset_ms
        && c.last_offset.is_none_or(|t| t.elapsed() >= OFFSET_EVERY)
    {
        c.last_offset = Some(Instant::now());
        dlog!(
            Info,
            "clock",
            "clock-offset offset_ms={offset} rtt_ms={:.1} session={:016x} (partner's clock minus this PC's)",
            stats.clock_offset_rtt_ms.unwrap_or(0.0),
            stats.session_id.unwrap_or(0)
        );
    }
    for note in std::mem::take(&mut c.features.companion.marks) {
        mark(m, c, &note);
    }
    snapshot(m, c, partner);
}

/// Once a second, both players and the stand-in; every few seconds the
/// link's and the frame's numbers.
fn snapshot(m: &Mod, c: &mut Coop, partner: Option<&coop_net::PartnerView>) {
    if !debug::enabled(Level::Debug) {
        return;
    }
    if c.last_snapshot.is_none_or(|t| t.elapsed() >= SNAPSHOT_EVERY) {
        c.last_snapshot = Some(Instant::now());
        let me = c.me_state.as_ref().map_or("no player".into(), describe_me);
        match partner {
            None => dlog!(Debug, "snap", "me {me}"),
            Some(p) => {
                let them = p.state.as_ref().map_or("no state yet".into(), describe_me);
                let gap = match (&c.me_state, &p.state) {
                    (Some(a), Some(b)) => format!("{:.1} m apart", world::flat_distance(v3(a.pos), v3(b.pos))),
                    _ => "?".into(),
                };
                dlog!(
                    Debug,
                    "snap",
                    "me {me} | {} #{:?} {:.0} ms old: {them} | {gap} | stand-in {}",
                    p.name,
                    p.state_seq,
                    p.state_age.map_or(-1.0, |a| a.as_secs_f32() * 1000.0),
                    c.partner.describe(m, p.state.as_ref())
                );
            }
        }
    }
    if c.last_stats.is_none_or(|t| t.elapsed() >= STATS_EVERY) {
        let secs = c.last_stats.map_or(STATS_EVERY.as_secs_f32(), |t| t.elapsed().as_secs_f32()).max(0.001);
        c.last_stats = Some(Instant::now());
        dlog!(Debug, "perf", "{}", c.perf.report());
        if let Some(s) = &c.session {
            let st = s.stats();
            let b = &c.stats_before;
            dlog!(
                Debug,
                "netstat",
                "{:.1} states/s in, {:.1} packets/s out, {:.0} B/s out, {:.0} B/s in; {}",
                (st.states - b.states.min(st.states)) as f32 / secs,
                (st.sent - b.sent.min(st.sent)) as f32 / secs,
                (st.sent_bytes - b.sent_bytes.min(st.sent_bytes)) as f32 / secs,
                (st.received_bytes - b.received_bytes.min(st.received_bytes)) as f32 / secs,
                stats_line(&st, s.send_errors())
            );
            c.stats_before = st;
        }
    }
}

fn v3(a: [f32; 3]) -> Vector3 {
    Vector3::new(a[0], a[1], a[2])
}

fn build_menu(ui: &mut larp_mod_api::menu::Ui, c: &mut Coop, actions: &mut Vec<Action>, begin: &mut Option<Field>) {
    ui.info("Session", status_short(c));
    ui.info("You", format!("{} as {}", c.settings.name, c.role.map_or("?", Role::name)));
    if let Some(p) = c.session.as_ref().and_then(|s| s.view().partner) {
        ui.info("Partner", format!("{} as {}", p.name, p.role.map_or("?", Role::name)));
    }
    ui.separator();
    if ui.button_with("Host a session", format!("UDP {}", c.settings.port)) {
        actions.push(Action::Host { port: None, code: None });
    }
    if let Some(last) = c.settings.last_join.clone()
        && ui.button_with("Join", last.clone())
    {
        actions.push(Action::Join { address: last, code: None });
    }
    if ui.button("Join an address...") {
        *begin = Some(Field::Address);
    }
    ui.submenu("No port forwarding (both at once)", |ui| {
        ui.info("How", "each types the other's public IP");
        if ui.button("Host: type your friend's IP...") {
            *begin = Some(Field::PunchFriend);
        }
        if ui.button("Join: type the host's IP...") {
            *begin = Some(Field::PunchHost);
        }
    });
    if c.session.is_some() && ui.button("Leave the session") {
        actions.push(Action::Leave);
    }
    if ui.button("Go to my partner") {
        actions.push(Action::GoToPartner);
    }
    let connected = c.session.as_ref().is_some_and(|s| s.view().partner.is_some());
    for f in c.features.all() {
        f.menu(ui, connected);
    }
    ui.separator();
    let mut index = match c.settings.role {
        None => 0,
        Some(Role::Jason) => 1,
        Some(Role::Lucia) => 2,
    };
    if ui.choice("Play as", &mut index, &["Auto", "Jason", "Lucia"]) {
        actions.push(Action::Role([None, Some(Role::Jason), Some(Role::Lucia)][index.min(2)]));
    }
    if ui.button_with("Your name", c.settings.name.clone()) {
        *begin = Some(Field::Name);
    }
    if ui.button_with("Session code", if c.settings.code.is_empty() { "none" } else { "set" }) {
        *begin = Some(Field::Code);
    }
    let mut follow = c.settings.world_sync;
    if ui.toggle("Follow the host's time and weather", &mut follow) {
        actions.push(Action::WorldSync(follow));
    }
    let mut hud = c.settings.hud;
    if ui.toggle("Partner on map and screen", &mut hud) {
        actions.push(Action::Hud(hud));
    }
    ui.separator();
    let view = c.session.as_ref().map(|s| s.view());
    if let Some(v) = view.as_ref().filter(|v| !v.hosting) {
        let r = rules_now(c, v);
        ui.info("Host's rules", format!("FF {} wanted {} revive {} $ {}", on_off(r.friendly_fire), on_off(r.shared_wanted), on_off(r.revive), on_off(r.share_money)));
    }
    for (rule, label, on) in [
        (Rule::Revive, "Revive instead of dying", c.settings.revive),
        (Rule::Wanted, "Shared wanted level", c.settings.shared_wanted),
        (Rule::FriendlyFire, "Friendly fire", c.settings.friendly_fire),
        (Rule::Money, "Share money (untested)", c.settings.share_money),
    ] {
        let mut on = on;
        if ui.toggle(label, &mut on) {
            actions.push(Action::Rule(rule, on));
        }
    }
    ui.info("Revive / ride key", key_name(c.settings.interact_key));
    if let Some(s) = c.me_state.as_ref().filter(|s| s.max_health > 0) {
        let at = c.team.threshold(s.max_health);
        ui.info("Your health", format!("{} of {} (down at {at})", s.health, s.max_health));
    }
    let settings = &c.settings;
    ui.submenu("Settings", |ui| {
        let mut port = i32::from(settings.port);
        if ui.number("Host on UDP port", &mut port, 1024, 65535, 1) {
            actions.push(Action::Set(Set::Port(u16::try_from(port).unwrap_or(DEFAULT_PORT))));
        }
        let mut down = settings.down_health;
        if ui.number("Go down at health (0: at 1)", &mut down, 0, 500, 10) {
            actions.push(Action::Set(Set::DownHealth(down)));
        }
        let mut bleed = i32::try_from(settings.bleed_out_secs).unwrap_or(45);
        if ui.number("Bleed out after (s)", &mut bleed, 10, 600, 5) {
            actions.push(Action::Set(Set::BleedOut(u32::try_from(bleed).unwrap_or(45))));
        }
        let mut spectate = settings.spectate;
        if ui.toggle("Watch partner while down", &mut spectate) {
            actions.push(Action::Set(Set::Spectate(spectate)));
        }
        let mut catch_up = settings.catch_up;
        if ui.toggle("Offer to jump to host after cutscenes", &mut catch_up) {
            actions.push(Action::Set(Set::CatchUp(catch_up)));
        }
        let mut phone_app = settings.phone_app;
        if ui.toggle("Co-op app on the phone (VISE)", &mut phone_app) {
            actions.push(Action::Set(Set::PhoneApp(phone_app)));
        }
        ui.submenu("Phone app screen position", |ui| {
            // Starts from where the app is drawn now; each change moves it at
            // once, so it can be lined up on the phone by eye.
            let start = settings.phone_screen.or_else(phone::shown_rect).unwrap_or(phone::VISE_DEFAULT);
            let mut r = start.map(i32::from);
            let mut changed = ui.number("Left edge (thousandths)", &mut r[0], 0, 990, 5);
            changed |= ui.number("Top edge", &mut r[1], 0, 990, 5);
            changed |= ui.number("Width", &mut r[2], 20, 1000, 5);
            changed |= ui.number("Height", &mut r[3], 20, 1000, 5);
            if changed {
                actions.push(Action::Set(Set::PhoneScreen(Some(phone::clamp_rect(r)))));
            }
            if ui.button("Back to automatic") {
                actions.push(Action::Set(Set::PhoneScreen(None)));
            }
            ui.info(if settings.phone_screen.is_some() { "Set by hand" } else { "Automatic" }, phone::rect_text(start));
        });
        ui.submenu("Experimental probes (save first)", |ui| {
            let mut i = companion::Perschar::ALL.iter().position(|p| *p == settings.companion_perschar).unwrap_or(0);
            if ui.choice("Companion PERSCHAR lookup (host)", &mut i, &companion::Perschar::LABELS) {
                actions.push(Action::Set(Set::CompanionPerschar(companion::Perschar::ALL[i.min(2)])));
            }
            let mut i = follow::Vodka::ALL.iter().position(|v| *v == settings.follow_strict_vodka).unwrap_or(0);
            if ui.choice("End own missions (guest, VODKA)", &mut i, &follow::Vodka::LABELS) {
                actions.push(Action::Set(Set::FollowStrictVodka(follow::Vodka::ALL[i.min(3)])));
            }
        });
        for k in KeyFor::ALL {
            let now = key_name(settings.key(k));
            let mut options: Vec<&str> = MENU_KEYS.to_vec();
            if !options.contains(&now.as_str()) {
                options.insert(0, &now);
            }
            let mut index = options.iter().position(|o| *o == now).unwrap_or(0);
            if ui.choice(k.label(), &mut index, &options)
                && let Some(code) = options.get(index).and_then(|o| key_by_name(o))
            {
                actions.push(Action::Set(Set::Key(k, code)));
            }
        }
    });
    ui.separator();
    if ui.button("Reset my player (unfreeze, heal)") {
        actions.push(Action::ResetMe);
    }
    if ui.button("Run the native self-test") {
        actions.push(Action::SelfTest);
    }
    ui.submenu("Field test (with your partner)", |ui| {
        ui.info("What", "2 min, automatic: teleports, spawns cars");
        if c.field.running() {
            if ui.button("Stop the field test") {
                actions.push(Action::FieldTestStop);
            }
        } else if ui.button("Run the field test (host)") {
            actions.push(Action::FieldTest);
        }
        let saved = |m: u64| if m == 0 { "none: the nearest car".to_owned() } else { format!("{m:016x}") };
        ui.info("Test car", saved(c.settings.test_car));
        ui.info("Police car", if c.settings.test_police == 0 { "none: step skipped".to_owned() } else { format!("{:016x}", c.settings.test_police) });
        if ui.button("Save the car I'm in as the test car") {
            actions.push(Action::FieldTestLearn { police: false });
        }
        if ui.button("Save the car I'm in as the police car") {
            actions.push(Action::FieldTestLearn { police: true });
        }
    });
    ui.separator();
    if ui.button_with("Mark a bug moment", key_name(c.settings.mark_key)) {
        actions.push(Action::Mark(String::new()));
    }
    if ui.button("Write a state dump to the log") {
        actions.push(Action::Dump);
    }
    let mut level = c.settings.log_level as usize;
    if ui.choice("Log detail", &mut level, &["Errors", "Warnings", "Info", "Debug", "Trace"]) {
        actions.push(Action::LogLevel(Level::ALL[level.min(4)]));
    }
    let counts = debug::counts();
    ui.info("Log", format!("{} errors, {} warnings", counts[0], counts[1]));
}

fn status_short(c: &Coop) -> String {
    match c.session.as_ref().map(|s| s.view()) {
        None => "not in one".into(),
        Some(v) => match v.status {
            Status::Waiting => format!("hosting, waiting (UDP {})", v.port),
            Status::Connecting => "joining...".into(),
            Status::Connected => if v.hosting { "hosting, connected" } else { "joined" }.into(),
            Status::Closed(why) => why,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_parse() {
        assert_eq!(parse_command(""), Ok(Action::Status));
        assert_eq!(parse_command("host"), Ok(Action::Host { port: None, code: None }));
        assert_eq!(parse_command("host 4000 abc"), Ok(Action::Host { port: Some(4000), code: Some("abc".into()) }));
        assert!(parse_command("host lots").is_err());
        assert_eq!(parse_command("join 1.2.3.4:5 x"), Ok(Action::Join { address: "1.2.3.4:5".into(), code: Some("x".into()) }));
        assert_eq!(parse_command("role LUCIA"), Ok(Action::Role(Some(Role::Lucia))));
        assert_eq!(parse_command("role auto"), Ok(Action::Role(None)));
        assert!(parse_command("role trevor").is_err());
        assert_eq!(parse_command("name Ana Bel"), Ok(Action::Name("Ana Bel".into())));
        assert_eq!(parse_command("code none"), Ok(Action::Code(String::new())));
        assert_eq!(parse_command("sync off"), Ok(Action::WorldSync(false)));
        assert_eq!(parse_command("tp"), Ok(Action::GoToPartner));
        assert_eq!(parse_command("rule ff on"), Ok(Action::Rule(Rule::FriendlyFire, true)));
        assert_eq!(parse_command("rule MONEY off"), Ok(Action::Rule(Rule::Money, false)));
        assert!(parse_command("rule speed on").is_err());
        assert!(parse_command("rule revive maybe").is_err());
        assert_eq!(parse_command("hud off"), Ok(Action::Hud(false)));
        assert_eq!(parse_command("reset"), Ok(Action::ResetMe));
        assert_eq!(parse_command("selftest"), Ok(Action::SelfTest));
        assert_eq!(parse_command("fieldtest"), Ok(Action::FieldTest));
        assert_eq!(parse_command("fieldtest stop"), Ok(Action::FieldTestStop));
        assert_eq!(parse_command("fieldtest learn police"), Ok(Action::FieldTestLearn { police: true }));
        assert!(parse_command("fieldtest nonsense").is_err());
        assert_eq!(parse_command("dance now"), Ok(Action::Feature(vec!["dance".into(), "now".into()])));
        assert!(parse_command("role").is_err(), "a built-in word stays built in");
        assert_eq!(parse_command("punch host 1.2.3.4"), Ok(Action::HostPunch { friend: "1.2.3.4".into() }));
        assert_eq!(parse_command("punch join 1.2.3.4"), Ok(Action::JoinPunch { address: "1.2.3.4".into() }));
        assert!(parse_command("punch").is_err());
        assert_eq!(parse_command("set down_health 40"), Ok(Action::Set(Set::DownHealth(40))));
        assert_eq!(parse_command("set bleed_out 60"), Ok(Action::Set(Set::BleedOut(60))));
        assert_eq!(parse_command("set spectate off"), Ok(Action::Set(Set::Spectate(false))));
        assert_eq!(parse_command("set ping_key K"), Ok(Action::Set(Set::Key(KeyFor::Ping, vk::key('k')))));
        assert_eq!(parse_command("set companion_perschar LOG"), Ok(Action::Set(Set::CompanionPerschar(companion::Perschar::Log))));
        assert_eq!(parse_command("set follow_strict_vodka exit"), Ok(Action::Set(Set::FollowStrictVodka(follow::Vodka::Exit))));
        assert!(parse_command("set companion_perschar maybe").is_err());
        assert!(parse_command("set follow_strict_vodka kill").is_err());
        assert!(parse_command("set bleed_out 5").is_err());
        assert!(parse_command("set nothing 1").is_err());
        assert!(parse_command("set").is_err());
    }

    #[test]
    fn debug_commands_parse() {
        assert_eq!(parse_command("mark"), Ok(Action::Mark(String::new())));
        assert_eq!(parse_command("mark car went flying"), Ok(Action::Mark("car went flying".into())));
        assert_eq!(parse_command("dump"), Ok(Action::Dump));
        assert_eq!(parse_command("log"), Ok(Action::LogInfo));
        assert_eq!(parse_command("log level TRACE"), Ok(Action::LogLevel(Level::Trace)));
        assert!(parse_command("log level loud").is_err());
        assert_eq!(parse_command("log tail"), Ok(Action::LogTail(20)));
        assert_eq!(parse_command("log tail 50"), Ok(Action::LogTail(50)));
        assert_eq!(parse_command("log new"), Ok(Action::LogNew));
    }

    #[test]
    fn addresses_take_the_default_port_when_none_is_given() {
        assert_eq!(parse_address("10.0.0.2", 30140), Ok("10.0.0.2:30140".parse().unwrap()));
        assert_eq!(parse_address("10.0.0.2:4000", 30140), Ok("10.0.0.2:4000".parse().unwrap()));
        assert_eq!(parse_address("[::1]:4000", 30140), Ok("[::1]:4000".parse().unwrap()));
        assert_eq!(parse_address("localhost", 30140).map(|a| a.port()), Ok(30140));
        assert!(parse_address("no such host.invalid", 30140).is_err());
    }

    #[test]
    fn changes_are_noticed() {
        let mut was = None;
        let walking = Seen { model: 1, vehicle: None, scene: false, dead: false };
        note_changes("me", &mut was, Some(walking));
        assert_eq!(was, Some(walking));
        let driving = Seen { vehicle: Some((7, -1)), ..walking };
        note_changes("me", &mut was, Some(driving));
        assert_eq!(was, Some(driving));
        note_changes("me", &mut was, None);
        assert_eq!(was, None);
    }

    #[test]
    fn typing_into_a_field() {
        let mut t = Typing { field: Field::Address, text: "10.0.0.".into() };
        assert_eq!(edit(&mut t, &['3', '\u{8}', '2']), Edit::Going);
        assert_eq!(t.text, "10.0.0.2");
        assert_eq!(edit(&mut t, &[':', '3', '\r', 'x']), Edit::Done);
        assert_eq!(t.field.action(&t.text), Some(Action::Join { address: "10.0.0.2:3".into(), code: None }));
        let mut t = Typing { field: Field::Name, text: String::new() };
        assert_eq!(edit(&mut t, &['a'; 40]), Edit::Going);
        assert_eq!(t.text.len(), Field::Name.max());
        assert_eq!(edit(&mut t, &['\u{1b}']), Edit::Cancelled);
        assert_eq!(Field::Address.action("  "), None);
        assert_eq!(Field::Code.action(""), Some(Action::Code(String::new())));
    }

    #[test]
    fn outside_vicehook_the_link_has_its_own_thread() {
        assert_eq!(link().0, Drive::Thread);
    }

    #[test]
    fn keys_by_name() {
        for (name, key) in [("F1", vk::F1), ("f12", vk::F12), ("Home", vk::HOME), ("pagedown", vk::PAGE_DOWN), ("k", vk::key('k')), ("7", 0x37)] {
            assert_eq!(key_by_name(name), Some(key), "{name}");
            assert_eq!(key_by_name(&key_name(key)), Some(key), "{name} round trip");
        }
        assert_eq!(key_by_name("F13"), None);
        assert_eq!(key_by_name("ctrl"), None);
        assert_eq!(default_keys(), (vk::F7, vk::F8));
    }
}
