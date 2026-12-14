//! Running as a ViceHook plugin (`gta6coop.asi`), for VODKA and the other
//! larp forks whose native mods go through ViceHook rather than larp's own
//! mod table.
//!
//! The mod itself is written against larp's mod table ([`Api`]). Here that
//! table is made out of ViceHook's exports (its SDK's `main.h`): natives by
//! the same 64-bit ids, keys from its keyboard handler, the pad from
//! `getPadState`, panels drawn with `drawRect` / `drawText`, notices with
//! `showNotification`, and a data folder beside `ViceHook.dll`
//! (`mods\gta6coop`, as Kerosene keeps `mods\Kerosene`). The mod's ticks run
//! in a ViceHook script fiber, one round per game frame.
//!
//! Loaded as `gta6coop.dll` by larp, none of this runs: the file name
//! decides.
//!
//! ViceHook (MIT, https://github.com/ACDevkit/vicehook) is not linked: its
//! functions are looked up in the loaded `ViceHook.dll`.

use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use larp_mod_api::{Api, CommandFn, Guid, RawPad, RawRow, ScriptStartFn, TickFn, VERSION, Vector3, pad};

type Module = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Module;
    fn GetProcAddress(module: Module, name: *const c_char) -> *mut c_void;
    fn GetModuleFileNameW(module: Module, out: *mut u16, size: u32) -> u32;
}

/// ViceHook's `Vector3`: x, y, z and an unused fourth lane, 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VhVector3 {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

/// ViceHook's `VhPad`: XInput's layout.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VhPad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

type KeyboardHandler = extern "C" fn(key: u32, repeats: u16, scan: u8, extended: i32, alt: i32, was_down: i32, up_now: i32);

/// ViceHook's exports.
struct Vh {
    script_register: extern "C" fn(Module, extern "C" fn()),
    script_unregister: extern "C" fn(Module),
    script_wait: extern "C" fn(u32),
    native_init: extern "C" fn(u64),
    native_push64: extern "C" fn(u64),
    native_call: extern "C" fn() -> *mut u64,
    native_exists: extern "C" fn(u64) -> i32,
    keyboard_register: extern "C" fn(KeyboardHandler),
    keyboard_unregister: extern "C" fn(KeyboardHandler),
    block_input: extern "C" fn(u32),
    draw_rect: extern "C" fn(f32, f32, f32, f32, u32),
    draw_text: extern "C" fn(*const c_char, f32, f32, f32, u32, i32),
    notify: extern "C" fn(*const c_char),
    log_line: extern "C" fn(*const c_char),
    spawn_ped: extern "C" fn(u64, VhVector3, f32, *mut Guid) -> i32,
    spawn_vehicle: extern "C" fn(u64, VhVector3, f32, *mut Guid) -> i32,
    hook_version: extern "C" fn() -> u32,
    game_version: extern "C" fn() -> u32,
    /// Newer than ViceHook 0.3.2.
    pad: Option<extern "C" fn(*mut VhPad) -> i32>,
}

// SAFETY: plain function pointers into ViceHook.dll, which outlives us.
unsafe impl Send for Vh {}
unsafe impl Sync for Vh {}

static VH: OnceLock<Vh> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static MODULE: AtomicU64 = AtomicU64::new(0);
/// Natives may be called (inside our script fiber's round).
static IN_FIBER: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static TICKS_RUN: AtomicU64 = AtomicU64::new(0);
static CAPTURE: AtomicBool = AtomicBool::new(false);
static LOADED_AT: OnceLock<Instant> = OnceLock::new();

const VH_BLOCK_KEYBOARD: u32 = 1;
const VH_BLOCK_PAD_NAV: u32 = 2;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

/// Whether the mod runs under ViceHook.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn vh() -> Option<&'static Vh> {
    if active() { VH.get() } else { None }
}

