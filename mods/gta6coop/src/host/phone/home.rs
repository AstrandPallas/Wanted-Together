//! The app's tile on the phone's home screen.
//!
//! A script of the game fills the home screen each time the phone is taken
//! out: it makes an object for each tile and puts it in a list the screen
//! shows. Right after the last of its own, one more is made and put in the
//! same way, on the script's own thread. From there on the tile is one of
//! the game's: the script moves over it, shows its name and opens it.
//!
//! The script's objects may be moved by its memory's collector whenever one
//! is made, so places are read again after each.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::super::thread::{self, read};
use super::super::{run, say, win};
use super::{APP, Fun, TILE_LABEL, guarded, locked};

/// The natives the script fills the home screen with.
const REGISTER_OBJECT: u64 = 0xa6f1_6282_0ac1_73a1;
const UNREGISTER_OBJECT: u64 = 0x74ec_2c52_5d39_9f5c;
const CREATE_TEXT: u64 = 0x2383_ce86_e9d5_2467;

/// `(&object, class)`: a new object of the script's.
const NEW: Fun = Fun(0x007C_D470, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48, 0x89, 0xCE]);
/// `(array, index, object)`: puts it there.
const PUT: Fun = Fun(0x03DF_DBB0, &[0x4C, 0x8B, 0x49, 0x20, 0x48, 0x89, 0xC8, 0x45, 0x8B, 0x51, 0x6C, 0x41, 0xF6, 0xC2, 0x1C]);
/// `(field)`: tells the screen a field changed, or that a list has one more.
const CHANGED: Fun = Fun(0x0151_7F10, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE, 0xE8]);
const APPENDED: Fun = Fun(0x044D_1310, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60, 0x48, 0x8D, 0x54, 0x24, 0x20]);

/// What the script says of an object it stores in another: the collector
/// looks only at the marked parts of the old objects for new ones. The start
/// of the old objects, and of the marks (one for 512 bytes).
const OLD_AT: usize = 0x0ABC_E1E8;
const MARKS_AT: usize = 0x0ABC_E1F8;
const OLD_SIZE: usize = 0x100_0000;

/// The home screen's object: the name it is registered under, its class.
const HOME_NAME: u32 = 0x5AF9_E133;
const HOME_CLASS: u32 = 0x910D_6A0F;
/// In an object: its class (the upper byte is the collector's), then its
/// fields. In a class: the hash of its name, and its flags.
const CLASS: u64 = 0x00FF_FFFF_FFFF_FFFF;
const FIELDS: usize = 8;
const CLASS_NAME: usize = 0x18;
const CLASS_FLAGS: usize = 0x6C;
/// Set on classes whose objects don't start out as new ones.
const NOT_PLAIN: u32 = 0x405C;

/// The list of tiles in the home object, and in a list: its array, how many
/// are used, how often it changed.
const GRID: usize = FIELDS + 0x28;
const LIST_ARRAY: usize = 8;
const LIST_COUNT: usize = 0x10;
const LIST_CHANGES: usize = 0x14;
/// In an array: how many are used, how many fit, and the first.
const ARRAY_LENGTH: usize = 8;
const ARRAY_ROOM: usize = 0x0C;
const ARRAY_FIRST: usize = 0x28;
/// The list holds a holder for each tile: the tile, and a number.
const HOLDER_CLASS: u32 = 0x3300_F2B0;
const HOLDER_TILE: usize = 8;
const HOLDER_NUMBER: usize = 0x10;
/// A tile: its app's id, its label's hash, its picture's key, then whether
/// it has a dot, can be opened and pulses.
const TILE_CLASS: u32 = 0x5E56_4F80;
const TILE_ID: usize = FIELDS;
const TILE_NAME: usize = FIELDS + 4;
const TILE_ICON: usize = FIELDS + 8;
const TILE_DOT: usize = FIELDS + 0x10;
const TILE_ENABLED: usize = FIELDS + 0x11;
const TILE_PULSE: usize = FIELDS + 0x12;
const TILE_SIZE: usize = 0x20;

