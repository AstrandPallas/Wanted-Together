//! Research: the game's own UI data objects (docs/phone-in-phone.md, Test 13).
//!
//! A phone app's screen links its elements to fields of a named object a
//! script registers (`_REGISTER_OBJECT`), and the script tells the screen
//! of a change by passing the field's address to
//! `_EVENTS_UI_NOTIFY_FIELD_CHANGED`. The picture app's object is
//! `UiTextureDisplayOnly` (registered by `gamemodes`): `_textureDisplayTxd`
//! (i64) at +0x28 and `_textureDisplayTxn` (i32) at +0x30.
//!
//! Test 13 found `UiTextureDisplayOnly` is never registered in play, but
//! Weather's `UiWeatherApp` is, the moment the Weather tile opens (and is
//! let go when it closes). It has picture fields of the kind the screen's
//! `TiledTextureId` takes, the same name64 key VISE files our pictures
//! under: `_currentIconTiledTextureId` (i64) at +0x30. So the picture
//! app's image is bound to that field, and the mod writes our picture's
//! key there and announces it as the game's script does.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::debug::dlog;
use crate::glass::readable;
use crate::vicehook;

const REGISTER_OBJECT: u64 = 0xa6f1_6282_0ac1_73a1;
const REGISTER_TYPE: u64 = 0x5af1_636d_a00f_3260;
const NOTIFY: u64 = 0x635b_9dbe_c306_df1d;
const NOTIFY_BY_HASH: u64 = 0x329e_e9ee_5730_da8c;
const UNREGISTER_OBJECT: u64 = 0x74ec_2c52_5d39_9f5c;
/// Natives scripts call every frame, tried in order: the first ViceHook
/// lets the mod watch runs its watcher on the script thread while scripts
/// run, where they announce fields. (Test 18 asked with an old hash for
/// `GET_GAME_TIMER` and was refused.)
/// The lock's take reads the game's TLS array here (`mov rax, gs:[0x58]`
/// in the file, a call to larp's helper in memory).
const TLS_READ_AT: usize = 0x4B52;
/// The game TLS block's current-allocator pointer.
const ALLOCATOR_AT: usize = 0x1470;

const EVERY_FRAME: [(u64, &str); 3] = [
    (larp_mod_api::natives::GET_GAME_TIMER, "GET_GAME_TIMER"),
    (larp_mod_api::natives::PLAYER_PED_ID, "PLAYER_PED_ID"),
    (larp_mod_api::natives::GET_ID_OF_THIS_THREAD, "GET_ID_OF_THIS_THREAD"),
];

/// A picture waiting to be put in a field and announced from the script
/// thread: the field's address (0 = none) and the key.
static PENDING_AT: AtomicUsize = AtomicUsize::new(0);
static PENDING_KEY: AtomicU64 = AtomicU64::new(0);
/// The pending announce leaves the field as it is (Test 21: is it the
/// announce that freezes, or the screen taking our picture?).
static PENDING_DRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// When the last announce was queued (ms), for the watchdog's report.
static QUEUED_AT: AtomicU64 = AtomicU64::new(0);
/// The handler's pieces, checked on the mod's tick: lock, take, changed,
/// release (0 = not checked yet).
static PIECES: [AtomicUsize; 4] = [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)];
/// Announcements made on the script thread.
static ANNOUNCED: AtomicU64 = AtomicU64::new(0);

/// Runs on the script thread after a script's `GET_GAME_TIMER`. Test 17
/// took the UI lock on ViceHook's tick and the game froze (the lock is per
/// thread and another thread held it then); scripts take it here safely.
extern "C" fn on_timer(_id: u64, _args: *const u64, _argc: i32, _ret: *const u64) {
    if SCRIPT_THREAD.load(Ordering::Relaxed) == 0 {
        SCRIPT_THREAD.store(game_thread_id().unwrap_or(u64::MAX), Ordering::Relaxed);
        UI_OWNER.store(ui_owner().unwrap_or(u64::MAX), Ordering::Relaxed);
    }
    // Test 24: back on the script thread (Test 22 hung here in the change
    // itself; Test 23 showed other threads lack the game's allocator). The
    // watchdog reads this thread's stack if an announce doesn't come back.
    announce_from_here();
    send_from_here();
}

/// The phone's UI script events (Test 33 caught the home screen's Select
/// sending one): `0x141b96760(dispatcher, channel, &event)`, the dispatcher
/// the global at `DISPATCHER_RVA`. An event is 24 bytes; the phone script
/// reads its hash at +8, and takes any hash but `LaunchFocusedApp` as "open
/// the app with this id".
const SEND_EVENT_RVA: usize = 0x01B9_6760;
const SEND_EVENT_START: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x78, 0x01, 0x00, 0x00];
/// `mov rdi, [rip + 0x5203345]` in the Select op's code, which loads the
/// dispatcher from `DISPATCHER_RVA`.
const DISPATCHER_LOAD_RVA: usize = 0x022F_8EF4;
const DISPATCHER_LOAD: [u8; 7] = [0x48, 0x8B, 0x3D, 0x45, 0x33, 0x20, 0x05];
const DISPATCHER_RVA: usize = 0x074F_C240;
/// joaat("CELLPHONE").
pub const CELLPHONE: u32 = 0xC44A_10D7;
/// A tile press's event's first word (from `0x142a52a70`, the Accept input).
const ACCEPT_KIND: u32 = 0xB841_988C;
/// The game TLS field the sender branches on: set, it hands the event to
/// listeners at once; 0 (every tile press), it queues it.
const QUEUE_FIELD: usize = 0x1478;