/// "ViceHook 0.3.3 on game 1794606036", for the log.
pub fn describe() -> Option<String> {
    let v = vh()?;
    let h = (v.hook_version)();
    Some(format!("ViceHook {}.{}.{} on game build {}", h >> 16, (h >> 8) & 0xff, h & 0xff, (v.game_version)()))
}

// ---- Loading --------------------------------------------------------------

/// The Windows loader's call. Under ViceHook (the file is an `.asi` and
/// ViceHook.dll is loaded) this registers the mod's script.
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(module: Module, reason: u32, reserved: *mut c_void) -> i32 {
    const PROCESS_DETACH: u32 = 0;
    const PROCESS_ATTACH: u32 = 1;
    match reason {
        PROCESS_ATTACH => attach(module),
        // With `reserved` set the process is ending: ViceHook may be gone
        // already, and Windows tears everything down anyway.
        PROCESS_DETACH if reserved.is_null() => detach(module),
        _ => {}
    }
    1
}

fn module_path(module: Module) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    // SAFETY: a buffer of the size given.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

fn attach(module: Module) {
    let is_asi = module_path(module).and_then(|p| p.extension().map(|e| e.eq_ignore_ascii_case("asi"))).unwrap_or(false);
    if !is_asi {
        return;
    }
    // SAFETY: a NUL-ended wide string.
    let vh_module = unsafe { GetModuleHandleW(wide("ViceHook.dll").as_ptr()) };
    if vh_module.is_null() {
        return;
    }
    let Some(vh) = resolve(vh_module) else { return };
    let _ = LOADED_AT.set(Instant::now());
    (vh.keyboard_register)(on_key);
    (vh.script_register)(module, script_main);
    MODULE.store(module as u64, Ordering::Relaxed);
    let _ = VH.set(vh);
    ACTIVE.store(true, Ordering::Relaxed);
}

// Each field's type is the export's signature, so the target type is that.
#[allow(clippy::missing_transmute_annotations)]
fn resolve(module: Module) -> Option<Vh> {
    fn get(module: Module, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: a loaded module and a NUL-ended name.
        let p = unsafe { GetProcAddress(module, name.as_ptr()) };
        (!p.is_null()).then_some(p)
    }
    macro_rules! f {
        ($name:literal) => {
            // SAFETY: the export of that name has this signature in
            // ViceHook's SDK (`sdk/inc/main.h`).
            unsafe { std::mem::transmute::<*mut c_void, _>(get(module, $name)?) }
        };
    }
    Some(Vh {
        script_register: f!(c"scriptRegister"),
        script_unregister: f!(c"scriptUnregister"),
        script_wait: f!(c"scriptWait"),
        native_init: f!(c"nativeInit"),
        native_push64: f!(c"nativePush64"),
        native_call: f!(c"nativeCall"),
        native_exists: f!(c"nativeExists"),
        keyboard_register: f!(c"keyboardHandlerRegister"),
        keyboard_unregister: f!(c"keyboardHandlerUnregister"),
        block_input: f!(c"blockGameInput"),
        draw_rect: f!(c"drawRect"),
        draw_text: f!(c"drawText"),
        notify: f!(c"showNotification"),
        log_line: f!(c"logLine"),
        spawn_ped: f!(c"spawnPed"),
        spawn_vehicle: f!(c"spawnVehicle"),
        hook_version: f!(c"getHookVersion"),
        game_version: f!(c"getGameVersion"),
        // SAFETY: as above.
        pad: get(module, c"getPadState").map(|p| unsafe { std::mem::transmute::<*mut c_void, extern "C" fn(*mut VhPad) -> i32>(p) }),
    })
}

/// Hot reload (Insert) or the plugin being dropped: the mod's unload
/// callbacks run here. Natives cannot be called now, so the stand-in stays
/// in the world until the game removes it; the mod has no threads to stop.
fn detach(module: Module) {
    let Some(vh) = vh() else { return };
    IN_FIBER.store(false, Ordering::Relaxed);
    let unloads: Vec<(TickFn, usize)> = std::mem::take(&mut *lock(&UNLOADS));
    for (f, user) in unloads {
        f(user as *mut c_void);
    }
    (vh.keyboard_unregister)(on_key);
    (vh.script_unregister)(module);
    ACTIVE.store(false, Ordering::Relaxed);
}