/// The script's own object for the home screen: its class, and in it the home
/// object and the list of the apps it knows, where a tile's name comes from.
const OWNER_CLASS: u32 = 0xA2F9_4E85;
const OWNER_HOME: usize = FIELDS + 0x68;
const OWNER_APPS: usize = FIELDS + 0x78;
/// In an entry of that list: its app's id and its label's hash.
const ENTRY_ID: usize = FIELDS;
const ENTRY_NAME: usize = FIELDS + 4;

/// The home object, while the phone is out.
static HOME: AtomicUsize = AtomicUsize::new(0);
/// The icon of the tile to put there; 0 for none.
static ICON: AtomicU64 = AtomicU64::new(0);

pub fn check(base: usize) -> Result<(), String> {
    [NEW, PUT, CHANGED, APPENDED].iter().try_for_each(|f| f.find(base).map(|_| ()))
}

pub fn start(_: usize) -> Result<(), String> {
    for (native, watcher) in [(REGISTER_OBJECT, on_register as run::NativeWatcher), (UNREGISTER_OBJECT, on_unregister), (CREATE_TEXT, on_text)] {
        if !run::watch(native, watcher) {
            return Err(format!("native {native:016x} can't be watched"));
        }
    }
    Ok(())
}

pub fn want(icon: Option<u64>) {
    ICON.store(icon.unwrap_or(0), Ordering::Relaxed);
}

/// Whether the phone is out.
pub fn is_out() -> bool {
    HOME.load(Ordering::Relaxed) != 0
}

/// The first `N` of a native's arguments.
fn args<const N: usize>(at: *const u64, count: i32) -> Option<[u64; N]> {
    // SAFETY: the call's own arguments, `count` of them.
    (count >= N as i32 && !at.is_null()).then(|| unsafe { at.cast::<[u64; N]>().read_unaligned() })
}

extern "C" fn on_register(_: u64, at: *const u64, count: i32, _: *const u64) {
    let Some([name, object]) = args(at, count) else { return };
    let object = object as usize;
    if name as u32 != HOME_NAME || class_of(object).is_none_or(|c| c.1 != HOME_CLASS) {
        return;
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    let first = !SAID.swap(true, Ordering::Relaxed);
    if first {
        say("phone: it is out (first time)");
    }
    match let_any_app_open(object) {
        Ok(true) => say("phone: its script opens apps it doesn't list"),
        Err(why) if first => say(&format!("phone: its script stays as it is: {why}")),
        _ => {}
    }
    HOME.store(object, Ordering::Relaxed);
}

extern "C" fn on_unregister(_: u64, at: *const u64, count: i32, _: *const u64) {
    let Some([object]) = args(at, count) else { return };
    let object = object as usize;
    if object == HOME.load(Ordering::Relaxed) || class_of(object).is_some_and(|c| c.1 == HOME_CLASS) {
        HOME.store(0, Ordering::Relaxed);
    }
}

/// The texts the script makes right after the last tile.
extern "C" fn on_text(_: u64, at: *const u64, count: i32, _: *const u64) {
    const AFTER_TILES: [u32; 3] = [0xCC80_8DDD, 0xB779_D600, 0xA785_3678];
    /// Tries that failed before no more are made.
    const TRIES: usize = 3;
    static FAILED: AtomicUsize = AtomicUsize::new(0);
    static PUT_BEFORE: AtomicBool = AtomicBool::new(false);
    let (home, icon) = (HOME.load(Ordering::Relaxed), ICON.load(Ordering::Relaxed));
    if home == 0 || icon == 0 || FAILED.load(Ordering::Relaxed) >= TRIES {
        return;
    }
    let Some(given) = args::<3>(at, count) else { return };
    if !given.iter().any(|&a| AFTER_TILES.contains(&(a as u32))) {
        return;
    }
    static NAMED: AtomicBool = AtomicBool::new(false);
    let named = name_app(at as usize, home);
    if !NAMED.swap(true, Ordering::Relaxed) {
        say(&match named {
            Ok(was) => format!("phone: the app is called Co-op now (its label was {was:08x})"),
            Err(why) => format!("phone: the app keeps the game's name for it: {why}"),
        });
    }
    match guarded(|| append(home, icon)).and_then(|r| r) {
        Ok(Some(place)) => {
            if !PUT_BEFORE.swap(true, Ordering::Relaxed) {
                say(&format!("phone: the Co-op tile is on the home screen (place {place})"));
            }
        }
        Ok(None) => {}
        Err(why) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            say(&format!("phone: the Co-op tile couldn't be put on the home screen: {why}"));
        }
    }
}

