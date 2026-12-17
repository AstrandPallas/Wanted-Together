//! The co-op menu as an app on the game's own phone.
//!
//! VISE (the VI Script Extender, https://github.com/letilav0/VISE) puts
//! mods' tiles on the phone's home grid. Its core, `vise_core.dll`, hands
//! native plugins the same game-UI table its Luau scripts use
//! (`vise_core_get_gameui_api`, `vise/game_ui.hpp`); FruitBowl's apps are
//! made the same way. Here that table gives the phone one more tile,
//! "Co-op", with an icon drawn in code, and says when it is opened.
//!
//! The phone has no screen of its own for a mod's app, so when the tile is
//! opened the co-op menu is drawn over the phone's screen (VISE's
//! `phone_screen_rect`, as its `phone_app.luau` does), and the phone is
//! marked as ours (`phone_overlay_set`) until Backspace leaves the menu or
//! the phone is put away. The game's input is held for a moment after, so
//! the Backspace that left the menu does not also put the phone away.
//!
//! Without VISE, or on a game build VISE has not checked, nothing here runs
//! and the menu key opens the menu as before. Only under ViceHook: larp
//! draws the menu itself and cannot place it on the phone.

use std::ffi::{CStr, c_char, c_void};

use larp_mod_api::Mod;
use larp_mod_api::menu::Menu;

use crate::debug::dlog;
use crate::vicehook;

type Module = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Module;
    fn GetProcAddress(module: Module, name: *const c_char) -> *mut c_void;
}

/// `vise_status_t`.
const VISE_OK: i32 = 0;
const VISE_ERR_UNAVAILABLE: i32 = 7;

fn status_name(s: i32) -> &'static str {
    match s {
        0 => "ok",
        1 => "invalid argument",
        2 => "ABI mismatch",
        3 => "not supported on this game build",
        4 => "already registered",
        5 => "out of memory",
        6 => "not found",
        7 => "unavailable now",
        8 => "internal error",
        _ => "unknown status",
    }
}

/// The entries of `vise_gameui_api_v1` this module calls, by their place
/// in the table (counted from `status`, the first function). The table
/// only grows at its end; `size` says how much of it a VISE has.
mod slot {
    pub const STATUS: usize = 0;
    pub const PHONE_APP_ADD: usize = 15;
    pub const PHONE_APP_REMOVE: usize = 16;
    pub const PHONE_IS_OPEN: usize = 39;
    pub const PHONE_SCREEN_RECT: usize = 40;
    pub const PHONE_APP_POLL: usize = 45;
    pub const PICTURE_RGBA: usize = 71;
    pub const PHONE_OVERLAY_SET: usize = 77;
    /// Entries in the table this module knows (`phone_overlay_set` is the last).
    pub const COUNT: usize = 78;
}

/// `vise_gameui_api_v1`: its header, then its functions as addresses.
#[repr(C)]
struct Table {
    size: u32,
    version: u32,
    available: u32,
    reserved: u32,
    ctx: *mut c_void,
    entries: [usize; slot::COUNT],
}

/// Bytes before the first function (`size`, `version`, `available`,
/// `reserved`, `ctx`).
const HEADER: usize = 24;

impl Table {
    /// The entry at `slot`, when this VISE's table reaches it.
    fn entry(&self, slot: usize) -> Option<usize> {
        let end = HEADER + (slot + 1) * 8;
        (self.size as usize >= end && slot < slot::COUNT && self.entries[slot] != 0).then(|| self.entries[slot])
    }
}

type StatusFn = extern "C" fn(*mut c_void, *mut *const c_char) -> i32;
type AppAddFn = extern "C" fn(*mut c_void, *const c_char, *const c_char, u64, *mut u32) -> i32;
type AppRemoveFn = extern "C" fn(*mut c_void, u32) -> i32;
type IsOpenFn = extern "C" fn(*mut c_void, *mut i32) -> i32;
type ScreenRectFn = extern "C" fn(*mut c_void, *mut f32, *mut f32, *mut f32, *mut f32) -> i32;
type AppPollFn = extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type PictureRgbaFn = extern "C" fn(*mut c_void, *const c_char, u32, u32, *const u8, usize, *mut u64) -> i32;
type OverlaySetFn = extern "C" fn(*mut c_void, u32, i32, *const c_char) -> i32;