/// The script fiber: starts the mod, then runs its ticks once a frame.
extern "C" fn script_main() {
    let Some(vh) = vh() else { return };
    if !STARTED.swap(true, Ordering::Relaxed) {
        IN_FIBER.store(true, Ordering::Relaxed);
        if std::panic::catch_unwind(|| crate::larp_mod_main(&API)).is_err() {
            (vh.log_line)(c"[gta6coop] the mod failed to start (see its log)".as_ptr());
        }
    }
    loop {
        IN_FIBER.store(true, Ordering::Relaxed);
        begin_tick();
        let ticks: Vec<(TickFn, usize)> = lock(&TICKS).clone();
        for (f, user) in ticks {
            f(user as *mut c_void);
        }
        draw_panels(vh);
        if CAPTURE.load(Ordering::Relaxed) {
            (vh.block_input)(VH_BLOCK_KEYBOARD | VH_BLOCK_PAD_NAV);
        }
        TICKS_RUN.fetch_add(1, Ordering::Relaxed);
        IN_FIBER.store(false, Ordering::Relaxed);
        (vh.script_wait)(0);
    }
}

// ---- Spawning -------------------------------------------------------------

fn spawn(f: extern "C" fn(u64, VhVector3, f32, *mut Guid) -> i32, model: u64, at: Vector3, heading_degrees: f32) -> Option<Guid> {
    let mut out = Guid::default();
    let pos = VhVector3 { x: at.x, y: at.y, z: at.z, w: 0.0 };
    // The game's headings are radians. ViceHook waits for the entity (a
    // few frames, inside our fiber).
    let ok = f(model, pos, heading_degrees.rem_euclid(360.0).to_radians(), &mut out) != 0;
    (ok && out.is_some()).then_some(out)
}

/// A ped of `model`, made and waited for by ViceHook (the game's own async
/// create, with the task type it needs). Only from a tick.
pub fn spawn_ped(model: u64, at: Vector3, heading_degrees: f32) -> Option<Guid> {
    spawn(vh()?.spawn_ped, model, at, heading_degrees)
}

pub fn spawn_vehicle(model: u64, at: Vector3, heading_degrees: f32) -> Option<Guid> {
    spawn(vh()?.spawn_vehicle, model, at, heading_degrees)
}

// ---- Input ----------------------------------------------------------------

struct Input {
    down: [bool; 256],
    /// Went down since the last tick began.
    went_down: [bool; 256],
    /// What `went_down` held when this tick began: what the mod sees.
    pressed: [bool; 256],
    shift: bool,
    want_text: bool,
    text: VecDeque<u32>,
    pad: RawPad,
    pad_before: u32,
    pad_pressed: u32,
}

static INPUT: Mutex<Input> = Mutex::new(Input {
    down: [false; 256],
    went_down: [false; 256],
    pressed: [false; 256],
    shift: false,
    want_text: false,
    text: VecDeque::new(),
    pad: RawPad { connected: 0, buttons: 0, left_trigger: 0.0, right_trigger: 0.0, left_x: 0.0, left_y: 0.0, right_x: 0.0, right_y: 0.0 },
    pad_before: 0,
    pad_pressed: 0,
});