static EVENT_HASH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static EVENT_SENDER: AtomicUsize = AtomicUsize::new(0);
static EVENT_DISPATCHER: AtomicUsize = AtomicUsize::new(0);
static EVENTS_SENT: AtomicU64 = AtomicU64::new(0);

type SendEventFn = unsafe extern "win64" fn(usize, u32, *const [u32; 6]);

/// Queues a `CELLPHONE` script event carrying `hash`, to be sent on the
/// next game script thread that has the game's allocator. Checks this
/// build's code first.
/// The event sender's address in this build, once its bytes check out.
pub fn phone_event_sender() -> Option<usize> {
    let base = vicehook::game_base()?;
    bytes_at(base + SEND_EVENT_RVA, &SEND_EVENT_START).ok()?;
    Some(base + SEND_EVENT_RVA)
}

pub fn send_phone_event(hash: u32) -> Result<(), String> {
    let base = vicehook::game_base().ok_or("no game base")?;
    bytes_at(base + SEND_EVENT_RVA, &SEND_EVENT_START).map_err(|e| format!("the event sender: {e}"))?;
    bytes_at(base + DISPATCHER_LOAD_RVA, &DISPATCHER_LOAD).map_err(|e| format!("the dispatcher's load: {e}"))?;
    let dispatcher = read_bytes::<8>(base + DISPATCHER_RVA).map(usize::from_le_bytes).ok_or("the dispatcher's global isn't readable")?;
    if dispatcher == 0 || !readable(dispatcher, 0x48) {
        return Err(format!("the dispatcher {dispatcher:#x} isn't readable"));
    }
    EVENT_SENDER.store(base + SEND_EVENT_RVA, Ordering::Release);
    EVENT_DISPATCHER.store(dispatcher, Ordering::Release);
    EVENT_HASH.store(hash, Ordering::Release);
    Ok(())
}

/// How many phone events were sent, and whether one still waits.
pub fn phone_events() -> (u64, bool) {
    (EVENTS_SENT.load(Ordering::Relaxed), EVENT_HASH.load(Ordering::Relaxed) != 0)
}

