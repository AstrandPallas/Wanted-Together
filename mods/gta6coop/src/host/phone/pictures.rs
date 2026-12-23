//! Pictures of ours in the game's UI: the app's icon. A screen names a
//! picture by a hash of its name; each of ours is made a texture of the
//! game's and put in its picture store under that hash.
//!
//! The store alone isn't enough: the UI looks a picture up in the list its
//! files came with. So the three questions it asks there (which picture,
//! is it loaded, how big is it) are answered here for ours.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use super::super::thread::{self, read};
use super::super::{detour, say};
use super::{Fun, guarded, locked};
use crate::phone::joaat;

/// The store of pictures: its place and its class.
const STORE_AT: usize = 0x0AB4_2E88;
const STORE_CLASS_AT: usize = 0x061C_F7C0;
/// `(store, key) -> whether it has one`.
const HAS: Fun = Fun(0x01D5_A310, &[0x44, 0x8B, 0x91, 0x98, 0x00, 0x00, 0x00]);
/// `(name, shape, 0, 2, pixels, 8, 0, extra, 0, null) -> texture`.
const NEW_TEXTURE: Fun = Fun(0x0034_BEB0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x68]);
type NewTextureFn = extern "C" fn(u64, *const Shape, u32, u32, *const Pixels, u32, u8, *mut u8, u64, usize) -> usize;
/// The game's memory: `(size) -> block`.
const ALLOCATE: Fun = Fun(0x04F9_7130, &[0xBA, 0x10, 0x00, 0x00, 0x00, 0xE9]);
/// A set of textures: `(its block)`, `(set, hash, texture) -> whether`.
const NEW_SET: Fun = Fun(0x01D5_A370, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0xE8]);
const SET_SIZE: usize = 0x40;
const PUT_IN_SET: Fun = Fun(0x05C0_61F0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCF]);
/// `(&store, &slot, key, set)`: the slot stays as it was when refused.
const STORE_SET: Fun = Fun(0x01D5_A3E0, &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28]);
const NO_SLOT: u32 = 0x3F_FFFF;

/// What the UI asks of a picture. `(renderer's caller, data, key, where)`
/// gives its image; ours come from the store: `(renderer, flags, key,
/// texture's hash, where)`.
const IMAGE_OF: Fun = Fun(0x0403_7A10, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCF, 0x4C, 0x89, 0xC1]);
type ImageOfFn = extern "C" fn(usize, usize, u64, *const [f32; 4]) -> usize;
const FROM_STORE: Fun = Fun(0x01A2_FED0, &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60]);
type FromStoreFn = extern "C" fn(usize, u32, u64, u32, *const Where) -> usize;
/// `(reference) -> whether it is loaded`; the key is its second number.
const LOADED: Fun = Fun(0x013B_8A20, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30]);
type LoadedFn = extern "C" fn(*const u64) -> u8;
/// `(out, key)`: its width and height.
const SIZE_OF: Fun = Fun(0x015B_E960, &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7, 0x01]);
type SizeOfFn = extern "C" fn(*mut [f32; 2], u64);

static IMAGE_OF_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static LOADED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static SIZE_OF_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FROM_STORE_FN: AtomicUsize = AtomicUsize::new(0);

/// A texture's shape: one level, 8 bits each of red, green, blue and alpha.
#[repr(C)]
struct Shape {
    width: u16,
    height: u16,
    depth: u16,
    levels: u8,
    format: u8,
    rest: [u8; 8],
}

#[repr(C)]
struct Pixels {
    at: *const u8,
    size: u64,
    rest: [u64; 3],
}

#[repr(C, align(16))]
struct Where([f32; 4]);

/// One of ours (key 0: free).
struct Picture {
    key: AtomicU64,
    /// The hash its texture has in its set.
    texture: AtomicU32,
    width: AtomicU32,
    height: AtomicU32,
}

static OURS: [Picture; 4] =
    [const { Picture { key: AtomicU64::new(0), texture: AtomicU32::new(0), width: AtomicU32::new(0), height: AtomicU32::new(0) } }; 4];

fn ours(key: u64) -> Option<&'static Picture> {
    OURS.iter().find(|p| key != 0 && p.key.load(Ordering::Acquire) == key)
}

/// What is changed to pass by here first.
#[cfg(test)]
pub const HOOKED: &[usize] = &[IMAGE_OF.0, LOADED.0, SIZE_OF.0];

