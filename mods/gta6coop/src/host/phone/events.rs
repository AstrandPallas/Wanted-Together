//! The phone's events: what is pressed on it, and what opens and closes its
//! screens. They all go through one function of the game, on whichever
//! thread; ours are sent the same way.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::{detour, lock, thread};
use super::{Fun, guarded};

/// `(dispatcher, channel, event)`.
const SEND: Fun = Fun(0x01B9_6760, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x78, 0x01, 0x00, 0x00]);
type SendFn = extern "C" fn(usize, u32, *const Event) -> usize;
/// What happened, to which tile or row, then the hash that names it.
type Event = [u32; 6];

/// The game's dispatcher, and the code of the phone's own select that loads
/// it from there (`mov rdi, [rip + ..]`).
const DISPATCHER_AT: usize = 0x074F_C240;
const DISPATCHER_LOAD: Fun = Fun(0x022F_8EF4, &[0x48, 0x8B, 0x3D, 0x45, 0x33, 0x20, 0x05]);

/// joaat("CELLPHONE").
const CELLPHONE: u32 = 0xC44A_10D7;
/// The first word of the event of a select, and of the focus moving.
const SELECT: u32 = 0xB841_988C;
const FOCUS: u32 = 0x9847_50E7;

/// An event of the phone's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Happened {
    /// This was selected: a tile's app, a row's own event, or EXIT.
    Selected(u32),
    /// The focus moved to this place, and the app of its tile.
    Focus(u32, u32),
    Other(u32, u32),
}

impl Happened {
    fn of([kind, place, hash, ..]: Event) -> Happened {
        match kind {
            SELECT => Happened::Selected(hash),
            FOCUS => Happened::Focus(place, hash),
            _ => Happened::Other(kind, hash),
        }
    }
}
/// In the thread's block: set while a script runs. The sender then hands the
/// event straight to that script's listeners; a select's, which comes from
/// another thread, waits for the phone's script instead.
const RUNNING_AT: usize = 0x1478;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static CAUGHT: Mutex<Vec<Happened>> = Mutex::new(Vec::new());

/// What is changed to pass by here first.
#[cfg(test)]
pub const HOOKED: &[usize] = &[SEND.0];

pub fn check(base: usize) -> Result<(), String> {
    SEND.find(base)?;
    DISPATCHER_LOAD.find(base).map(|_| ())
}

pub fn start(base: usize) -> Result<(), String> {
    // SAFETY: the function's own kind, checked to be the one known.
    unsafe { detour::hook(SEND.find(base)?, on_send as *const () as usize, None, |o| ORIGINAL.store(o, Ordering::Release)) }
}

fn original(dispatcher: usize, channel: u32, event: *const Event) -> usize {
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, SendFn>(ORIGINAL.load(Ordering::Acquire)) };
    original(dispatcher, channel, event)
}

extern "C" fn on_send(dispatcher: usize, channel: u32, event: *const Event) -> usize {
    /// More than this between two ticks are not a person's.
    const AT_MOST: usize = 64;
    if channel == CELLPHONE && !event.is_null() {
        // SAFETY: the sender's own event, which the original reads too.
        let happened = Happened::of(unsafe { event.read_unaligned() });
        let mut caught = lock(&CAUGHT);
        if caught.len() < AT_MOST {
            caught.push(happened);
        }
    }
    original(dispatcher, channel, event)
}

/// The phone's events since the last call, ours among them.
pub fn caught() -> Vec<Happened> {
    std::mem::take(&mut *lock(&CAUGHT))
}

/// Sends the phone the event a select of `hash` would. Only from the tick.
pub fn send(hash: u32) -> Result<(), String> {
    super::ready()?;
    let base = super::game_base().ok_or("no game")?;
    let dispatcher = thread::read::<usize>(base + DISPATCHER_AT).filter(|&d| d != 0).ok_or("the game has no dispatcher yet")?;
    let running = thread::block().filter(|_| thread::runs_scripts()).ok_or("not on a thread that runs scripts")? + RUNNING_AT;
    let event: Event = [SELECT, 0, hash, 0, 0, 0];
    // SAFETY: a number of this thread's own block (checked readable), taken
    // away for the call and put back even after a fault.
    unsafe {
        let was = std::ptr::replace(running as *mut u64, 0);
        let done = guarded(|| on_send(dispatcher, CELLPHONE, &event));
        std::ptr::write(running as *mut u64, was);
        done?;
    }
    Ok(())
}