/// The calls this module makes, taken from the table once.
struct Vise {
    ctx: *mut c_void,
    status: Option<StatusFn>,
    app_add: AppAddFn,
    app_remove: AppRemoveFn,
    is_open: IsOpenFn,
    screen_rect: ScreenRectFn,
    app_poll: AppPollFn,
    picture_rgba: PictureRgbaFn,
    overlay_set: Option<OverlaySetFn>,
}

// SAFETY: a pointer and functions of `vise_core.dll`, which stays loaded
// for the game's life; they are called only from our script fiber.
unsafe impl Send for Vise {}

impl Vise {
    /// VISE's game-UI table, when `vise_core.dll` is loaded and has
    /// published it for this game build. Err: why not, for the log.
    fn connect() -> Result<Vise, String> {
        let name: Vec<u16> = "vise_core.dll".encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated name; a null result is handled.
        let module = unsafe { GetModuleHandleW(name.as_ptr()) };
        if module.is_null() {
            return Err("VISE is not installed (no vise_core.dll in the game)".into());
        }
        // SAFETY: a loaded module and a NUL-terminated export name.
        let get = unsafe { GetProcAddress(module, c"vise_core_get_gameui_api".as_ptr()) };
        if get.is_null() {
            return Err("this VISE is too old: it has no vise_core_get_gameui_api".into());
        }
        // SAFETY: the export's signature, from VISE's `core_runtime.h`.
        let get: extern "C" fn(*mut c_void, u32) -> i32 = unsafe { std::mem::transmute(get) };
        let mut t = Table { size: 0, version: 0, available: 0, reserved: 0, ctx: std::ptr::null_mut(), entries: [0; slot::COUNT] };
        if get((&raw mut t).cast(), std::mem::size_of::<Table>() as u32) != 1 {
            return Err("VISE has not published its game UI yet".into());
        }
        if t.available == 0 || t.ctx.is_null() {
            return Err(format!("VISE's game UI is off on this game build (table version {})", t.version));
        }
        let need = |s: usize, what: &str| t.entry(s).ok_or_else(|| format!("this VISE has no {what} (table of {} bytes)", t.size));
        // SAFETY: each address is the table's entry for that function,
        // with the signature `game_ui.hpp` gives it.
        unsafe {
            Ok(Vise {
                ctx: t.ctx,
                status: t.entry(slot::STATUS).map(|a| std::mem::transmute::<usize, StatusFn>(a)),
                app_add: std::mem::transmute::<usize, AppAddFn>(need(slot::PHONE_APP_ADD, "phone_app_add")?),
                app_remove: std::mem::transmute::<usize, AppRemoveFn>(need(slot::PHONE_APP_REMOVE, "phone_app_remove")?),
                is_open: std::mem::transmute::<usize, IsOpenFn>(need(slot::PHONE_IS_OPEN, "phone_is_open")?),
                screen_rect: std::mem::transmute::<usize, ScreenRectFn>(need(slot::PHONE_SCREEN_RECT, "phone_screen_rect")?),
                app_poll: std::mem::transmute::<usize, AppPollFn>(need(slot::PHONE_APP_POLL, "phone_app_poll")?),
                picture_rgba: std::mem::transmute::<usize, PictureRgbaFn>(need(slot::PICTURE_RGBA, "picture_rgba")?),
                overlay_set: t.entry(slot::PHONE_OVERLAY_SET).map(|a| std::mem::transmute::<usize, OverlaySetFn>(a)),
            })
        }
    }

    /// VISE's own words on which game UI surfaces work, for the log.
    fn describe(&self) -> String {
        let Some(f) = self.status else { return "(no status)".into() };
        let mut text: *const c_char = std::ptr::null();
        f(self.ctx, &mut text);
        if text.is_null() {
            return "(no status)".into();
        }
        // SAFETY: VISE's text, valid for the life of the table.
        unsafe { CStr::from_ptr(text) }.to_string_lossy().replace('\n', "; ")
    }