pub fn check(base: usize) -> Result<(), String> {
    [HAS, NEW_TEXTURE, ALLOCATE, NEW_SET, PUT_IN_SET, STORE_SET, IMAGE_OF, FROM_STORE, LOADED, SIZE_OF].iter().try_for_each(|f| f.find(base).map(|_| ()))
}

pub fn start(base: usize) -> Result<(), String> {
    FROM_STORE_FN.store(FROM_STORE.find(base)?, Ordering::Release);
    // SAFETY: each the function's own kind, checked to be the one known.
    unsafe {
        detour::hook(IMAGE_OF.find(base)?, on_image_of as *const () as usize, None, |o| IMAGE_OF_ORIGINAL.store(o, Ordering::Release))?;
        detour::hook(LOADED.find(base)?, on_loaded as *const () as usize, None, |o| LOADED_ORIGINAL.store(o, Ordering::Release))?;
        detour::hook(SIZE_OF.find(base)?, on_size_of as *const () as usize, None, |o| SIZE_OF_ORIGINAL.store(o, Ordering::Release))
    }
}

extern "C" fn on_image_of(caller: usize, data: usize, key: u64, place: *const [f32; 4]) -> usize {
    if let Some(p) = ours(key)
        && let (Some(renderer), Some(flags)) = (read::<usize>(caller + 0x18).filter(|&r| r != 0), read::<u32>(data + 0x10))
        && !place.is_null()
    {
        // SAFETY: the game's function of this kind, checked at the start;
        // `place` is the caller's, for the original to read.
        let image = unsafe {
            let from_store = std::mem::transmute::<usize, FromStoreFn>(FROM_STORE_FN.load(Ordering::Acquire));
            from_store(renderer, flags, key, p.texture.load(Ordering::Relaxed), &Where(place.read_unaligned()))
        };
        if image != 0 {
            return image;
        }
    }
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, ImageOfFn>(IMAGE_OF_ORIGINAL.load(Ordering::Acquire)) };
    original(caller, data, key, place)
}

extern "C" fn on_loaded(reference: *const u64) -> u8 {
    // SAFETY: the game's reference, whose key the original reads first.
    if !reference.is_null() && ours(unsafe { reference.add(1).read_unaligned() }).is_some() {
        return 1;
    }
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, LoadedFn>(LOADED_ORIGINAL.load(Ordering::Acquire)) };
    original(reference)
}

extern "C" fn on_size_of(out: *mut [f32; 2], key: u64) {
    if let Some(p) = ours(key).filter(|_| !out.is_null()) {
        // SAFETY: the caller's two numbers to fill.
        unsafe { out.write_unaligned([&p.width, &p.height].map(|v| v.load(Ordering::Relaxed) as f32)) };
        return;
    }
    // SAFETY: the way to the original, of this kind, set before the hook.
    let original = unsafe { std::mem::transmute::<usize, SizeOfFn>(SIZE_OF_ORIGINAL.load(Ordering::Acquire)) };
    original(out, key);
}

/// The key the UI knows a picture of this name by.
pub fn key_of(name: &str) -> u64 {
    murmur3(name.to_ascii_lowercase().as_bytes())
}

/// Puts a picture (RGBA, 4 bytes a pixel) in the game's store under `name`,
/// unless it is there, and gives its key. Only from the tick. A refusal is
/// final: the same picture isn't tried again.
pub fn add(name: &str, width: u32, height: u32, pixels: &'static [u8]) -> Result<u64, String> {
    static REFUSED: std::sync::Mutex<Vec<(u64, String)>> = std::sync::Mutex::new(Vec::new());
    let key = key_of(name);
    if ours(key).is_some() {
        return Ok(key);
    }
    if let Some(r) = super::super::lock(&REFUSED).iter().find(|r| r.0 == key) {
        return Err(r.1.clone());
    }
    let base = super::game_base().ok_or("no game")?;
    if read::<usize>(base + STORE_AT) != Some(base + STORE_CLASS_AT) {
        return Err("the game's picture store isn't there yet".into());
    }
    if !thread::runs_scripts() {
        return Err("not on a thread that runs scripts".into());
    }
    let free = OURS.iter().find(|p| p.key.load(Ordering::Relaxed) == 0).ok_or("no room for another picture")?;
    let texture = joaat(name);
    match guarded(|| locked(|| store(base, key, texture, width, height, pixels))).and_then(|r| r).and_then(|r| r) {
        Ok(slot) => {
            free.texture.store(texture, Ordering::Relaxed);
            free.width.store(width, Ordering::Relaxed);
            free.height.store(height, Ordering::Relaxed);
            free.key.store(key, Ordering::Release);
            say(&format!("phone: the picture {name} is in the game's store (slot {slot})"));
            Ok(key)
        }
        Err(why) => {
            let why = format!("the picture {name}: {why}");
            say(&format!("phone: {why}"));
            super::super::lock(&REFUSED).push((key, why.clone()));
            Err(why)
        }
    }
}

