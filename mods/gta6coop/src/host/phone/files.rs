//! The app's screen: three of the phone's UI files are changed as the game
//! loads them. Nothing on the player's disk is touched.
//!
//! `assets/phone_files.bin` (made by `tools/rpf/phone_delta.py`) holds the
//! changes only: which bytes to take from the game's own files, and the few
//! that are ours. A file is changed only when it is, byte for byte, the one
//! the change was made from.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use super::super::thread::read;
use super::super::{detour, lock, say, win};
use super::{Fun, guarded};
use crate::phone::joaat;

/// Gives an unpacked UI file to its reader: `(place, out, data, size, name,
/// info)`. Those not in the game's binary form are read from `data` as if it
/// were a file.
const PLACE: Fun = Fun(0x009D_F920, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x38, 0x01, 0x00, 0x00, 0x41, 0x81, 0x38]);
type PlaceFn = extern "C" fn(usize, usize, *const u8, u32, usize, usize) -> usize;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static CHANGES: OnceLock<Vec<Change>> = OnceLock::new();

/// The length and hash of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sum {
    len: usize,
    hash: u64,
}

impl Sum {
    /// Whether `data` is that file. Quick when the length already differs.
    fn is(&self, data: &[u8]) -> bool {
        data.len() == self.len && fnv(data) == self.hash
    }
}

/// FNV-1a, as `phone_delta.py` does it.
fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// One file of the game, and what it becomes.
struct Change {
    /// The game's file that is replaced.
    replaced: Sum,
    /// The game's file ours is made from (often the same).
    source: Sum,
    wanted: Sum,
    /// How: `0, len u16, bytes` for bytes of ours, `1, at u32, len u32` for
    /// bytes of the source.
    how: &'static [u8],
    /// Ours, once made; kept for good, as the game may load it again.
    ours: Mutex<Option<&'static [u8]>>,
    /// Said in the log already.
    said: AtomicBool,
}

/// Takes `n` bytes off the front of `b`.
fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(head)
}

fn take_u32(b: &mut &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(take(b, 4)?.try_into().ok()?) as usize)
}

fn parse(mut b: &'static [u8]) -> Option<Vec<Change>> {
    if take(&mut b, 4)? != b"GCPF" {
        return None;
    }
    let count = take(&mut b, 1)?[0];
    let mut out = Vec::new();
    for _ in 0..count {
        let mut sum = || Some(Sum { len: take_u32(&mut b)?, hash: u64::from_le_bytes(take(&mut b, 8)?.try_into().ok()?) });
        let (replaced, source, wanted) = (sum()?, sum()?, sum()?);
        let n = take_u32(&mut b)?;
        out.push(Change { replaced, source, wanted, how: take(&mut b, n)?, ours: Mutex::new(None), said: AtomicBool::new(false) });
    }
    b.is_empty().then_some(out)
}

/// The changed file, made from `source`.
fn apply(source: &[u8], mut how: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let Some(op) = take(&mut how, 1) {
        out.extend_from_slice(match op[0] {
            0 => {
                let n = u16::from_le_bytes(take(&mut how, 2)?.try_into().ok()?);
                take(&mut how, n.into())?
            }
            1 => {
                let at = take_u32(&mut how)?;
                let n = take_u32(&mut how)?;
                source.get(at..at.checked_add(n)?)?
            }
            _ => return None,
        });
    }
    Some(out)
}

impl Change {
    /// Makes ours from `source`, the game's file it is made from.
    fn make(&self, source: &[u8]) -> Option<&'static [u8]> {
        let mut ours = lock(&self.ours);
        if ours.is_none() {
            *ours = apply(source, self.how).filter(|o| self.wanted.is(o)).map(|o| &*o.leak());
        }
        *ours
    }

    fn made(&self) -> Option<&'static [u8]> {
        *lock(&self.ours)
    }
}

/// What is changed to pass by here first.
#[cfg(test)]
pub const HOOKED: &[usize] = &[PLACE.0];

pub fn check(base: usize) -> Result<(), String> {
    PLACE.find(base)?;
    for f in [TABLE_GET, FIND, OPEN, SIZE, READ, CLOSE, NAME] {
        f.find(base)?;
    }
    Ok(())
}

pub fn start(base: usize) -> Result<(), String> {
    static BYTES: &[u8] = include_bytes!("../../../assets/phone_files.bin");
    let changes = parse(BYTES).ok_or("our changes to the phone's files can't be read")?;
    let _ = CHANGES.set(changes);
    // SAFETY: the function's own kind, checked to be the one known.
    unsafe { detour::hook(PLACE.find(base)?, on_place as *const () as usize, None, |o| ORIGINAL.store(o, Ordering::Release)) }
}

extern "C" fn on_place(place: usize, out: usize, data: *const u8, size: u32, name: usize, info: usize) -> usize {
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, PlaceFn>(ORIGINAL.load(Ordering::Acquire)) };
    match instead_of(data, size) {
        Some(ours) => original(place, out, ours.as_ptr(), ours.len() as u32, name, info),
        None => original(place, out, data, size, name, info),
    }
}