fn send_from_here() {
    let hash = EVENT_HASH.load(Ordering::Acquire);
    if hash == 0 || game_allocator().is_none() {
        return;
    }
    if EVENT_HASH.compare_exchange(hash, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    let sender = EVENT_SENDER.load(Ordering::Acquire);
    let dispatcher = EVENT_DISPATCHER.load(Ordering::Acquire);
    if sender == 0 || dispatcher == 0 {
        return;
    }
    // Test 36: a tile press's event is [0xb841988c, 0, hash, 0, 0, 0] (the
    // first word the Accept input's kind), and it is sent from threads whose
    // game TLS +0x1478 is 0: the sender then queues it. Ours went out with
    // +0x1478 set (the script thread), down the sender's other path, and the
    // phone never acted on it. So: the same first word, and +0x1478 cleared
    // for the call.
    let event: [u32; 6] = [ACCEPT_KIND, 0, hash, 0, 0, 0];
    let Some(block) = game_tls_block() else { return };
    let field = block + QUEUE_FIELD;
    if !readable(field, 8) {
        return;
    }
    // SAFETY: the sender's bytes and the dispatcher were checked on the
    // tick; it is the game's own (any thread with the game's TLS sends with
    // it, Test 33), and this is a game script thread with its allocator.
    // The TLS field is this thread's own, put back right after.
    unsafe {
        let old = std::ptr::read_volatile(field as *const u64);
        std::ptr::write_volatile(field as *mut u64, 0);
        let send = std::mem::transmute::<usize, SendEventFn>(sender);
        send(dispatcher, CELLPHONE, &event);
        std::ptr::write_volatile(field as *mut u64, old);
    }
    EVENTS_SENT.fetch_add(1, Ordering::Relaxed);
}

static ANNOUNCER_TID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ANNOUNCER_GAME_ID: AtomicU64 = AtomicU64::new(0);
/// The announcing fiber's stack pointer as the change is called: scripts
/// run as fibers (Test 25), so a parked one is read from memory below it.
static ANNOUNCE_RSP: AtomicUsize = AtomicUsize::new(0);

/// The return addresses below `rsp` (the frames the change called, outer
/// first), as game RVAs or module+offset.
fn frames_below(rsp: usize) -> String {
    let Some(base) = vicehook::game_base() else { return "no game base".into() };
    let region = |a: usize| match crate::glass::region_of(a) {
        Some((b, n, st, pr)) => format!("[{b:#x}+{n:#x} state {st:#x} protect {pr:#x}]"),
        None => "[unknown]".into(),
    };
    let mut out = vec![format!("region at rsp {} below {}", region(rsp), region(rsp - 8))];
    // The callers above rsp, nearest first: whose stack this is.
    let mut above = Vec::new();
    let mut at = rsp;
    while at < rsp + 0x4000 && above.len() < 30 {
        if !readable(at, 8) {
            break;
        }
        // SAFETY: checked readable.
        let v = unsafe { std::ptr::read(at as *const usize) };
        if (base..base + 0x1400_0000).contains(&v) {
            above.push(format!("game+{:#x}@+{:#x}", v - base, at - rsp));
        } else if let Some(m) = crate::glass::module_of(v) {
            above.push(format!("{m}@+{:#x}", at - rsp));
        }
        at += 8;
    }
    out.push(format!("callers above: {}", above.join(" ")));
    out.push("frames below:".into());
    let mut at = rsp;
    while at >= rsp.saturating_sub(0x6000) && out.len() < 63 {
        at -= 8;
        if !readable(at, 8) {
            break;
        }
        // SAFETY: checked readable.
        let v = unsafe { std::ptr::read(at as *const usize) };
        if (base..base + 0x1400_0000).contains(&v) {
            out.push(format!("game+{:#x}@-{:#x}", v - base, rsp - at));
        } else if let Some(m) = crate::glass::module_of(v) {
            out.push(format!("{m}@-{:#x}", rsp - at));
        }
    }
    out.join(" ")
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut std::ffi::c_void;
    fn SuspendThread(thread: *mut std::ffi::c_void) -> u32;
    fn ResumeThread(thread: *mut std::ffi::c_void) -> u32;
    fn GetThreadContext(thread: *mut std::ffi::c_void, context: *mut Context) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    fn AddVectoredExceptionHandler(first: u32, handler: extern "system" fn(*const usize) -> i32) -> *mut std::ffi::c_void;
}

/// x64 `CONTEXT`: 1232 bytes, 16-aligned; only the control registers are
/// asked for and read.
#[repr(C, align(16))]
struct Context {
    bytes: [u8; 1232],
}

/// Where a stuck thread is: its RIP and the return addresses on its stack
/// that point into the game (as RVAs) or into another module.
fn where_is(tid: u32) -> String {
    const SUSPEND_GET_CONTEXT: u32 = 0x0002 | 0x0008;
    const CONTEXT_CONTROL: u32 = 0x0010_0001;
    let Some(base) = vicehook::game_base() else { return "no game base".into() };
    // SAFETY: Win32 calls on a thread of this process; the thread is
    // resumed before the handle is closed, and only its stack is read.
    unsafe {
        let h = OpenThread(SUSPEND_GET_CONTEXT, 0, tid);
        if h.is_null() {
            return format!("thread {tid} can't be opened");
        }
        let mut ctx = Context { bytes: [0; 1232] };
        ctx.bytes[0x30..0x34].copy_from_slice(&CONTEXT_CONTROL.to_le_bytes());
        let mut out;
        if SuspendThread(h) != u32::MAX {
            if GetThreadContext(h, &mut ctx) != 0 {
                let rsp = u64::from_le_bytes(ctx.bytes[0x98..0xa0].try_into().unwrap_or_default()) as usize;
                let rip = u64::from_le_bytes(ctx.bytes[0xf8..0x100].try_into().unwrap_or_default()) as usize;
                let name = |a: usize| {
                    if (base..base + 0x1400_0000).contains(&a) {
                        Some(format!("game+{:#x}", a - base))
                    } else {
                        crate::glass::module_of(a)
                    }
                };
                out = format!("rip {}", name(rip).unwrap_or(format!("{rip:#x}")));
                let mut found = 0;
                for i in 0..4096 {
                    let at = rsp + i * 8;
                    if !readable(at, 8) {
                        break;
                    }
                    let v = std::ptr::read(at as *const usize);
                    if let Some(n) = name(v) {
                        out.push_str(&format!(" <- {n}"));
                        found += 1;
                        if found >= 40 {
                            break;
                        }
                    }
                }
            } else {
                out = "its context can't be read".into();
            }
            ResumeThread(h);
        } else {
            out = "it can't be paused".into();
        }
        CloseHandle(h);
        out
    }
}

/// The game's id of the script thread and of the UI's own thread.
static SCRIPT_THREAD: AtomicU64 = AtomicU64::new(0);
static UI_OWNER: AtomicU64 = AtomicU64::new(0);
/// The UI manager pointer's global (`0x140787a40` returns it) and the
/// game's thread id in a thread's TLS block (`0x144de8620` reads it).
const UI_MANAGER_RVA: usize = 0x09E2_4DA8;
const THREAD_ID_AT: usize = 0x410;

/// Where the lock's take reads the game's TLS array (`gs:[0x58]` in the
/// file): larp swaps that read for a call to its own helper, which returns
/// `gs:[0x58] + 0x70` (slot 14), so the game's block isn't in slot 0 (read
/// from the Test 26 snapshot). The slot's offset, from that helper's bytes.
fn game_tls_slot() -> Option<usize> {
    static SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);
    let known = SLOT.load(Ordering::Relaxed);
    if known != usize::MAX {
        return Some(known);
    }
    let read = vicehook::game_base()? + TLS_READ_AT;
    let code = read_bytes::<9>(read)?;
    let slot = if code == [0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0, 0, 0] {
        0
    } else if code[0] == 0xe8 {
        let rel = i32::from_le_bytes(code[1..5].try_into().ok()?);
        let helper = (read as isize + 5 + rel as isize) as usize;
        let h = read_bytes::<17>(helper)?;
        // mov rax, gs:[0x58]; lea rax, [rax + disp32]; ret
        if h[..12] != [0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0, 0, 0, 0x48, 0x8d, 0x80] || h[16] != 0xc3 {
            return None;
        }
        u32::from_le_bytes(h[12..16].try_into().ok()?) as usize
    } else {
        return None;
    };
    SLOT.store(slot, Ordering::Relaxed);
    Some(slot)
}

fn read_bytes<const N: usize>(at: usize) -> Option<[u8; N]> {
    // SAFETY: checked readable.
    readable(at, N).then(|| unsafe { std::ptr::read_unaligned(at as *const [u8; N]) })
}

fn game_tls_block() -> Option<usize> {
    let slot = game_tls_slot()?;
    let tls: usize;
    // SAFETY: reads the TEB's ThreadLocalStoragePointer, always present.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) tls, options(nostack, readonly, preserves_flags)) };
    if tls == 0 || !readable(tls + slot, 8) {
        return None;
    }
    // SAFETY: checked readable.
    let block = unsafe { std::ptr::read((tls + slot) as *const usize) };
    (block != 0 && readable(block, ALLOCATOR_AT + 8)).then_some(block)
}