/// Makes the texture, puts it in a set of its own and that in the store.
/// What a refusal leaves behind is not freed: it happens once at most.
fn store(base: usize, key: u64, texture: u32, width: u32, height: u32, pixels: &'static [u8]) -> Result<u32, String> {
    let side = |v: u32| u16::try_from(v).map_err(|_| "it is too big".to_string());
    let shape = Shape { width: side(width)?, height: side(height)?, depth: 1, levels: 1, format: 0x1C, rest: [0xFF, 0, 1, 0, 0, 0, 0, 0] };
    if pixels.len() != width as usize * height as usize * 4 {
        return Err("its pixels don't fit its size".into());
    }
    let source = Pixels { at: pixels.as_ptr(), size: pixels.len() as u64, rest: [0; 3] };
    // SAFETY: functions of this build, their code checked, called as the
    // game's own loading of a picture calls them, with the UI's lock held.
    unsafe {
        let has = std::mem::transmute::<usize, extern "C" fn(usize, u64) -> bool>(HAS.find(base)?);
        let new_texture = std::mem::transmute::<usize, NewTextureFn>(NEW_TEXTURE.find(base)?);
        let allocate = std::mem::transmute::<usize, extern "C" fn(usize) -> usize>(ALLOCATE.find(base)?);
        let new_set = std::mem::transmute::<usize, extern "C" fn(usize) -> usize>(NEW_SET.find(base)?);
        let put_in_set = std::mem::transmute::<usize, extern "C" fn(usize, u32, usize) -> bool>(PUT_IN_SET.find(base)?);
        let store_set = std::mem::transmute::<usize, extern "C" fn(*const usize, *mut u32, u64, usize)>(STORE_SET.find(base)?);
        let at = base + STORE_AT;
        if has(at, key) {
            return Err("the game has one of that name".into());
        }
        let mut extra = [0u8; 0x30];
        let made = new_texture(0, &shape, 0, 2, &source, 8, 0, extra.as_mut_ptr(), 0, 0);
        if made == 0 {
            return Err("the game made no texture of it".into());
        }
        let set = allocate(SET_SIZE);
        if set == 0 {
            return Err("the game had no memory for it".into());
        }
        new_set(set);
        if !put_in_set(set, texture, made) {
            return Err("its texture wasn't taken".into());
        }
        let mut slot = NO_SLOT;
        store_set(&at, &mut slot, key, set);
        if slot == NO_SLOT { Err("the store had no room".into()) } else { Ok(slot) }
    }
}

/// The lower half of MurmurHash3's 128-bit hash for 64-bit machines.
fn murmur3(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    fn mix(mut k: u64) -> u64 {
        k = (k ^ (k >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        k = (k ^ (k >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    }
    let first = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let second = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    // A block of 16 bytes as two numbers.
    let halves = |b: [u8; 16]| {
        let v = u128::from_le_bytes(b);
        (v as u64, (v >> 64) as u64)
    };
    let (mut h1, mut h2) = (0u64, 0u64);
    let (blocks, rest) = data.as_chunks::<16>();
    let mut last = [0u8; 16];
    last[..rest.len()].copy_from_slice(rest);
    for (k1, k2) in blocks.iter().copied().map(halves) {
        h1 = (h1 ^ first(k1)).rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 = (h2 ^ second(k2)).rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let (k1, k2) = halves(last);
    h1 ^= first(k1) ^ data.len() as u64;
    h2 ^= second(k2) ^ data.len() as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    let (h1, h2) = (mix(h1), mix(h2));
    h1.wrapping_add(h2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hash_as_the_game_does() {
        // The key our screen file has for its picture.
        assert_eq!(key_of("gta6coop_screen"), 0xd563_0d25_1068_3c12);
        assert_eq!(key_of("GTA6COOP_Screen"), key_of("gta6coop_screen"));
        assert_eq!(murmur3(b""), 0);
        assert_eq!(murmur3(b"The quick brown fox jumps over the lazy dog"), 0xe34b_bc7b_bc07_1b6c);
    }

    #[test]
    fn the_games_structs_have_their_sizes() {
        assert_eq!(size_of::<Shape>(), 16);
        assert_eq!(size_of::<Pixels>(), 40);
        assert_eq!(align_of::<Where>(), 16);
    }
}