    fn is_open(&self) -> bool {
        let mut open = 0;
        (self.is_open)(self.ctx, &mut open) == VISE_OK && open != 0
    }

    /// The phone's screen, as fractions of the window.
    fn screen(&self) -> Option<[f32; 4]> {
        let (mut x, mut y, mut w, mut h) = (0.0, 0.0, 0.0, 0.0);
        let ok = (self.screen_rect)(self.ctx, &mut x, &mut y, &mut w, &mut h) == VISE_OK;
        (ok && w > 0.0 && h > 0.0).then_some([x, y, w, h])
    }

    /// Whether the tile was opened since the last call.
    fn opened(&self, tile: u32) -> bool {
        let mut any = false;
        // Each call takes one open; there are a few at most.
        for _ in 0..8 {
            let mut id = 0;
            if (self.app_poll)(self.ctx, tile, &mut id) != VISE_OK || id == 0 {
                break;
            }
            any = true;
        }
        any
    }

    fn overlay(&self, on: bool) {
        if let Some(f) = self.overlay_set {
            f(self.ctx, OVERLAY_TOKEN, i32::from(on), if on { TILE_LABEL.as_ptr() } else { std::ptr::null() });
        }
    }
}

/// Our claim on the phone's screen, for `phone_overlay_set` ("CoOp").
const OVERLAY_TOKEN: u32 = 0x436F_4F70;
/// The tile's name with VISE, and the label under it.
const TILE_NAME: &CStr = c"gta6coop";
const TILE_LABEL: &CStr = c"Co-op";
const ICON_NAME: &CStr = c"gta6coop_phone_icon";
/// The icon's side, in pixels.
const ICON_SIZE: u32 = 256;
/// The icon, `ICON_SIZE` square, RGBA: `assets/phone_icon.png` as raw
/// pixels (made from it once; the PNG is the one to edit).
static ICON: &[u8] = include_bytes!("../assets/phone_icon.rgba");
/// VISE's phone screen on a 16:9 window, in thousandths (x, y, w, h).
pub const VISE_DEFAULT: [u16; 4] = [775, 445, 175, 485];
/// The window's shape the phone's place is given for.
const SIXTEEN_NINE: f32 = 16.0 / 9.0;
/// Ticks between tries to reach VISE or to add the tile (about 5 s).
const RETRY_TICKS: u64 = 150;
/// Ticks the game's input stays held after the app is left (about 1/3 s).
const HOLD_TICKS: u32 = 10;

/// The co-op app on the phone, across ticks.
#[derive(Default)]
pub struct Phone {
    vise: Option<Vise>,
    next_try: u64,
    /// Why there is no app, as logged last (to log each reason once).
    said: String,
    icon: u64,
    tile: Option<u32>,
    /// The menu is up on the phone now.
    showing: bool,
    hold: u32,
}