/// A u64 of this thread's game TLS block at `offset`, if it has one.
pub(crate) fn game_tls_field(offset: usize) -> Option<u64> {
    let block = game_tls_block()?;
    readable(block + offset, 8).then(|| {
        // SAFETY: checked readable.
        unsafe { std::ptr::read((block + offset) as *const u64) }
    })
}

/// The game's current allocator on this thread: the change looks the
/// field up through it and faults without one (Tests 23 and 26).
fn game_allocator() -> Option<usize> {
    let block = game_tls_block()?;
    // SAFETY: checked readable with the block.
    let a = unsafe { std::ptr::read((block + ALLOCATOR_AT) as *const usize) };
    (a != 0).then_some(a)
}

fn game_thread_id() -> Option<u64> {
    let block = game_tls_block()?;
    // SAFETY: checked readable with the block.
    Some(unsafe { std::ptr::read((block + THREAD_ID_AT) as *const u64) })
}

fn ui_owner() -> Option<u64> {
    let g = vicehook::game_base()? + UI_MANAGER_RVA;
    if !readable(g, 8) {
        return None;
    }
    // SAFETY: checked readable.
    let mgr = unsafe { std::ptr::read(g as *const usize) };
    if mgr == 0 || !readable(mgr + 8, 8) {
        return None;
    }
    // SAFETY: checked readable.
    Some(unsafe { std::ptr::read((mgr + 8) as *const u64) })
}