/// Where the game keeps the objects scripts registered for its UI, by the
/// hash of their name.
const REGISTERED_AT: usize = 0x09E2_4948;
/// The object registered under `name`, where it is now. Only on a thread
/// that runs scripts, whose memory it is in.
fn registered(name: u32) -> Option<usize> {
    /// Groups of 16 places: a byte for each (its top bit: free), then the
    /// places, each a name and what is registered.
    const GROUP: usize = 0x190;
    const PLACES: usize = 16;
    const PLACE: usize = 0x18;
    const MOST_GROUPS: u32 = 0x1000;
    /// In what is registered: the object's handle, whose middle bits say
    /// which entry of the script memory's table has the object's place.
    const HANDLE: usize = 0x4C0;
    const HANDLES: usize = 0x1608;
    let at = super::game_base()? + REGISTERED_AT;
    let groups = read::<u32>(at).filter(|g| (1..=MOST_GROUPS).contains(g))? as usize;
    let first: usize = read(at + 8)?;
    if !win::readable(first, groups * GROUP) {
        return None;
    }
    let place = (0..groups).flat_map(|g| (0..PLACES).map(move |p| (first + g * GROUP, p))).find_map(|(group, p)| {
        let place = group + PLACES + p * PLACE;
        // SAFETY: the whole table was just seen to be readable.
        let (used, key) = unsafe { (((group + p) as *const u8).read_volatile() & 0x80 == 0, (place as *const u32).read_volatile()) };
        (used && key == name).then_some(place)
    })?;
    let handle: u64 = read(read::<usize>(place + 8)? + HANDLE)?;
    let index = (handle as u32 >> 4 & 0x00FF_FFFF) as usize;
    let table = thread::script_memory()? + HANDLES;
    let (entries, size, used): (usize, u32, u32) = (read(table + 8)?, read(table + 0x14)?, read(table + 0x38)?);
    if !(8..=0x40).contains(&size) || index >= used as usize {
        return None;
    }
    let entry: u64 = read(entries + index * size as usize)?;
    let object = (entry & CLASS) as usize;
    (entry & !CLASS != 0 && object != 0).then_some(object)
}

/// Whether the phone's Settings app is up (for the unattended probe).
pub fn settings_is_up() -> bool {
    const SETTINGS_NAME: u32 = 0x5068_E3D9;
    registered(SETTINGS_NAME).is_some()
}

/// An object's class, and the hash of the class's name.
fn class_of(object: usize) -> Option<(usize, u32)> {
    let class = (read::<u64>(object)? & CLASS) as usize;
    Some((class, read(class + CLASS_NAME)?))
}

/// The script's object for the home screen, from the arguments of a native
/// it calls: they are at the top of the script's stack, and the object whose
/// code is running is a little further down.
fn owner(args: usize, home: usize) -> Option<usize> {
    const DEEPEST: usize = 64;
    (1..=DEEPEST).find_map(|i| {
        let object: usize = read(args.checked_sub(i * 8)?)?;
        let ours = class_of(object)?.1 == OWNER_CLASS && read(object + OWNER_HOME) == Some(home);
        ours.then_some(object)
    })
}

/// Gives our app its name. The game lists the picture app too, under a name
/// that says it should be hidden. The label it had.
fn name_app(args: usize, home: usize) -> Result<u32, &'static str> {
    const MOST: u32 = 256;
    let owner = owner(args, home).ok_or("the script's object isn't on its stack")?;
    let entry = || {
        let list: usize = read(owner + OWNER_APPS)?;
        let array: usize = read(list + LIST_ARRAY)?;
        let (count, room): (u32, u32) = (read(list + LIST_COUNT)?, read(array + ARRAY_ROOM)?);
        let entries = (0..count.min(room).min(MOST)).filter_map(|i| read::<usize>(array + ARRAY_FIRST + i as usize * 8));
        entries.into_iter().find(|&e| read(e + ENTRY_ID) == Some(APP))
    };
    let at = entry().ok_or("the script doesn't list it")? + ENTRY_NAME;
    let was = read(at).ok_or("its entry can't be read")?;
    // SAFETY: a number of the script's own entry for this app, on its thread.
    unsafe { (at as *mut u32).write(TILE_LABEL) };
    Ok(was)
}