/// The character a key types on a US layout, or a control character for
/// Enter, Backspace, Escape and Tab. Enough for addresses, codes and names.
pub fn char_of(vk: u32, shift: bool) -> Option<char> {
    const SHIFTED_DIGITS: &[u8; 10] = b")!@#$%^&*(";
    let c = match vk {
        0x08 => '\u{8}',
        0x09 => '\t',
        0x0D => '\r',
        0x1B => '\u{1b}',
        0x20 => ' ',
        0x30..=0x39 if shift => SHIFTED_DIGITS[(vk - 0x30) as usize] as char,
        0x30..=0x39 => char::from(b'0' + (vk - 0x30) as u8),
        0x41..=0x5A if shift => char::from(b'A' + (vk - 0x41) as u8),
        0x41..=0x5A => char::from(b'a' + (vk - 0x41) as u8),
        0x60..=0x69 => char::from(b'0' + (vk - 0x60) as u8),
        0x6E => '.',
        0x6D => '-',
        0xBA => if shift { ':' } else { ';' },
        0xBB => if shift { '+' } else { '=' },
        0xBC => if shift { '<' } else { ',' },
        0xBD => if shift { '_' } else { '-' },
        0xBE => if shift { '>' } else { '.' },
        0xBF => if shift { '?' } else { '/' },
        0xDB => if shift { '{' } else { '[' },
        0xDD => if shift { '}' } else { ']' },
        _ => return None,
    };
    Some(c)
}

extern "C" fn on_key(key: u32, _repeats: u16, _scan: u8, _extended: i32, _alt: i32, was_down: i32, up_now: i32) {
    let mut i = lock(&INPUT);
    let k = (key & 0xff) as usize;
    let down = up_now == 0;
    if matches!(key, 0x10 | 0xA0 | 0xA1) {
        i.shift = down;
    }
    i.down[k] = down;
    if down {
        if was_down == 0 {
            i.went_down[k] = true;
        }
        // Held keys repeat in text, as anywhere.
        if i.want_text
            && let Some(c) = char_of(key, i.shift)
            && i.text.len() < 256
        {
            i.text.push_back(c as u32);
        }
    }
}

fn begin_tick() {
    let mut i = lock(&INPUT);
    i.pressed = std::mem::replace(&mut i.went_down, [false; 256]);
    let mut p = VhPad::default();
    let connected = vh().and_then(|v| v.pad).is_some_and(|f| f(&mut p) != 0);
    let x = u32::from(p.buttons);
    // XInput's bits to larp's (`larp_mod_api::pad`).
    let map = [
        (0x0010, pad::MENU),
        (0x0020, pad::VIEW),
        (0x1000, pad::A),
        (0x2000, pad::B),
        (0x4000, pad::X),
        (0x8000, pad::Y),
        (0x0001, pad::UP),
        (0x0002, pad::DOWN),
        (0x0004, pad::LEFT),
        (0x0008, pad::RIGHT),
        (0x0100, pad::LEFT_SHOULDER),
        (0x0200, pad::RIGHT_SHOULDER),
        (0x0040, pad::LEFT_STICK),
        (0x0080, pad::RIGHT_STICK),
    ];
    let buttons = map.iter().filter(|(xi, _)| x & xi != 0).fold(0, |b, (_, l)| b | l);
    let axis = |v: i16| (f32::from(v) / 32767.0).clamp(-1.0, 1.0);
    i.pad = RawPad {
        connected: u32::from(connected),
        buttons,
        left_trigger: f32::from(p.left_trigger) / 255.0,
        right_trigger: f32::from(p.right_trigger) / 255.0,
        left_x: axis(p.thumb_lx),
        left_y: axis(p.thumb_ly),
        right_x: axis(p.thumb_rx),
        right_y: axis(p.thumb_ry),
    };
    i.pad_pressed = buttons & !i.pad_before;
    i.pad_before = buttons;
}

// ---- The table ------------------------------------------------------------

static TICKS: Mutex<Vec<(TickFn, usize)>> = Mutex::new(Vec::new());
static UNLOADS: Mutex<Vec<(TickFn, usize)>> = Mutex::new(Vec::new());
static EXISTS: Mutex<Option<HashMap<u64, bool>>> = Mutex::new(None);