/// Our file, if the one the game is about to read is one we change.
fn instead_of(data: *const u8, size: u32) -> Option<&'static [u8]> {
    let changes = CHANGES.get()?;
    let len = size as usize;
    if data.is_null() || !changes.iter().any(|c| c.replaced.len == len || c.source.len == len) {
        return None;
    }
    // SAFETY: the game's own buffer of that size.
    let theirs = unsafe { std::slice::from_raw_parts(data, len) };
    // The file ours is made from may come by before the one it replaces.
    for c in changes.iter().filter(|c| c.source.is(theirs)) {
        c.make(theirs);
    }
    let c = changes.iter().find(|c| c.replaced.is(theirs))?;
    let ours = c.made();
    if !c.said.swap(true, Ordering::Relaxed) {
        let how = ours.map_or("left as it is".into(), |o| format!("replaced with ours ({} bytes)", o.len()));
        say(&format!("phone: a file of the phone's UI came by ({len} bytes): {how}"));
    }
    ours
}

/// Once a tick: has our menu's screen made ahead of time, the first time. It
/// takes reading a file, so it is done on a thread of our own; the game would
/// have to wait for it when it loads the menu.
pub fn fetch() {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    fn make() {
        let Some(c) = CHANGES.get().and_then(|c| c.iter().find(|c| c.source != c.replaced)) else { return };
        say(&match guarded(|| from_archive(SETTINGS_SCREEN)).and_then(|r| r) {
            Ok(source) if c.source.is(&source) && c.make(&source).is_some() => "phone: the Co-op app's screen is made".into(),
            Ok(source) => format!("phone: no screen for the Co-op app: the game's {SETTINGS_SCREEN} is another one ({} bytes)", source.len()),
            Err(why) => format!("phone: no screen for the Co-op app: the game's {SETTINGS_SCREEN} can't be read: {why}"),
        });
    }
    if !BEGUN.swap(true, Ordering::Relaxed)
        && let Err(e) = std::thread::Builder::new().name("wanted-together-files".into()).spawn(make)
    {
        say(&format!("phone: no screen for the Co-op app: no thread to make it on: {e}"));
    }
}

// ---- The game's archives ----------------------------------------------------

/// The archive of the UI's files, and the screen in it ours is made from.
const UI_ARCHIVE: &str = "ui_content.rpf";
const SETTINGS_SCREEN: &str = "phone/app_settings/screens/app_settings_main";
/// The game's number for the kind of a UI file (`.zmt`).
const UI_FILE: u32 = 0x0B;

/// The table of open archives; gives the one of an id.
const TABLE_AT: usize = 0x098D_4B30;
const TABLE_GET: Fun = Fun(0x04EF_C9F0, &[0x48, 0x83, 0xEC, 0x28, 0xE8]);
/// An archive's class, and the functions of it used: find an entry by its
/// name's joaat and its kind, open one (or nothing), its size, read, close,
/// and the archive's own name.
///
/// Opening by name wants the folder the archive is mounted at in front of it,
/// of which the game keeps only the hash. The way in by the 64-bit hash of a
/// name (0x56F130) passes over entries that have a joaat, as all of the UI's do.
const CLASS_AT: usize = 0x062F_D480;
const FIND: Fun = Fun(0x0056_EC70, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x89, 0x54, 0x24, 0x24]);
const OPEN: Fun = Fun(0x015D_BD90, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF, 0xE8]);
const SIZE: Fun = Fun(0x0133_1670, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x01, 0x89, 0xD6, 0x48, 0xBA]);
const READ: Fun = Fun(0x0031_4330, &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30]);
const CLOSE: Fun = Fun(0x009D_F730, &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xD1, 0xE8]);
/// In an open file: which entry of the archive it is.
const ENTRY_AT: usize = 0x1_0008;
const NAME: Fun = Fun(0x055B_2740, &[0x48, 0x8B, 0x41, 0x08, 0x0F, 0xB6, 0x50, 0x47]);