/// The list of tiles as it is now.
struct Grid {
    list: usize,
    array: usize,
    count: u32,
    length: u32,
    room: u32,
    /// Ours is in it.
    has_ours: bool,
    like: Option<Like>,
}

/// One of the game's tiles, for ours to be made like it.
struct Like {
    holder_class: usize,
    number: u64,
    tile_class: usize,
    tile: usize,
}

impl Grid {
    fn read(home: usize) -> Option<Grid> {
        const MOST: u32 = 64;
        class_of(home).filter(|c| c.1 == HOME_CLASS)?;
        let list: usize = read(home + GRID)?;
        let array: usize = read(list + LIST_ARRAY)?;
        let mut g = Grid {
            list,
            array,
            count: read(list + LIST_COUNT)?,
            length: read(array + ARRAY_LENGTH)?,
            room: read(array + ARRAY_ROOM)?,
            has_ours: false,
            like: None,
        };
        if g.room > MOST || g.count > g.room || g.length > g.room {
            return None;
        }
        for i in 0..g.count {
            let Some((like, id, icon)) = g.tile(i) else { continue };
            g.has_ours |= id == APP;
            // The last with a picture, or else the first.
            if icon != 0 || g.like.is_none() {
                g.like = Some(like);
            }
        }
        Some(g)
    }

    fn slot(&self, i: u32) -> usize {
        self.array + ARRAY_FIRST + i as usize * 8
    }

    /// The tile at `i`, its app's id and its picture.
    fn tile(&self, i: u32) -> Option<(Like, u32, u64)> {
        let holder: usize = read(self.slot(i))?;
        let (holder_class, _) = class_of(holder).filter(|c| c.1 == HOLDER_CLASS)?;
        let flags: u32 = read(holder_class + CLASS_FLAGS)?;
        let tile: usize = read(holder + HOLDER_TILE)?;
        let (tile_class, _) = class_of(tile).filter(|c| c.1 == TILE_CLASS && flags & NOT_PLAIN == 0)?;
        let like = Like { holder_class, number: read(holder + HOLDER_NUMBER)?, tile_class, tile };
        Some((like, read(tile + TILE_ID)?, read(tile + TILE_ICON)?))
    }
}