fn text_of(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: by the ABI, a NUL-ended string.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

extern "C" fn log(module: *const c_char, text: *const c_char) {
    if let Some(v) = vh() {
        (v.log_line)(cstring(&format!("[{}] {}", text_of(module), text_of(text))).as_ptr());
    }
}

extern "C" fn on_tick(tick: TickFn, user: *mut c_void) {
    lock(&TICKS).push((tick, user as usize));
}

extern "C" fn native_exists(hash: u64) -> bool {
    let Some(v) = vh() else { return false };
    *lock(&EXISTS).get_or_insert_with(HashMap::new).entry(hash).or_insert_with(|| (v.native_exists)(hash) != 0)
}

extern "C" fn invoke(hash: u64, args: *const u64, count: u32, result: *mut u64) -> bool {
    let Some(v) = vh() else { return false };
    if !IN_FIBER.load(Ordering::Relaxed) || count > 32 || !native_exists(hash) {
        return false;
    }
    (v.native_init)(hash);
    for i in 0..count as usize {
        // SAFETY: `count` slots, by the ABI.
        (v.native_push64)(unsafe { *args.add(i) });
    }
    let r = (v.native_call)();
    if !result.is_null() {
        for i in 0..4 {
            // SAFETY: four result slots, by the ABI; ViceHook gives up to 16.
            unsafe { *result.add(i) = if r.is_null() { 0 } else { *r.add(i) } };
        }
    }
    true
}

extern "C" fn key_pressed(vk: u32) -> bool {
    lock(&INPUT).pressed[(vk & 0xff) as usize]
}

extern "C" fn key_down(vk: u32) -> bool {
    lock(&INPUT).down[(vk & 0xff) as usize]
}

extern "C" fn tick_count() -> u64 {
    TICKS_RUN.load(Ordering::Relaxed)
}

extern "C" fn on_command(name: *const c_char, _: CommandFn, _: *mut c_void) {
    if let Some(v) = vh() {
        let line = format!("[gta6coop] `mod {}` is not available under ViceHook (it has no command line): use the co-op menu (F1 unless settings.txt says otherwise)", text_of(name));
        (v.log_line)(cstring(&line).as_ptr());
    }
}

extern "C" fn reply(text: *const c_char) {
    log(c"gta6coop".as_ptr(), text);
}

extern "C" fn notify(text: *const c_char, _ms: u32) {
    if let Some(v) = vh() {
        (v.notify)(cstring(&text_of(text)).as_ptr());
    }
}

extern "C" fn capture_input(on: bool) {
    CAPTURE.store(on, Ordering::Relaxed);
}

extern "C" fn get_pad(out: *mut RawPad) -> bool {
    let p = lock(&INPUT).pad;
    if !out.is_null() {
        // SAFETY: the caller's RawPad.
        unsafe { *out = p };
    }
    p.connected != 0
}

extern "C" fn pad_pressed(buttons: u32) -> bool {
    lock(&INPUT).pad_pressed & buttons != 0
}

static DATA_DIR: OnceLock<CString> = OnceLock::new();

/// `mods\gta6coop` beside ViceHook.dll. (Plugins run from copies in
/// %TEMP%\ViceHook, so our own file's folder is not the place.)
pub fn data_folder() -> PathBuf {
    // SAFETY: a NUL-ended wide string.
    let vh_module = unsafe { GetModuleHandleW(wide("ViceHook.dll").as_ptr()) };
    let base = if vh_module.is_null() { None } else { module_path(vh_module) };
    let dir = base.and_then(|p| p.parent().map(|d| d.join("gta6coop"))).unwrap_or_else(|| std::env::temp_dir().join("gta6coop"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

extern "C" fn data_dir() -> *const c_char {
    DATA_DIR.get_or_init(|| cstring(&data_folder().to_string_lossy())).as_ptr()
}

extern "C" fn on_unload(f: TickFn, user: *mut c_void) {
    lock(&UNLOADS).push((f, user as usize));
}

extern "C" fn seconds() -> f64 {
    LOADED_AT.get().map_or(0.0, |t| t.elapsed().as_secs_f64())
}

extern "C" fn on_script_start(_: ScriptStartFn, _: *mut c_void) {}

extern "C" fn bare_content(_: bool) {}

extern "C" fn want_text(on: bool) {
    let mut i = lock(&INPUT);
    i.want_text = on;
    if !on {
        i.text.clear();
    }
}

extern "C" fn typed(out: *mut u32, max: u32) -> u32 {
    let mut i = lock(&INPUT);
    let n = (max as usize).min(i.text.len());
    for k in 0..n {
        let c = i.text.pop_front().unwrap_or(0);
        // SAFETY: room for `max`, by the ABI.
        unsafe { *out.add(k) = c };
    }
    n as u32
}

// ---- Panels ---------------------------------------------------------------

struct OwnedSpan {
    text: CString,
    chars: usize,
    column: u16,
    tone: u8,
    rgb: [u8; 3],
}

struct OwnedRow {
    spans: Vec<OwnedSpan>,
    band: u8,
    rgb: [u8; 3],
    value: u16,
}

struct OwnedPanel {
    columns: u16,
    rows: Vec<OwnedRow>,
}

static PANELS: Mutex<[Option<OwnedPanel>; 2]> = Mutex::new([None, None]);

extern "C" fn show_panel(surface: u32, columns: u16, rows: *const RawRow, row_count: u32) -> bool {
    if surface > 1 || (rows.is_null() && row_count > 0) || columns == 0 {
        return false;
    }
    // SAFETY: `row_count` rows, each with `span_count` spans, by the ABI.
    let rows = if row_count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(rows, row_count as usize) } };
    let owned = rows
        .iter()
        .map(|r| {
            let spans = if r.span_count == 0 || r.spans.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(r.spans, r.span_count as usize) } };
            OwnedRow {
                spans: spans
                    .iter()
                    .map(|s| {
                        let t = text_of(s.text);
                        OwnedSpan { chars: t.chars().count(), text: cstring(&t), column: s.column, tone: s.tone, rgb: s.rgb }
                    })
                    .collect(),
                band: r.band,
                rgb: r.rgb,
                value: r.value,
            }
        })
        .collect();
    lock(&PANELS)[surface as usize] = Some(OwnedPanel { columns, rows: owned });
    true
}

