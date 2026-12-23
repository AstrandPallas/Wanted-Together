//! The app's words. A screen names its texts by hash; the game looks each
//! up in its text tables when it builds the screen, and for ours the lookup
//! gives our words.

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering};

use super::super::{detour, lock};
use super::Fun;

/// `(table, hash, exact, table it was found in) -> entry`, null for none.
const LOOKUP: Fun = Fun(0x0375_80D0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78]);
type LookupFn = extern "C" fn(*mut u64, u32, u8, *mut u64) -> *const Entry;
/// What the lookup says of a text that belongs to no table of the game's.
const NO_TABLE: u64 = 0xFFFF_FFFE_A5B6_7FD4;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// A text as the game keeps one: its class's functions, then what they use.
#[repr(C)]
struct Entry {
    class: &'static [EntryFn; 6],
    /// Ended with a NUL, and never freed: the game may hold on to it.
    text: AtomicPtr<u8>,
}

/// `(entry, which, where to) -> whether it did`.
type EntryFn = extern "C" fn(*const Entry, i32, *mut u8) -> bool;

/// The one function of six the game reads a plain text with.
extern "C" fn give(entry: *const Entry, _: i32, to: *mut u8) -> bool {
    const TEXT_AT: usize = 0x18;
    if entry.is_null() || to.is_null() {
        return false;
    }
    // SAFETY: our own entry, and the game's record with its place for a text.
    unsafe { to.add(TEXT_AT).cast::<*mut u8>().write_unaligned((*entry).text.load(Ordering::Acquire)) };
    true
}

extern "C" fn no(_: *const Entry, _: i32, _: *mut u8) -> bool {
    false
}

static CLASS: [EntryFn; 6] = [no, give, no, no, no, no];

/// Our texts by hash (0: free).
static OURS: [(AtomicU32, Entry); 16] =
    [const { (AtomicU32::new(0), Entry { class: &CLASS, text: AtomicPtr::new(std::ptr::null_mut()) }) }; 16];

/// What is changed to pass by here first.
#[cfg(test)]
pub const HOOKED: &[usize] = &[LOOKUP.0];

pub fn check(base: usize) -> Result<(), String> {
    LOOKUP.find(base).map(|_| ())
}

pub fn start(base: usize) -> Result<(), String> {
    // SAFETY: the function's own kind, checked to be the one known.
    unsafe { detour::hook(LOOKUP.find(base)?, on_lookup as *const () as usize, None, |o| ORIGINAL.store(o, Ordering::Release)) }
}

fn ours(hash: u32) -> Option<&'static Entry> {
    OURS.iter().take_while(|o| o.0.load(Ordering::Acquire) != 0).find(|o| o.0.load(Ordering::Relaxed) == hash).map(|o| &o.1)
}

extern "C" fn on_lookup(table: *mut u64, hash: u32, exact: u8, found: *mut u64) -> *const Entry {
    if let Some(entry) = ours(hash) {
        for out in [table, found] {
            if !out.is_null() {
                // SAFETY: the caller's two results, either of which may be left out.
                unsafe { out.write_unaligned(NO_TABLE) };
            }
        }
        return entry;
    }
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, LookupFn>(ORIGINAL.load(Ordering::Acquire)) };
    original(table, hash, exact, found)
}

/// Gives `words` for the text of this hash from now on. A screen that is up
/// keeps the ones it was built with.
pub fn set(hash: u32, words: &str) {
    static KEPT: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);
    // One lock for both: the free places are handed out in order.
    let mut kept = lock(&KEPT);
    let text = *kept
        .get_or_insert_default()
        .entry(words.to_string())
        .or_insert_with(|| CString::new(words.replace('\0', "")).unwrap_or_default().into_raw() as usize);
    let place = OURS.iter().find(|o| [0, hash].contains(&o.0.load(Ordering::Relaxed)));
    if let Some((h, entry)) = place {
        entry.text.store(text as *mut u8, Ordering::Release);
        h.store(hash, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the game reads a text: its entry's second function fills a record.
    fn read(entry: &Entry) -> String {
        let mut record = [0u8; 0x20];
        assert!(entry.class[1](entry, 0, record.as_mut_ptr()));
        assert!(!entry.class[0](entry, 0, record.as_mut_ptr()));
        let at = usize::from_ne_bytes(record[0x18..].try_into().unwrap());
        // SAFETY: what `set` stored: a NUL-ended text that is never freed.
        unsafe { std::ffi::CStr::from_ptr(at as *const _) }.to_str().unwrap().to_string()
    }

    #[test]
    fn our_words_are_given_and_change() {
        assert!(ours(0x1234).is_none());
        set(0x1234, "Host a session");
        set(0x5678, "Join a session");
        assert_eq!(read(ours(0x1234).unwrap()), "Host a session");
        set(0x1234, "Hosting now");
        assert_eq!(read(ours(0x1234).unwrap()), "Hosting now");
        assert_eq!(read(ours(0x5678).unwrap()), "Join a session");
        let (mut table, mut found) = (0u64, 0u64);
        let entry = on_lookup(&mut table, 0x5678, 0, &mut found);
        assert!(!entry.is_null());
        assert_eq!((table, found), (NO_TABLE, NO_TABLE));
        assert!(!on_lookup(std::ptr::null_mut(), 0x5678, 0, std::ptr::null_mut()).is_null());
    }
}