impl Phone {
    /// Once a tick, after the menu's: adds the tile (while `wanted`), opens
    /// the menu on the phone when the tile is opened, and closes it with
    /// the phone. `status` is shown in the app's status bar.
    /// `custom`: the phone's screen as set by hand (thousandths), if it is.
    pub fn tick(&mut self, m: &Mod, menu: &mut Menu, wanted: bool, custom: Option<[u16; 4]>, status: &str) {
        if !vicehook::active() {
            return;
        }
        let now = m.tick_count();
        if self.vise.is_none() && now >= self.next_try {
            self.next_try = now + RETRY_TICKS;
            match Vise::connect() {
                Ok(v) => {
                    dlog!(Info, "phone", "VISE's game UI found: {}", v.describe());
                    self.vise = Some(v);
                }
                Err(why) => self.say(why),
            }
        }
        if self.vise.is_none() {
            return;
        }
        if !wanted {
            if self.showing {
                menu.set_open(m, false);
                self.leave(m);
            }
            self.remove_tile();
            return;
        }
        if self.tile.is_none() && now >= self.next_try {
            self.next_try = now + RETRY_TICKS;
            if let Err(why) = self.add_tile() {
                self.say(why);
            }
        }
        let Some(v) = self.vise.as_ref() else { return };

        if self.showing {
            if !menu.is_open() {
                dlog!(Info, "phone", "left the Co-op app");
                self.leave(m);
            } else if !v.is_open() {
                dlog!(Info, "phone", "the phone was put away: the Co-op app is closed");
                menu.set_open(m, false);
                self.leave(m);
            } else if let Some(rect) = screen(v, custom) {
                vicehook::menu_in_phone(Some((rect, window_aspect().unwrap_or(SIXTEEN_NINE), status)));
                *lock_shown() = Some(rect);
            }
        }
        // Opens are taken every tick, so one made while the menu is up on
        // the left is not kept for later.
        let opened = self.tile.is_some_and(|tile| self.vise.as_ref().is_some_and(|v| v.opened(tile)));
        if opened && !self.showing && !menu.is_open() {
            self.show(m, menu, custom, status);
        }
        if self.hold > 0 {
            self.hold -= 1;
            if !menu.is_open() {
                m.capture_input(self.hold > 0);
            }
        }
    }

    /// Logs `why` there is no app, once for each reason.
    fn say(&mut self, why: String) {
        if why != self.said {
            dlog!(Info, "phone", "no Co-op app on the phone: {why}; the menu key still opens the menu");
            self.said = why;
        }
    }

    fn add_tile(&mut self) -> Result<(), String> {
        let Some(v) = self.vise.as_ref() else { return Ok(()) };
        if self.icon == 0 {
            let mut key = 0;
            let s = (v.picture_rgba)(v.ctx, ICON_NAME.as_ptr(), ICON_SIZE, ICON_SIZE, ICON.as_ptr(), ICON.len(), &mut key);
            if s != VISE_OK || key == 0 {
                return Err(format!("the icon was not taken ({})", status_name(s)));
            }
            self.icon = key;
        }
        let mut id = 0;
        let s = (v.app_add)(v.ctx, TILE_NAME.as_ptr(), TILE_LABEL.as_ptr(), self.icon, &mut id);
        // Unavailable with an id: the phone is put away, and the tile is
        // added the next time it opens.
        if (s == VISE_OK || s == VISE_ERR_UNAVAILABLE) && id != 0 {
            dlog!(Info, "phone", "the Co-op app is on the phone (tile {id}{})", if s == VISE_OK { "" } else { ", from the next time it opens" });
            self.tile = Some(id);
            self.said.clear();
            Ok(())
        } else {
            Err(format!("the tile was not added ({})", status_name(s)))
        }
    }

    fn remove_tile(&mut self) {
        if let (Some(v), Some(id)) = (self.vise.as_ref(), self.tile.take()) {
            let s = (v.app_remove)(v.ctx, id);
            dlog!(Info, "phone", "the Co-op app is off the phone ({})", status_name(s));
        }
    }

    fn show(&mut self, m: &Mod, menu: &mut Menu, custom: Option<[u16; 4]>, status: &str) {
        let Some(v) = self.vise.as_ref() else { return };
        let Some(rect) = screen(v, custom) else {
            dlog!(Warn, "phone", "the Co-op app was opened, but VISE gave no phone screen to draw on");
            return;
        };
        let how = match (custom, window_aspect()) {
            (Some(_), _) => "set by hand".to_string(),
            (None, Some(a)) => format!("VISE's {:?} for a window {a:.3} wide to 1 high", v.screen()),
            (None, None) => "VISE's (the window's shape is unknown)".to_string(),
        };
        dlog!(Info, "phone", "the Co-op app was opened: the menu is on the phone's screen at {rect:?} ({how})");
        *lock_shown() = Some(rect);
        vicehook::menu_in_phone(Some((rect, window_aspect().unwrap_or(SIXTEEN_NINE), status)));
        v.overlay(true);
        menu.set_open(m, true);
        self.showing = true;
    }