extern "C" fn hide_panel(surface: u32) {
    if let Some(p) = lock(&PANELS).get_mut(surface as usize) {
        *p = None;
    }
}

fn rgba(rgb: [u8; 3], a: u8) -> u32 {
    u32::from(rgb[0]) << 24 | u32::from(rgb[1]) << 16 | u32::from(rgb[2]) << 8 | u32::from(a)
}

fn tone_colour(tone: u8, rgb: [u8; 3]) -> u32 {
    match tone {
        1 => 0xFFFF_FFFF,
        2 => 0x9AA0_A6FF,
        3 => 0x8CC8_FFFF,
        4 => 0x7EE0_8AFF,
        5 => 0xF2C1_4EFF,
        6 => 0xF39C_4BFF,
        7 => rgba(rgb, 0xFF),
        _ => 0xE6E6_E6FF,
    }
}

/// Width of one grid column, height of a row and of its text, as fractions
/// of the window.
const COLUMN_W: f32 = 0.0064;
const ROW_H: f32 = 0.027;
const RULE_H: f32 = 0.010;
const TEXT_H: f32 = 0.019;

fn row_height(band: u8) -> f32 {
    match band {
        3 => RULE_H,
        4 => ROW_H * 1.8,
        _ => ROW_H,
    }
}

/// Text, x, y, scale and colour of one label.
type Label = (CString, f32, f32, f32, u32);

/// Text placed on the screen for this frame only (a name over a head).
static LABELS: Mutex<Vec<Label>> = Mutex::new(Vec::new());

/// Draws `text` centred at (`x`, `y`) on screen (0 to 1) this frame, `scale`
/// times the panel text size, in `rgba`. False outside ViceHook (larp has
/// no way to draw text at a point).
pub fn label(text: &str, x: f32, y: f32, scale: f32, rgba: u32) -> bool {
    if !active() {
        return false;
    }
    let Ok(text) = CString::new(text) else { return false };
    lock(&LABELS).push((text, x, y, scale, rgba));
    true
}