/// Puts our tile at the end of the list; its place there, or `None` when it
/// is in it already.
fn append(home: usize, icon: u64) -> Result<Option<u32>, String> {
    let base = super::game_base().ok_or("no game")?;
    if !thread::runs_scripts() {
        return Err("not on a thread that runs scripts".into());
    }
    // SAFETY: functions of this build, their code checked, with the kinds
    // the game calls them by.
    let (new, put, changed, appended) = unsafe {
        (
            std::mem::transmute::<usize, extern "C" fn(*mut usize, usize)>(NEW.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize, u32, usize)>(PUT.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize)>(CHANGED.find(base)?),
            std::mem::transmute::<usize, extern "C" fn(usize)>(APPENDED.find(base)?),
        )
    };
    let make = |class: usize| {
        let mut object = 0usize;
        new(&mut object, class);
        if object == 0 { Err("the script's memory gave no object".to_string()) } else { Ok(object) }
    };
    // Where it is now, or else where it was registered from.
    let home = || registered(HOME_NAME).filter(|&h| class_of(h).is_some_and(|c| c.1 == HOME_CLASS)).unwrap_or(home);
    let grid = || Grid::read(home()).ok_or("the list of tiles isn't as known");

    let g = grid()?;
    if g.has_ours {
        return Ok(None);
    }
    let place = g.count;
    if place >= g.room {
        return Err(format!("there is no room for it ({place} tiles)"));
    }
    let holder = make(g.like.as_ref().ok_or("there is no tile to make it like")?.holder_class)?;
    let g = grid()?;
    put(g.array, place, holder);
    // SAFETY: the array's own count, read above.
    unsafe { ((g.array + ARRAY_LENGTH) as *mut u32).write(g.length.max(place + 1)) };

    let tile = make(g.like.as_ref().ok_or("the tiles are gone")?.tile_class)?;
    let g = grid()?;
    let like = g.like.as_ref().ok_or("the tiles are gone")?;
    let holder: usize = read(g.slot(place)).filter(|&h| class_of(h).is_some_and(|c| c.1 == HOLDER_CLASS)).ok_or("its place is empty")?;
    // SAFETY: two tiles, one just made of the other's class, and the holder
    // just made: their own fields, on the script's thread.
    unsafe {
        std::ptr::copy_nonoverlapping((like.tile + FIELDS) as *const u8, (tile + FIELDS) as *mut u8, TILE_SIZE);
        ((tile + TILE_ID) as *mut u32).write(APP);
        ((tile + TILE_NAME) as *mut u32).write(TILE_LABEL);
        ((tile + TILE_ICON) as *mut u64).write(icon);
        ((tile + TILE_DOT) as *mut u8).write(0);
        ((tile + TILE_ENABLED) as *mut u8).write(1);
        ((tile + TILE_PULSE) as *mut u8).write(0);
        ((holder + HOLDER_TILE) as *mut usize).write(tile);
        ((holder + HOLDER_NUMBER) as *mut u64).write(like.number);
    }
    mark(base, holder + HOLDER_TILE);

    locked(|| {
        for field in [TILE_ID, TILE_ICON, TILE_DOT, TILE_NAME, TILE_ENABLED] {
            changed(tile + field);
        }
        // SAFETY: the list's own numbers, read above; nothing was made since.
        unsafe {
            let changes = (g.list + LIST_CHANGES) as *mut u32;
            ((g.list + LIST_COUNT) as *mut u32).write(place + 1);
            changes.write(changes.read().wrapping_add(1));
        }
        appended(home() + GRID);
    })?;
    Ok(Some(place))
}

/// Marks a place an object was stored at, if it is in an old object.
fn mark(base: usize, at: usize) {
    let (Some(old), Some(marks)) = (read::<usize>(base + OLD_AT), read::<usize>(base + MARKS_AT)) else { return };
    let Some(by) = at.checked_sub(old).filter(|&by| by < OLD_SIZE && marks != 0) else { return };
    if win::readable(marks + (by >> 9), 1) {
        // SAFETY: the mark of that place, as the game's own store sets it.
        unsafe { ((marks + (by >> 9)) as *mut u8).write(1) };
    }
}