    /// The menu is no longer on the phone: back to the left side, the
    /// phone's screen given back, the game's input held a moment.
    fn leave(&mut self, m: &Mod) {
        if !self.showing {
            return;
        }
        self.showing = false;
        vicehook::menu_in_phone(None);
        if let Some(v) = self.vise.as_ref() {
            v.overlay(false);
        }
        self.hold = HOLD_TICKS;
        m.capture_input(true);
    }

    /// The mod is unloading: the tile off the phone.
    pub fn unload(&mut self) {
        vicehook::menu_in_phone(None);
        if let Some(v) = self.vise.as_ref() {
            v.overlay(false);
        }
        self.remove_tile();
    }
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    fn GetClientRect(window: *mut c_void, out: *mut Rect) -> i32;
}

/// The game window's width over its height (its class, `sgaWindowClass`,
/// as ViceHook's log names it), when it can be found.
pub fn window_aspect() -> Option<f32> {
    let class: Vec<u16> = "sgaWindowClass".encode_utf16().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated class name and no title; null is handled.
    let window = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if window.is_null() {
        return None;
    }
    let mut r = Rect::default();
    // SAFETY: a window handle and a RECT to fill.
    if unsafe { GetClientRect(window, &mut r) } == 0 {
        return None;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (w > 0 && h > 0).then(|| w as f32 / h as f32)
}

/// The phone's screen to draw on: the one set by hand, else VISE's made
/// right for this window's shape.
fn screen(v: &Vise, custom: Option<[u16; 4]>) -> Option<[f32; 4]> {
    if let Some(c) = custom {
        return Some(to_fractions(c));
    }
    let r = v.screen()?;
    Some(window_aspect().map_or(r, |a| for_aspect(r, a)))
}

/// VISE's phone screen is given for a 16:9 window. On a wider one the game
/// keeps its phone in the 16:9 middle, so the place is squeezed into that.
fn for_aspect(rect: [f32; 4], aspect: f32) -> [f32; 4] {
    if aspect <= SIXTEEN_NINE * 1.01 {
        return rect;
    }
    let k = SIXTEEN_NINE / aspect;
    let [x, y, w, h] = rect;
    [(1.0 - k) / 2.0 + x * k, y, w * k, h]
}

/// The app's icon: its side in pixels, and its RGBA bytes.
pub fn icon_pixels() -> (u32, &'static [u8]) {
    (ICON_SIZE, ICON)
}

/// Where the app was drawn last, for the Settings page that moves it.
static SHOWN: std::sync::Mutex<Option<[f32; 4]>> = std::sync::Mutex::new(None);

fn lock_shown() -> std::sync::MutexGuard<'static, Option<[f32; 4]>> {
    SHOWN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where the app was drawn last, in thousandths.
pub fn shown_rect() -> Option<[u16; 4]> {
    lock_shown().map(|r| clamp_rect(r.map(|f| (f * 1000.0).round() as i32)))
}

/// Thousandths to fractions of the window.
fn to_fractions(r: [u16; 4]) -> [f32; 4] {
    r.map(|t| f32::from(t) / 1000.0)
}

/// A rectangle in thousandths, kept on the window and not too small.
pub fn clamp_rect(r: [i32; 4]) -> [u16; 4] {
    let w = r[2].clamp(20, 1000);
    let h = r[3].clamp(20, 1000);
    let x = r[0].clamp(0, 1000 - w);
    let y = r[1].clamp(0, 1000 - h);
    [x, y, w, h].map(|v| u16::try_from(v).unwrap_or(0))
}

/// `x,y,w,h` as fractions of the window (`0.705,0.445,0.130,0.485`).
pub fn parse_rect(text: &str) -> Option<[u16; 4]> {
    let parts: Vec<f32> = text.split(',').map(|p| p.trim().parse::<f32>()).collect::<Result<_, _>>().ok()?;
    let [x, y, w, h] = parts[..] else { return None };
    if [x, y, w, h].iter().any(|v| !(0.0..=1.0).contains(v)) {
        return None;
    }
    Some(clamp_rect([x, y, w, h].map(|f| (f * 1000.0).round() as i32)))
}

/// The other way from `parse_rect`.
pub fn rect_text(r: [u16; 4]) -> String {
    let [x, y, w, h] = to_fractions(r);
    format!("{x:.3},{y:.3},{w:.3},{h:.3}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(p: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [p[i], p[i + 1], p[i + 2], p[i + 3]]
    }

    #[test]
    fn the_icon_is_the_picture_with_clear_corners() {
        let (p, n) = (ICON, ICON_SIZE);
        assert_eq!(p.len(), (n * n * 4) as usize);
        assert_eq!(pixel(p, n, 0, 0)[3], 0, "clear in the corner");
        assert_eq!(pixel(p, n, n - 1, n - 1)[3], 0, "clear in the far corner");
        let mid = pixel(p, n, n / 2, n / 8);
        assert_eq!(mid[3], 255, "solid inside");
        assert!(mid[0] < 80 && mid[1] < 80, "the dark fill near the top: {mid:?}");
    }

    #[test]
    fn an_ultrawide_window_squeezes_the_phone_into_the_middle() {
        let vise = to_fractions(VISE_DEFAULT);
        assert_eq!(for_aspect(vise, SIXTEEN_NINE), vise, "16:9 as VISE gives it");
        assert_eq!(for_aspect(vise, 4.0 / 3.0), vise, "narrower is left alone");
        let [x, y, w, h] = for_aspect(vise, 3440.0 / 1440.0);
        assert!((x - 0.705).abs() < 0.002 && (w - 0.130).abs() < 0.002, "{x} {w}");
        assert_eq!((y, h), (vise[1], vise[3]));
    }

    #[test]
    fn a_hand_set_screen_reads_writes_and_stays_on_the_window() {
        assert_eq!(parse_rect("0.705,0.445,0.130,0.485"), Some([705, 445, 130, 485]));
        assert_eq!(parse_rect(" 0.7 , 0.4, 0.1 ,0.5"), Some([700, 400, 100, 500]));
        assert_eq!(rect_text([705, 445, 130, 485]), "0.705,0.445,0.130,0.485");
        assert_eq!(parse_rect("0.7,0.4,0.1"), None);
        assert_eq!(parse_rect("1.5,0.4,0.1,0.5"), None);
        assert_eq!(parse_rect("a,b,c,d"), None);
        assert_eq!(clamp_rect([990, -5, 200, 5]), [800, 0, 200, 20]);
    }

    #[test]
    fn the_table_slots_match_game_ui_hpp() {
        // Byte offsets of the entries in VISE's `vise_gameui_api_v1`.
        assert_eq!(HEADER + slot::PHONE_APP_ADD * 8, 144);
        assert_eq!(HEADER + slot::PHONE_APP_REMOVE * 8, 152);
        assert_eq!(HEADER + slot::PHONE_IS_OPEN * 8, 336);
        assert_eq!(HEADER + slot::PHONE_SCREEN_RECT * 8, 344);
        assert_eq!(HEADER + slot::PHONE_APP_POLL * 8, 384);
        assert_eq!(HEADER + slot::PICTURE_RGBA * 8, 592);
        assert_eq!(HEADER + slot::PHONE_OVERLAY_SET * 8, 640);
        assert_eq!(std::mem::size_of::<Table>(), 648, "the whole table as VISE's header has it");
        assert_eq!(std::mem::offset_of!(Table, entries), HEADER);
    }

    #[test]
    fn an_entry_past_a_short_table_is_none() {
        let mut t = Table { size: 0, version: 1, available: 1, reserved: 0, ctx: std::ptr::null_mut(), entries: [1; slot::COUNT] };
        t.size = (HEADER + (slot::PICTURE_RGBA + 1) * 8) as u32;
        assert!(t.entry(slot::PICTURE_RGBA).is_some());
        assert!(t.entry(slot::PHONE_OVERLAY_SET).is_none(), "an older VISE's table ends before it");
        t.entries[slot::PHONE_APP_ADD] = 0;
        assert!(t.entry(slot::PHONE_APP_ADD).is_none(), "a null entry");
    }
}