fn draw_panels(vh: &Vh) {
    for (text, x, y, scale, colour) in lock(&LABELS).drain(..) {
        (vh.draw_text)(text.as_ptr(), x, y, TEXT_H * scale, colour, 1);
    }
    let panels = lock(&PANELS);
    for (surface, panel) in panels.iter().enumerate() {
        let Some(p) = panel else { continue };
        let width = f32::from(p.columns) * COLUMN_W;
        let (x0, y0) = if surface == 0 { (0.015, 0.12) } else { (0.985 - width, 0.03) };
        let height: f32 = p.rows.iter().map(|r| row_height(r.band)).sum::<f32>() + 0.008;
        (vh.draw_rect)(x0, y0, width, height, 0x0E12_17D8);
        let mut y = y0 + 0.004;
        for r in &p.rows {
            let h = row_height(r.band);
            match r.band {
                1 => (vh.draw_rect)(x0, y, width, h, 0x2B5C_9AF0),
                2 => (vh.draw_rect)(x0, y, width, h, 0x3E78_B8C0),
                3 => (vh.draw_rect)(x0 + COLUMN_W, y + h / 2.0, width - 2.0 * COLUMN_W, 0.0015, 0xFFFF_FF40),
                5 => {
                    let fill = f32::from(r.value) / 65535.0;
                    (vh.draw_rect)(x0 + COLUMN_W, y + h * 0.35, (width - 2.0 * COLUMN_W) * fill, h * 0.3, rgba(r.rgb, 0xE0));
                }
                _ => {}
            }
            let size = if r.band == 4 { TEXT_H * 1.8 } else { TEXT_H };
            for s in &r.spans {
                // A span ending at the right edge (a menu value) is drawn
                // right-aligned there.
                let right = s.column > 1 && usize::from(s.column) + s.chars + 1 >= usize::from(p.columns);
                let (x, align) = if right { (x0 + width - COLUMN_W, 2) } else { (x0 + f32::from(s.column) * COLUMN_W, 0) };
                (vh.draw_text)(s.text.as_ptr(), x, y + (h - size) / 2.0, size, tone_colour(s.tone, s.rgb), align);
            }
            y += h;
        }
    }
}

static API: Api = Api {
    size: std::mem::size_of::<Api>() as u32,
    version: VERSION,
    log,
    on_tick,
    invoke,
    key_pressed,
    key_down,
    native_exists,
    tick_count,
    on_command,
    reply,
    show_panel,
    hide_panel,
    notify,
    capture_input,
    pad: get_pad,
    pad_pressed,
    data_dir,
    on_unload,
    seconds,
    on_script_start,
    bare_content,
    want_text,
    typed,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_type_what_a_us_keyboard_types() {
        let typed: String = [0x31, 0x30, 0xBE, 0x30, 0xBE, 0x30, 0xBE, 0x32].iter().filter_map(|&k| char_of(k, false)).collect();
        assert_eq!(typed, "10.0.0.2");
        assert_eq!(char_of(0xBA, true), Some(':'));
        assert_eq!(char_of(0x41, false), Some('a'));
        assert_eq!(char_of(0x41, true), Some('A'));
        assert_eq!(char_of(0x6E, false), Some('.'));
        assert_eq!(char_of(0x0D, false), Some('\r'));
        assert_eq!(char_of(0x70, false), None);
    }

    #[test]
    fn colours_are_rgba() {
        assert_eq!(rgba([0x12, 0x34, 0x56], 0x78), 0x1234_5678);
        assert_eq!(tone_colour(7, [1, 2, 3]), 0x0102_03FF);
    }

    #[test]
    fn not_under_vicehook_nothing_is_called() {
        assert!(!active());
        assert!(!invoke(1, std::ptr::null(), 0, std::ptr::null_mut()));
        assert!(spawn_ped(1, Vector3::new(0.0, 0.0, 0.0), 0.0).is_none());
    }
}