/// The phone's script opens the app of a tile only if this player's game
/// lists it, which the picture app never is. Two bytes of the script, a jump
/// over the opening, are taken out. True when it was done now.
fn let_any_app_open(home: usize) -> Result<bool, String> {
    const PROGRAM: usize = 0x50;
    const PROGRAM_NAME: usize = 0x10;
    const CODE: usize = 0xE8;
    const CODE_SIZE: usize = 0xF8;
    const NAME: u32 = 0x17CA_1D94;
    const SIZE: u32 = 0x2E_DE2D;
    /// The jump, and the bytes around it.
    const JUMP: usize = 0x1D_72AD;
    const BEFORE: [u8; 4] = [0x44, 0xD7, 0x32, 0xAA];
    const IT: [u8; 2] = [0x50, 0x62];
    const AFTER: [u8; 6] = [0x03, 0x8B, 0x8D, 0xA1, 0x60, 0x14];
    const RW: u32 = 0x04;
    let (class, _) = class_of(home).ok_or("no class")?;
    let program: usize = read(class + PROGRAM).ok_or("no program")?;
    if read(program + PROGRAM_NAME) != Some(NAME) || read(program + CODE_SIZE) != Some(SIZE) {
        return Err("it is another version".into());
    }
    let at = read::<usize>(program + CODE).ok_or("no code")? + JUMP;
    if !thread::starts_with(at - BEFORE.len(), &BEFORE) || !thread::starts_with(at + IT.len(), &AFTER) {
        return Err("its code isn't the one known".into());
    }
    match read::<[u8; 2]>(at) {
        Some([0, 0]) => return Ok(false),
        Some(IT) => {}
        _ => return Err("its jump isn't the one known".into()),
    }
    let mut was = 0;
    // SAFETY: two bytes of the script's code, checked to be that jump, made
    // writable for the write and put back as it was.
    unsafe {
        if win::VirtualProtect(at as *mut _, IT.len(), RW, &mut was) == 0 {
            return Err("its code can't be written".into());
        }
        (at as *mut [u8; 2]).write_unaligned([0, 0]);
        win::VirtualProtect(at as *mut _, IT.len(), was, &mut was);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room for an object, a list or a class of the script's.
    fn part() -> usize {
        Box::leak(Box::new([0u64; 32])).as_mut_ptr() as usize
    }

    fn class(name: u32) -> usize {
        let c = part();
        put(c + CLASS_NAME, name);
        c
    }

    fn put<T>(at: usize, v: T) {
        // SAFETY: inside one of the test's own parts.
        unsafe { (at as *mut T).write_unaligned(v) };
    }

    #[test]
    fn the_tiles_are_read_and_one_with_a_picture_is_the_model() {
        let (home_class, holder_class, tile_class) = (class(HOME_CLASS), class(HOLDER_CLASS), class(TILE_CLASS));
        let (home, list, array) = (part(), part(), part());
        put(home, home_class | 0x0300_0000_0000_0000);
        put(home + GRID, list);
        put(list + LIST_ARRAY, array);
        put(array + ARRAY_ROOM, 16u32);
        for (i, icon) in [0u64, 77, 0].into_iter().enumerate() {
            let (holder, tile) = (part(), part());
            put(array + ARRAY_FIRST + i * 8, holder);
            put(holder, holder_class);
            put(holder + HOLDER_TILE, tile);
            put(holder + HOLDER_NUMBER, 5u64);
            put(tile, tile_class);
            put(tile + TILE_ID, 100 + i as u32);
            put(tile + TILE_ICON, icon);
            put(list + LIST_COUNT, i as u32 + 1);
            put(array + ARRAY_LENGTH, i as u32 + 1);
        }
        let g = Grid::read(home).unwrap();
        assert_eq!((g.count, g.length, g.room, g.has_ours), (3, 3, 16, false));
        let like = g.like.as_ref().unwrap();
        assert_eq!(read::<u32>(like.tile + TILE_ID), Some(101));
        assert_eq!((like.number, like.holder_class, like.tile_class), (5, holder_class, tile_class));
        put(like.tile + TILE_ID, APP);
        assert!(Grid::read(home).unwrap().has_ours);
        put(list + LIST_COUNT, 17u32);
        assert!(Grid::read(home).is_none(), "more than fit");
        put(home_class + CLASS_NAME, 1u32);
        assert!(Grid::read(home).is_none(), "not a home screen");
    }

    #[test]
    fn the_scripts_object_is_found_on_its_stack_with_its_apps() {
        let (home, stack, object, other) = (part(), part(), part(), part());
        let args = stack + 20 * 8;
        assert_eq!(owner(args, home), None, "nothing on the stack");
        let owner_class = class(OWNER_CLASS);
        // One of another home screen is passed over.
        put(other, owner_class);
        put(other + OWNER_HOME, 1usize);
        put(stack + 15 * 8, other);
        put(object, owner_class | 0x0300_0000_0000_0000);
        put(object + OWNER_HOME, home);
        put(stack + 12 * 8, object);
        assert_eq!(owner(args, home), Some(object));

        assert!(name_app(args, home).is_err(), "no list yet");
        let (list, array, entry) = (part(), part(), part());
        put(object + OWNER_APPS, list);
        put(list + LIST_ARRAY, array);
        put(list + LIST_COUNT, 2u32);
        put(array + ARRAY_ROOM, 4u32);
        put(array + ARRAY_FIRST, part());
        put(array + ARRAY_FIRST + 8, entry);
        put(entry + ENTRY_NAME, 77u32);
        assert!(name_app(args, home).is_err(), "not in it");
        put(entry + ENTRY_ID, APP);
        assert_eq!(name_app(args, home), Ok(77));
        assert_eq!(read(entry + ENTRY_NAME), Some(TILE_LABEL));
    }
}