/// A file of the UI's archive, read through the game (inside [`guarded`]).
/// Never more is asked for than is left, as the game does.
fn from_archive(file: &str) -> Result<Vec<u8>, String> {
    const MOST: usize = 1 << 20;
    const NO_ENTRY: u16 = 0xFFFF;
    /// As much as the game reads at a time.
    const PIECE: usize = 0x1000;
    let base = super::game_base().ok_or("no game")?;
    // SAFETY: functions of this build, their code checked, with the kinds
    // the game calls them by.
    let (get, find, open, size_of_entry, read_some, close) = unsafe {
        (
            std::mem::transmute::<usize, extern "C" fn(usize, u32) -> usize>(TABLE_GET.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, u32, u32) -> u16>(FIND.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, u32) -> i64>(OPEN.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, u32) -> usize>(SIZE.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, i64, *mut u8, i32) -> i32>(READ.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, i64) -> i32>(CLOSE.find(base)?),
        )
    };
    let table: usize = read(base + TABLE_AT).filter(|&t| t != 0).ok_or("no table of archives")?;
    let (archive, name) = archives(table).into_iter().map(|id| get(table, id)).find_map(|a| ui_archive(base, a)).ok_or("the UI's archive isn't open")?;
    let entry = find(archive, joaat(file), UI_FILE);
    if entry == NO_ENTRY {
        return Err(format!("it isn't in {name}"));
    }
    let handle = open(archive, u32::from(entry));
    if handle == 0 {
        return Err("it doesn't open".into());
    }
    let size = read::<u32>(handle as usize + ENTRY_AT).map_or(0, |entry| size_of_entry(archive, entry));
    let mut out = vec![0u8; if size <= MOST { size } else { 0 }];
    let mut done = 0;
    while done < out.len() {
        let left = &mut out[done..];
        let ask = left.len().min(PIECE);
        let got = read_some(archive, handle, left.as_mut_ptr(), ask as i32);
        if got <= 0 || got as usize > ask {
            break;
        }
        done += got as usize;
    }
    close(archive, handle);
    if done == 0 || done < out.len() { Err(format!("{done} of its {size} bytes were read")) } else { Ok(out) }
}

/// The ids of the open archives: the game keeps them in two blocks.
fn archives(table: usize) -> Vec<u32> {
    const SECOND_FROM: u32 = 1000;
    let block = |count: usize, slots: usize, most: u32| {
        let n = read::<u32>(table + count).unwrap_or(0).min(most);
        let slots = read::<usize>(table + slots).unwrap_or(0);
        (0..n).filter(move |&i| read::<usize>(slots + i as usize * 8).is_some_and(|s| s != 0))
    };
    let first = block(0x0C, 0x10, SECOND_FROM);
    let second = block(0x18, 0x20, read::<u32>(table + 0x1C).unwrap_or(0).min(0xFFFF - SECOND_FROM));
    first.chain(second.map(|i| i + SECOND_FROM)).map(|id| id << 16).collect()
}

/// `archive` and its name, when it is the UI's.
fn ui_archive(base: usize, archive: usize) -> Option<(usize, String)> {
    if read::<usize>(archive)? != base + CLASS_AT {
        return None;
    }
    // SAFETY: checked code of this build: takes the archive, gives its name.
    let name = unsafe { std::mem::transmute::<usize, extern "C" fn(usize) -> *const std::ffi::c_char>(NAME.find(base).ok()?) }(archive);
    if name.is_null() || !win::readable(name as usize, 1) {
        return None;
    }
    // SAFETY: the archive's own name, which ends with a NUL.
    let name = unsafe { std::ffi::CStr::from_ptr(name) }.to_str().ok()?.to_string();
    name.to_ascii_lowercase().ends_with(UI_ARCHIVE).then_some((archive, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_screen_has_the_hash_the_games_archive_lists_it_by() {
        assert_eq!(joaat(SETTINGS_SCREEN), 0xBD43_2D0F);
    }

    #[test]
    fn a_change_is_copies_and_bytes_of_ours() {
        let how = [&[1u8, 2, 0, 0, 0, 3, 0, 0, 0][..], &[0, 2, 0, b'x', b'y'], &[1, 0, 0, 0, 0, 1, 0, 0, 0]].concat();
        assert_eq!(apply(b"abcdefgh", &how).unwrap(), b"cdexya");
        assert_eq!(apply(b"abc", &how), None, "a copy from past its end");
        assert_eq!(apply(b"abc", &[7]), None);
        assert_eq!(fnv(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn our_changes_are_whole() {
        let all = parse(include_bytes!("../../../assets/phone_files.bin")).unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[0].source == all[0].replaced && all[1].source == all[1].replaced);
        assert!(all[2].source != all[2].replaced, "our menu is made from the Settings screen");
        assert_eq!(all.iter().map(|c| c.wanted.len).collect::<Vec<_>>(), [19748, 2275, 20755]);
        assert!(all.iter().all(|c| c.wanted.len != c.replaced.len));
    }

    /// Against the game's own files, where a work folder of the tools has
    /// them (`GTA6COOP_UI_FILES`).
    #[test]
    fn the_games_files_become_ours() {
        let Some(work) = std::env::var_os("GTA6COOP_UI_FILES").map(std::path::PathBuf::from) else { return };
        let all = parse(include_bytes!("../../../assets/phone_files.bin")).unwrap();
        let sources = [
            "launcher/ui_content.rpf/9645f8a2a96c09f2.zmt",
            "flows/ui_content.rpf/phone/app_texture_display_only/flow/app_texture_display_only.zmt",
            "screens/ui_content.rpf/phone/app_settings/screens/app_settings_main.zmt",
        ];
        for (c, s) in all.iter().zip(sources) {
            let theirs = std::fs::read(work.join(s)).unwrap();
            assert!(c.source.is(&theirs), "{s}");
            assert_eq!(c.make(&theirs).map(<[u8]>::len), Some(c.wanted.len));
        }
    }
}