/// One announce from the mod's own thread, if the UI lock is free now.
/// Off the UI's thread the game copies the value and queues the change for
/// the UI to take on its own thread.
/// Runs on the script thread (Test 23 crashed on the mod's own: the game's
/// copy of the value finds the field's allocation with the thread's game
/// allocator, which only game threads have).
fn announce_from_here() {
    let at = PENDING_AT.load(Ordering::Acquire);
    if at == 0 {
        return;
    }
    let p: [usize; 4] = std::array::from_fn(|i| PIECES[i].load(Ordering::Acquire));
    // The lock reads this thread's slot in the game's TLS block: without
    // one, it would crash.
    if p.contains(&0) || !readable(at, 8) || !readable(p[0], 0x20) {
        return;
    }
    // Test 26's snapshot: without the game's allocator the change faults,
    // ViceHook drops the watcher, and the UI lock stays held for good.
    if game_allocator().is_none() {
        NO_ALLOCATOR.fetch_add(1, Ordering::Relaxed);
        return;
    }
    // SAFETY: checked readable.
    let word = unsafe { std::ptr::read_volatile(p[0] as *const u64) };
    LAST_WORD.store(word, Ordering::Relaxed);
    LAST_ME.store(game_thread_id().unwrap_or(u64::MAX), Ordering::Relaxed);
    if word != LOCK_FREE {
        BUSY.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if PENDING_AT.compare_exchange(at, 0, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    // SAFETY: `at` is Weather's live picture field (checked readable), the
    // pieces are this build's (checked against the game file on the tick):
    // the handler's own body.
    unsafe {
        if !PENDING_DRY.load(Ordering::Acquire) {
            std::ptr::write_unaligned(at as *mut u64, PENDING_KEY.load(Ordering::Acquire));
        }
        let take = std::mem::transmute::<usize, PieceFn>(p[1]);
        let changed = std::mem::transmute::<usize, PieceFn>(p[2]);
        let release = std::mem::transmute::<usize, PieceFn>(p[3]);
        // Test 24 noted the thread on every GET_GAME_TIMER, and other
        // threads call it too: only the one announcing is noted now.
        ANNOUNCER_TID.store(GetCurrentThreadId(), Ordering::Relaxed);
        ANNOUNCER_GAME_ID.store(game_thread_id().unwrap_or(u64::MAX), Ordering::Relaxed);
        UI_OWNER.store(ui_owner().unwrap_or(u64::MAX), Ordering::Relaxed);
        step(1);
        take(p[0]);
        let rsp: usize;
        std::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
        ANNOUNCE_RSP.store(rsp, Ordering::Relaxed);
        step(2);
        changed(at);
        step(3);
        release(p[0]);
        step(0);
    }
    ANNOUNCED.fetch_add(1, Ordering::Relaxed);
    if PENDING_DRY.load(Ordering::Acquire) {
        DRY_DONE.fetch_add(1, Ordering::Relaxed);
    }
}

/// Dry announces made.
static DRY_DONE: AtomicU64 = AtomicU64::new(0);

/// The UI lock's word when no thread holds it.
const LOCK_FREE: u64 = 0xffff_ffff_0000_0000;
/// Announces skipped because another thread held the lock.
/// Until when (`now_ms`) every UI object the game registers or lets go is
/// logged: which screen a tile opens shows in what comes and goes.
static TRACE_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Logs every UI object registered or let go for the next `ms`.
pub fn trace_objects_for(ms: u64) {
    TRACE_UNTIL.store(now_ms() + ms, Ordering::Relaxed);
}

static NO_ALLOCATOR: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static LAST_WORD: AtomicU64 = AtomicU64::new(0);
static LAST_ME: AtomicU64 = AtomicU64::new(0);
/// Where the announce is: 0 not in it, 1 taking the lock, 2 announcing,
/// 3 letting the lock go; and when it got there (ms since start).
static STEP: AtomicU64 = AtomicU64::new(0);
static STEP_AT: AtomicU64 = AtomicU64::new(0);
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    STARTED.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

fn step(n: u64) {
    STEP_AT.store(now_ms(), Ordering::Relaxed);
    STEP.store(n, Ordering::Release);
}

/// Logs where an announce is stuck if one doesn't come back in 2 s (the
/// game freezes then, but this thread still writes the log).
/// What a fault inside our announce looked like (Test 28): code, rip,
/// faulting address, then rax rcx rdx rbx rsi rdi r8 r9.
static FAULT: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
/// Game return addresses (RVAs) on the stack at the fault, nearest first.
static FAULT_STACK: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static FAULT_FREED: AtomicU64 = AtomicU64::new(0);

/// Sees a fault before ViceHook's guard does. Only on the announcing
/// thread mid-announce: notes it, gives the UI lock back (the code that
/// took it won't run again, and a held lock froze the game in Tests
/// 22-27), and lets the fault go on to ViceHook as before.
extern "system" fn on_fault(pointers: *const usize) -> i32 {
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: plain Win32 call.
    let me = unsafe { GetCurrentThreadId() };
    if STEP.load(Ordering::Acquire) == 0 || ANNOUNCER_TID.load(Ordering::Relaxed) != me || pointers.is_null() {
        return CONTINUE_SEARCH;
    }
    // SAFETY: Windows hands the handler valid EXCEPTION_POINTERS.
    unsafe {
        let record = *pointers as *const u8;
        let context = *pointers.add(1) as *const u8;
        let code = std::ptr::read_unaligned(record as *const u32) as u64;
        let params = std::ptr::read_unaligned(record.add(0x18) as *const u32);
        let addr = if params >= 2 { std::ptr::read_unaligned(record.add(0x28) as *const u64) } else { 0 };
        let reg = |at: usize| std::ptr::read_unaligned(context.add(at) as *const u64);
        let values = [code, reg(0xF8), addr, reg(0x78), reg(0x80), reg(0x88), reg(0x90), reg(0xA8), reg(0xB0), reg(0xB8), reg(0xC0)];
        for (slot, v) in FAULT.iter().zip(values) {
            slot.store(v, Ordering::Relaxed);
        }
        if let Some(base) = vicehook::game_base() {
            let rsp = reg(0x98) as usize;
            let mut n = 0;
            let mut at = rsp;
            while at < rsp + 0x1000 && n < FAULT_STACK.len() && readable(at, 8) {
                let v = std::ptr::read(at as *const usize);
                if (base..base + 0x1400_0000).contains(&v) {
                    FAULT_STACK[n].store((v - base) as u64, Ordering::Relaxed);
                    n += 1;
                }
                at += 8;
            }
        }
        let lock = PIECES[0].load(Ordering::Acquire);
        let release = PIECES[3].load(Ordering::Acquire);
        if lock != 0 && release != 0 {
            let release = std::mem::transmute::<usize, PieceFn>(release);
            for _ in 0..4 {
                if std::ptr::read_volatile(lock as *const u64) >> 32 != me as u64 {
                    break;
                }
                release(lock);
                FAULT_FREED.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    step(0);
    CONTINUE_SEARCH
}

fn fault_report() -> Option<String> {
    let v: Vec<u64> = FAULT.iter().map(|f| f.load(Ordering::Relaxed)).collect();
    if v[0] == 0 {
        return None;
    }
    let base = vicehook::game_base().unwrap_or(0) as u64;
    let rip = if base != 0 && (base..base + 0x1400_0000).contains(&v[1]) { format!("game+{:#x}", v[1] - base) } else { format!("{:#x}", v[1]) };
    let stack: Vec<String> = FAULT_STACK.iter().map(|f| f.load(Ordering::Relaxed)).take_while(|&r| r != 0).map(|r| format!("{r:#x}")).collect();
    Some(format!(
        "fault {:#x} at {rip} reading/writing {:#x}; rax {:#x} rcx {:#x} rdx {:#x} rbx {:#x} rsi {:#x} rdi {:#x} r8 {:#x} r9 {:#x}; game frames on the stack: {}; UI lock given back {} time(s)",
        v[0], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10],
        stack.join(" "),
        FAULT_FREED.load(Ordering::Relaxed)
    ))
}

fn start_watchdog() {
    static ON: std::sync::Once = std::sync::Once::new();
    ON.call_once(|| {
        // SAFETY: the handler acts only on the announcing thread mid-announce.
        unsafe { AddVectoredExceptionHandler(1, on_fault) };
        let _ = std::thread::Builder::new().name("uibind-announcer".into()).spawn(|| {
            let mut last = u64::MAX;
            let mut next_report = now_ms() + 1000;
            let mut dumps = 0;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if now_ms() < next_report {
                    continue;
                }
                next_report = now_ms() + 1000;
                if let Some(f) = fault_report() {
                    static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if !TOLD.swap(true, Ordering::Relaxed) {
                        dlog!(Warn, "uibind", "the announce faulted: {f}");
                    }
                }
                let stuck_for = now_ms().saturating_sub(STEP_AT.load(Ordering::Relaxed));
                let step_now = STEP.load(Ordering::Acquire);
                if step_now != 0 && stuck_for > 2000 && dumps < 3 {
                    dumps += 1;
                    let tid = ANNOUNCER_TID.load(Ordering::Relaxed);
                    dlog!(
                        Warn,
                        "uibind",
                        "announce stuck {stuck_for} ms in step {step_now}; thread {tid} (game id {:#x}, UI's thread {:#x}): {}; the fiber's frames below rsp {:#x} (outer first): {}",
                        ANNOUNCER_GAME_ID.load(Ordering::Relaxed),
                        UI_OWNER.load(Ordering::Relaxed),
                        where_is(tid),
                        ANNOUNCE_RSP.load(Ordering::Relaxed),
                        frames_below(ANNOUNCE_RSP.load(Ordering::Relaxed))
                    );
                }
                let since = now_ms().saturating_sub(QUEUED_AT.load(Ordering::Relaxed));
                let state = (STEP.load(Ordering::Acquire), ANNOUNCED.load(Ordering::Relaxed), BUSY.load(Ordering::Relaxed), PENDING_AT.load(Ordering::Relaxed) != 0);
                let key = state.0 * 1_000_000 + state.1 * 1000 + state.2.min(999);
                if since > 15_000 || (key == last && state.0 == 0 && !state.3) {
                    continue;
                }
                last = key;
                let what = ["not in an announce", "taking the UI lock", "announcing the field", "letting the lock go"][state.0 as usize];
                dlog!(
                    Info,
                    "uibind",
                    "watchdog {since} ms after queueing: {what}; {} announced ({} dry), {} busy-lock waits, one waiting: {} (lock word {:#018x}, this thread {:#x}, script thread {:#x}, UI's thread {:#x})",
                    state.1,
                    DRY_DONE.load(Ordering::Relaxed),
                    state.2,
                    state.3,
                    LAST_WORD.load(Ordering::Relaxed),
                    LAST_ME.load(Ordering::Relaxed),
                    SCRIPT_THREAD.load(Ordering::Relaxed),
                    UI_OWNER.load(Ordering::Relaxed)
                );
            }
        });
    });
}
/// `_currentIconTiledTextureId`'s offset in the script's own field
/// addresses (`ldflda 30`).
const ICON_FIELD: u64 = 0x30;

/// joaat("UiTextureDisplayOnly"), as the script pushes it.
pub const TEXTURE_DISPLAY: u32 = 3_173_891_860;
/// joaat("UiWeatherApp").
pub const WEATHER_APP: u32 = 165_228_414;

const QUEUE: usize = 1024;

#[derive(Clone, Copy)]
struct Seen {
    native: u64,
    args: [u64; 2],
}

static CALLS: Mutex<VecDeque<Seen>> = Mutex::new(VecDeque::new());

fn calls() -> MutexGuard<'static, VecDeque<Seen>> {
    CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

extern "C" fn on_call(id: u64, args: *const u64, argc: i32, _ret: *const u64) {
    let mut a = [0u64; 2];
    if !args.is_null() {
        for (i, cell) in a.iter_mut().enumerate().take(argc.clamp(0, 2) as usize) {
            // SAFETY: ViceHook gives `argc` readable cells at `args`.
            *cell = unsafe { *args.add(i) };
        }
    }
    let mut q = calls();
    if q.len() < QUEUE {
        q.push_back(Seen { native: id, args: a });
    }
}

/// Reads an i32 at `at` if that memory can be read.
fn read_i32(at: u64) -> Option<u32> {
    let at = usize::try_from(at).ok()?;
    // SAFETY: checked readable first.
    (at > 0x10000 && readable(at, 4)).then(|| unsafe { std::ptr::read_unaligned(at as *const u32) })
}

fn dump(at: u64, len: usize) -> String {
    let Ok(p) = usize::try_from(at) else { return "?".into() };
    if p < 0x10000 || !readable(p, len) {
        return "unreadable".into();
    }
    // SAFETY: checked readable.
    let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, len) };
    bytes.chunks(8).map(|c| c.iter().rev().map(|b| format!("{b:02x}")).collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// `_EVENTS_UI_NOTIFY_FIELD_CHANGED`'s handler in this build. Under VODKA
/// its first five bytes are another mod's hook (a `jmp`, Test 16), so the
/// mod does what the handler does itself, from its three pieces:
///
/// ```text
/// lea  rdi, [rip+..]      ; the UI lock (RVA 0xAAD44E0)
/// call 0x140004b40        ; take it
/// call 0x141517f10        ; the field changed (rcx = field address)
/// jmp  0x144d9dab0        ; let the lock go
/// ```
///
/// Each piece's first bytes, and the handler's own past the hook, are
/// checked against the game file before anything is called.
const NOTIFY_RVA: usize = 0x044C_C9A0;
/// The handler from +6 (past any 5-byte hook): `cmp dword [rcx+10h],0;
/// mov rsi,rcx; js ..; lea rdi,[rip+6607b2ah]`.
const NOTIFY_PAST_HOOK: [u8; 16] =
    [0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28, 0x48, 0x8D, 0x3D, 0x2A, 0x7B, 0x60, 0x06];
/// `movabs rcx, 0x635b9dbec306df1d` at +0x3a (its error path).
const NOTIFY_HASH_LOAD: [u8; 10] = [0x48, 0xB9, 0x1D, 0xDF, 0x06, 0xC3, 0xBE, 0x9D, 0x5B, 0x63];
const UI_LOCK_RVA: usize = 0x0AAD_44E0;
const LOCK_RVA: usize = 0x0000_4B40;
const LOCK_START: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28];
const CHANGED_RVA: usize = 0x0151_7F10;
const CHANGED_START: [u8; 10] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE];
const UNLOCK_RVA: usize = 0x04D9_DAB0;
const UNLOCK_START: [u8; 8] = [0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10, 0x75, 0x2A];

type PieceFn = unsafe extern "C" fn(usize);

/// The handler's pieces: (lock, take it, field changed, let it go).
struct Notify {
    lock: usize,
    take: PieceFn,
    changed: PieceFn,
    release: PieceFn,
}

fn bytes_at(at: usize, want: &[u8]) -> Result<(), String> {
    if !readable(at, want.len()) {
        return Err(format!("{at:#x} can't be read"));
    }
    // SAFETY: checked readable.
    let code = unsafe { std::slice::from_raw_parts(at as *const u8, want.len()) };
    if code == want {
        Ok(())
    } else {
        let hex: String = code.iter().map(|b| format!("{b:02x}")).collect();
        Err(format!("{at:#x} isn't this build's (bytes {hex})"))
    }
}

fn notify_pieces() -> Result<Notify, String> {
    let base = vicehook::game_base().ok_or("no game base from ViceHook")?;
    bytes_at(base + NOTIFY_RVA + 6, &NOTIFY_PAST_HOOK).map_err(|e| format!("the handler: {e}"))?;
    bytes_at(base + NOTIFY_RVA + 0x3a, &NOTIFY_HASH_LOAD).map_err(|e| format!("the handler: {e}"))?;
    bytes_at(base + LOCK_RVA, &LOCK_START).map_err(|e| format!("the lock: {e}"))?;
    bytes_at(base + CHANGED_RVA, &CHANGED_START).map_err(|e| format!("the change: {e}"))?;
    bytes_at(base + UNLOCK_RVA, &UNLOCK_START).map_err(|e| format!("the unlock: {e}"))?;
    if !readable(base + UI_LOCK_RVA, 0x20) {
        return Err("the UI lock can't be read".into());
    }
    // SAFETY: each is a plain function of this build taking one argument in
    // rcx (checked above), as the handler calls them.
    unsafe {
        Ok(Notify {
            lock: base + UI_LOCK_RVA,
            take: std::mem::transmute::<usize, PieceFn>(base + LOCK_RVA),
            changed: std::mem::transmute::<usize, PieceFn>(base + CHANGED_RVA),
            release: std::mem::transmute::<usize, PieceFn>(base + UNLOCK_RVA),
        })
    }
}

#[derive(Default)]
pub struct UiBind {
    watching: Option<bool>,
    types_logged: HashSet<(u64, u64)>,
    /// The picture app's object, once registered.
    pub texture_display: Option<u64>,
    /// Weather's object while it is registered.
    weather: Option<u64>,
    /// How far the script's field addresses sit from the object pointer
    /// `_REGISTER_OBJECT` was given (0 or 8), once the script's own
    /// announcements tell.
    shift: Option<u64>,
    /// Offsets of Weather's announcements seen since it was registered.
    offsets: Vec<u64>,
    notes: u32,
}

impl UiBind {
    pub fn tick(&mut self) {
        if self.watching.is_none() {
            let w: Vec<&str> = [
                (REGISTER_OBJECT, "register object"),
                (REGISTER_TYPE, "register type"),
                // The notify natives aren't watched: ViceHook's watch would
                // patch the handler the mod calls (Test 15 found its first
                // bytes changed). Tests 13 and 14 showed Weather's fields
                // sit 8 bytes past the registered pointer.
                (UNREGISTER_OBJECT, "unregister object"),
            ]
                .iter()
                .filter(|(id, _)| vicehook::watch_native(*id, on_call))
                .map(|(_, n)| *n)
                .collect();
            // All of them: only a call on a thread with the game's
            // allocator may announce, and which threads call what varies.
            let timer: Vec<&str> = EVERY_FRAME.iter().filter(|(id, _)| vicehook::watch_native(*id, on_timer)).map(|(_, n)| *n).collect();
            let timer = if timer.is_empty() { "none would be watched".to_string() } else { timer.join(", ") };
            dlog!(Info, "uibind", "watching the UI data natives: {}; announcing after: {timer}", w.join(", "));
            self.watching = Some(!w.is_empty());
        }
        let seen: Vec<Seen> = calls().drain(..).collect();
        for s in seen {
            self.take(s);
        }
    }

    fn take(&mut self, s: Seen) {
        if now_ms() < TRACE_UNTIL.load(Ordering::Relaxed) {
            match s.native {
                REGISTER_OBJECT => dlog!(
                    Info,
                    "uibind",
                    "tile test: object registered: type {:?} object {:#x}: {}",
                    read_i32(s.args[0]).map(|t| format!("{t:#x}")),
                    s.args[1],
                    dump(s.args[1], 0x40)
                ),
                UNREGISTER_OBJECT => dlog!(Info, "uibind", "tile test: object let go: {:#x}", s.args[0]),
                _ => {}
            }
        }
        match s.native {
            REGISTER_OBJECT => {
                // arg 0 is the type's hash; arg 1 is the object.
                if s.args[0] as u32 == WEATHER_APP {
                    dlog!(Info, "uibind", "UiWeatherApp registered at {:#x}", s.args[1]);
                    self.weather = Some(s.args[1]);
                    self.offsets.clear();
                    self.shift = Some(8);
                }
                let ty = read_i32(s.args[0]);
                let key = (u64::from(ty.unwrap_or(0)), s.args[0] & 0xffff_ffff);
                let ours = ty == Some(TEXTURE_DISPLAY);
                if ours {
                    self.texture_display = Some(s.args[1]);
                }
                if ours || ty == Some(WEATHER_APP) || (self.types_logged.len() < 120 && self.types_logged.insert(key)) {
                    let name = match ty {
                        Some(TEXTURE_DISPLAY) => " = UiTextureDisplayOnly",
                        Some(WEATHER_APP) => " = UiWeatherApp",
                        _ => "",
                    };
                    dlog!(Info, "uibind", "register object: type arg {:#x} (reads {:?}{name}) object {:#x}: {}", s.args[0], ty.map(|t| format!("{t:#x}")), s.args[1], dump(s.args[1], 0x40));
                }
            }
            REGISTER_TYPE => {
                if self.notes < 40 {
                    self.notes += 1;
                    dlog!(Debug, "uibind", "register type: {:#x} (reads {:?})", s.args[0], read_i32(s.args[0]).map(|t| format!("{t:#x}")));
                }
            }
            UNREGISTER_OBJECT => {
                if self.weather == Some(s.args[0]) {
                    dlog!(Info, "uibind", "UiWeatherApp let go (announcements at {})", self.offsets_text());
                    self.weather = None;
                    PENDING_AT.store(0, Ordering::Release);
                }
            }
            NOTIFY_BY_HASH => {
                if let Some(o) = self.weather
                    && s.args[1] >= o
                    && s.args[1] < o + 0x100
                    && self.notes < 80
                {
                    self.notes += 1;
                    dlog!(Info, "uibind", "UiWeatherApp field announced by hash {:#x} at +{:#x}", s.args[0] as u32, s.args[1] - o);
                }
            }
            NOTIFY => {
                if let Some(o) = self.weather
                    && s.args[0] >= o
                    && s.args[0] < o + 0x100
                {
                    let off = s.args[0] - o;
                    if self.notes < 60 {
                        self.notes += 1;
                        let val = usize::try_from(s.args[0]).ok().filter(|&a| readable(a, 8)).map(|a| unsafe {
                            // SAFETY: checked readable.
                            std::ptr::read_unaligned(a as *const u64)
                        });
                        dlog!(Info, "uibind", "Weather's script announced +{off:#x} (holds {:#018x})", val.unwrap_or(0));
                    }
                    if !self.offsets.contains(&off) {
                        self.offsets.push(off);
                        self.decide_shift();
                    }
                }
                if let Some(o) = self.texture_display
                    && s.args[0] >= o
                    && s.args[0] < o + 0x80
                {
                    dlog!(Info, "uibind", "a script changed UiTextureDisplayOnly +{:#x}: {}", s.args[0] - o, dump(o, 0x40));
                }
            }
            _ => {}
        }
    }

    fn offsets_text(&self) -> String {
        let mut o = self.offsets.clone();
        o.sort_unstable();
        o.iter().map(|v| format!("+{v:#x}")).collect::<Vec<_>>().join(" ")
    }

    /// Weather's fields start at +0x28 (an i32 at +0x28 and one at +0x2c);
    /// with the object pointer 8 bytes before the fields' base they are
    /// announced from +0x30 and +0x34.
    fn decide_shift(&mut self) {
        if self.shift.is_some() {
            return;
        }
        let has = |v: u64| self.offsets.contains(&v);
        let shift = if has(0x28) || has(0x2c) {
            Some(0)
        } else if has(0x34) {
            Some(8)
        } else {
            None
        };
        if let Some(sh) = shift {
            dlog!(Info, "uibind", "Weather's fields are announced at {} so they sit +{sh} from the object", self.offsets_text());
            self.shift = Some(sh);
        }
    }

    /// Weather's object is registered (the Weather tile is open).
    pub fn weather_open(&self) -> bool {
        self.weather.is_some()
    }

    /// The address of Weather's current-icon picture field, once known.
    fn icon_field(&self) -> Option<usize> {
        let at = usize::try_from(self.weather? + self.shift? + ICON_FIELD).ok()?;
        readable(at, 8).then_some(at)
    }

    /// What Weather's current-icon field holds.
    pub fn icon(&self) -> Option<u64> {
        // SAFETY: checked readable.
        self.icon_field().map(|at| unsafe { std::ptr::read_unaligned(at as *const u64) })
    }

    /// Announces Weather's current-icon field to the screen through the
    /// game's own handler of `_EVENTS_UI_NOTIFY_FIELD_CHANGED`.
    ///
    /// Test 13 called the native through ViceHook's invoker and the game
    /// froze and crashed. Test 14 showed the screen takes a field's value
    /// only from an announcement (the value is copied when announced: our
    /// picture showed a frame, then Weather's queued icon replaced it). The
    /// handler (RVA 0x44CC9A0) takes its own lock and queues the change when
    /// called off the UI's thread, so here it is called directly, with a
    /// call context like the script VM's, from the mod's script fiber.
    pub fn announce_icon(&mut self, key: u64, dry: bool) -> Result<(), String> {
        let at = self.icon_field().ok_or("the field's place isn't known")?;
        if PIECES[0].load(Ordering::Acquire) == 0 {
            let n = notify_pieces()?;
            PIECES[1].store(n.take as usize, Ordering::Release);
            PIECES[2].store(n.changed as usize, Ordering::Release);
            PIECES[3].store(n.release as usize, Ordering::Release);
            PIECES[0].store(n.lock, Ordering::Release);
        }
        start_watchdog();
        PENDING_KEY.store(key, Ordering::Release);
        PENDING_DRY.store(dry, Ordering::Release);
        QUEUED_AT.store(now_ms(), Ordering::Relaxed);
        PENDING_AT.store(at, Ordering::Release);
        Ok(())
    }

    /// Announcements made so far on the script thread.
    pub fn announced(&self) -> String {
        format!(
            "{} announced, {} chances passed over on threads without the game's allocator, {} waits for a busy lock (last lock word {:#018x}, thread {:#x})",
            ANNOUNCED.load(Ordering::Relaxed),
            NO_ALLOCATOR.load(Ordering::Relaxed),
            BUSY.load(Ordering::Relaxed),
            LAST_WORD.load(Ordering::Relaxed),
            LAST_ME.load(Ordering::Relaxed)
        )
    }

    /// Whether a picture is still waiting for the script thread.
    pub fn announce_waiting(&self) -> bool {
        PENDING_AT.load(Ordering::Acquire) != 0
    }

    /// Why the field can't be written yet, for the log.
    pub fn icon_state(&self) -> String {
        match (self.weather, self.shift) {
            (None, _) => "Weather's object isn't registered".into(),
            (Some(_), None) => format!("the field's place isn't known yet (announcements at {})", self.offsets_text()),
            (Some(o), Some(sh)) => format!("object {o:#x}, fields +{sh}"),
        }
    }

}
