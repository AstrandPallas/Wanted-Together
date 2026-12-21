# The Co-op app inside the phone (research, 2026-12-19)

Today the Co-op app is an overlay. `phone.rs` adds a tile through VISE. When the tile is tapped, the menu is drawn by ViceHook over VISE's `phone_screen_rect`, and `phone_overlay_set` claims the phone while the menu is up. The phone underneath never shows our content. This note is about getting the game itself to draw the app on the phone.

## What the game and VISE allow (VISE main, docs/ui/*.md and docs/re-deep/phone-3d-apps-1.0.2.1.md)

- The phone's screens belong to the phone script. VISE: "native live drawing on the phone glass remains unavailable". Its own `phone_app.luau` and live canvases are overlays too, so nobody draws on the glass yet.
- The glass is a render target: `UiCellphoneApplicationBase._renderTargetId`, a 512x512 RGBA8 texture. The `MV_Phone` movie (864x1536 logical, `VB_PhoneScaler`) is drawn into it, and the phone model samples it. VISE traced how the target is made (`0x03C052D0`) and bound (`0x03C17F90`). It did not find where the target is written each frame or the GPU fence, which a copy into it would need.
- Pictures: `picture_rgba` (up to 4096 px) uploaded again under the **same name replaces the texture and keeps the key**. An image already showing it keeps the old pixels until it looks the key up again.
- Screens the game draws with a picture of ours:
  - wallpaper (`wallpaper_set`, home `+0x50`, 2048 px max): only on the home grid, under the tiles.
  - the call screen (`call_show` / `call_update`): caller, status, icon and a **background picture** (`_backgroundTiledTextureId`). The docs give no size for it and don't say how much of the screen it fills.
- A borrowed stock screen: `phone_app_add_clone` puts up a tile that opens a stock app. `phone_label_show` rewrites its data-bound texts. `phone_select_watch` / `phone_select_poll` count Select presses on rows. It only covers the Settings screen's plug-in section, which is **two rows**. VISE marks its phone script-heap writer as not run in a game yet.
- The C table (`vise_gameui_api_v1`) also has `phone_screen_state`, which gives the phone's state each frame.

## Options

| # | Approach | In the phone? | Effort | Risk |
|---|---|---|---|---|
| A | **Menu as a picture on the call screen**: draw the menu into RGBA in Rust, upload it with `picture_rgba` under one name, and show it as the call screen's background. On each change, upload again and call `call_update` so the screen looks the key up again. Input stays as it is now: controls switched off, keys read through ViceHook. | Yes: the game draws it on the glass, so it moves, tilts and is lit with the phone. | Medium. It needs a small software drawing path for the menu (shapes plus text: `tiny-skia` and `fontdue`), the C slots and signatures for `call_show` / `call_update` from VISE's `core/include/vise/game_ui.hpp`, and a check of what the call screen draws over the background. | The call screen's own parts (name, status, buttons) may cover part of it. Updates may lag a frame. The phone's call state may get stuck. |
| B | **Borrowed Settings screen** (clone tile, rewritten labels, watched rows). | Yes, in the game's own widgets. | Low to medium. | Two rows only, untested in a game. Enough for a "Host / Join" quick card, not the whole menu. |
| C | **Write into the glass render target** from ViceHook's D3D12 side, after the movie draws and before the phone samples it. | Yes, fully, with any content. | High: unsolved reverse engineering (the write point and the fence), plus a ViceHook change. | Crashes and GPU hangs. VISE hasn't done it. |
| D | **Make the overlay feel inside**: follow `phone_screen_state` each frame, clip to the glass's round corners, fade in and out with the phone's raise and lower, hide while the phone moves. | No, but it looks much closer. | Low. | Low. |

## Option C: what the game's code says (1.0.2.1, our own reading)

VISE's three "render target" addresses are **script natives** (see `docs/game-map.md`). Their handlers are in `game_scarlett_master.exe`, and the phone script calls them through wrappers in `shared.zscript` (around `0x5151f2`):

| Native | Handler | What it does |
|---|---|---|
| `N_1c97bb4b57671734(i i i i) -> q` | `0x3c052d0` → `0x2615f50` | Makes a render target: `(log2 width, log2 height, format, flag)`. The phone asks for `(9, 9, 0x1C, ..)`: 512x512 RGBA8. Returns an int id. |
| `N_8322b5196d98c143(q q i i) -> q` | `0x3c17f90` → `0x26175a0` | Binds a target to an entity: `(entity guid, 0, target id)`. |
| `N_b349b42239365cdf(i)` | `0x3c06ef0` | Frees a target (the wrapper skips -1 and sets it to -1). |
| `DRAW_RECT_RT(slot, x, y, w, h, heading, r, g, b, a)` | `0x3c07a00` → `0x3c34cc0` | Draws a rect into a target. `shared.zscript` fills one whole with `(0.5, 0.5, 1, 1)`. |
| `N_0966bc4a9f574fc6(entity, i)` + `N_05db53ce80f94ee6(entity, that)` | `0x3c0c270`, `0x3c1ab20` | Get an entity's render id. Scripts then call `SET_TEXT_RENDER_ID(id)`, draw a whole-target `DRAW_SPRITE_HASH64_UV`, and switch back to `N_92c93f43e72ca7d7()`, the default id. This is GTA V's "named render target" pattern. |

What matters:

- Both bind and `DRAW_RECT_RT` turn the target id into a handle with `0xdc57f0`. That function **only accepts 0..7**: anything else, or -1, gives 0. Render targets are a fixed table of eight slots, so a wrong slot draws to nothing.
- Script draws are queued and drawn by the game's render thread. The game deals with the GPU timing that blocked VISE's "write into the target from D3D12" plan.
- Plan: find the phone's slot, then draw the menu into it each frame. The menu would be one sprite of our picture (`picture_rgba`, uploaded again when the menu changes), drawn with `SET_TEXT_RENDER_ID` and `DRAW_SPRITE_HASH64_UV`, or as rects plus text. The phone movie clears its target each frame. Whether our draw lands after that clear is the first thing to see.

### Test 1: paint slots 0-7 (done 2026-12-19)

`DRAW_RECT_RT(slot, ..)` with the default render id (0) covered the **whole screen**. Slots 1 and 2 showed TV shows tinted by our colour; the rest were plain colour. So `DRAW_RECT_RT` draws video slot `slot` (the TV channels, plain colour when the slot is empty) as a rect **into the current render id**. It doesn't pick where to draw. The eight slots are video sources, not the phone. The default render id is 0.

### Test 2: paint the ids the phone script uses (`glass.rs`)

`SET_TEXT_RENDER_ID` just stores its id (`0x44ed660`) and checks nothing, so guessing ids is unsafe. Instead the mod uses ViceHook's `nativeWatch` (0.10.0+) to watch the scripts' own calls to create/bind/release target, the entity render-id lookups and `SET_TEXT_RENDER_ID`, and logs each distinct call (`glass` lines). The test then paints, in turn, only ids the game gave:

1. the newest bound prop's render id (`N_0966…(prop, 0)`, then `N_05db…`),
2. the bound target's own id,
3. non-zero ids scripts passed to `SET_TEXT_RENDER_ID`.

Each is painted as `SET_TEXT_RENDER_ID(id)`, `DRAW_RECT_RT(3, 0.5, 0.5, 0.8, 0.8, colour)` (empty video slot = plain colour, 80% so its edge shows), then back to the default id.

How to run: take the phone out (so the phone script binds its screen while we watch), open the Co-op app, Settings > Phone app screen position > **Test: paint the phone's screen**, Backspace out, and watch the phone. The notice names each colour and id. If it says no phone screen was seen yet, put the phone away, take it out again and retry.

**Result (2026-12-19):** the watch worked. On take-out, the phone script calls `create(512, 512, 0x1C, 1)` and gets **target 35**, then `bind(prop, 0, 35)`. When the phone is put away it releases 35, and it binds again on the next take-out. **No script calls `SET_TEXT_RENDER_ID`**: the phone's movie draws the screen, not script draws. The prop's TV-style render id is -1: `N_0966…(prop, 0)` gives `0x3D8A9E36`, and `N_05db…` gives -1. Painting `SET_TEXT_RENDER_ID(35)` showed nothing on the phone.

### Test 3: swap in our own target

We make our own 512x512 target with the phone's own call, bind it to the phone prop in place of 35, and paint it magenta through `SET_TEXT_RENDER_ID(ours)` for 8 s. Then 35 is bound back and ours released. That's also done early if the phone is put away, and on unload. No movie draws into our target, so:

- **glass black or blank**: the swap works, and our draw doesn't reach a target this way. Next, find how a target id becomes something we can draw into.
- **glass magenta**: we can draw on the phone. Next, draw the menu as a picture.
- **no change**: the bind didn't take.

**Result (2026-12-19):** the glass changed **during** the test: it showed a lock-screen keypad, a stale frame left in fresh, uncleared memory. It was back to normal after putting the phone away and taking it out. No magenta appeared. The log shows our `create` returned **35**, the phone's own id. The phone script frees 35 right after making it and keeps binding the id, so the pool handed it out again. Re-creating slot 35 gave the prop a new texture, and the phone's movie went on drawing into the old one. **So we can own what the phone's glass shows.** What's missing is drawing into that target. (Bug fixed after this run: the test freed 35 at the end. It now never frees the phone's id.)

### What the drawing id is (code)

- `SET_TEXT_RENDER_ID` only stores the id in a global (`0x9E24988`). Readers: `0x29e2e70` builds each 2D draw command and copies the id into command `+0x20`. Id 0 sets "to the screen" (`+0x39` bit 0). The id is resolved later, at render time; that resolver isn't found yet.
- Scripts only ever follow `SET_TEXT_RENDER_ID` with **sprite** draws (`DRAW_SPRITE_UV`, `DRAW_SPRITE_HASH64_UV`), never `DRAW_RECT_RT`. `DRAW_RECT_RT` draws a video slot and may ignore the drawing id. Its textures come from script data, not literals.
- `N_05db…` (`0x15b9640`) looks the entity up in a hashed table and reads `[entity+0x20]+0x60`. That's the TV "linked target" path, which gives -1 for the phone prop.

Next: find the render-time resolver of command `+0x20` (does it index the `create` pool, or a separate render-id table?). Then retry with a sprite of a known texture (a VISE picture, once its texture/txd hashes are known). Also query `N_05db…` again *after* binding our target.

### Test 4: the texture table (2026-12-19)

The create/bind natives work on the game's **runtime texture table**: a block count at RVA `0x7661208`, then blocks at `[0x7661210]`. Each block is 16 control bytes (0x80 = empty) plus 16 entries of 0x88 bytes; an entry is id, …, format, format, width, height, and two texture-object pointers at `+0x48` and `+0x58`. The id is the free slot plus `byte[0x765f9dc]` plus 3. The dump read it right: **id 35, 0x1C, 512x512 was the only entry.** Our `create` replaced both texture objects.

- No script ever draws into this texture. The phone's C++ UI (`UiCellphoneApplicationBase._renderTargetId`) renders into it. `SET_TEXT_RENDER_ID` ids are a separate system: a draw command keeps the id at `+0x20`, and 0 means the screen. So **script drawing can't reach the glass**.
- **VISE pictures aren't in this table.** `vise_core.dll` makes them with the game's texture code (`picture.create_texture`, `txd.*`, a texture dictionary in the game's picture store, a 64-bit key). It can also override a game picture asset by name.

**Conclusion for C:** putting our pixels on the glass directly would mean swapping texture objects inside the game's table under VODKA's GPU translation. That's fragile, and nothing does it today. The way the game itself gets pictures onto the glass is the phone UI. Anything the phone UI draws (call-screen background, page images, tiles) is rendered *into* the glass texture. So option A is on-glass for real: it moves, tilts and is lit with the phone, and VISE re-uploads under the same name to update it.

### Test 5: a picture on the call screen (`callcard.rs`)

VISE's C table (`core/include/vise/game_ui.hpp`) has the call screen at slots 57-60 (`phone_call_show`, `_update`, `_end`, `_state`). `can_launch` is 0 on 1.0.2.1: VISE can restyle a call screen but can't open one from a closed phone. Callable contacts (slots 78-82) would bring one up, but the installed VISE 0.7.1 doesn't have them. So the test uploads a 512x1024 test card (eight coloured bands, a 64 px grid, a white border, a white square top left, a black one bottom right). Then `phone_call_show` arms it as the background (`_backgroundTiledTextureId`) for the **next** call screen, whichever contact the player calls. The log (`card` lines) shows each change of the call state.

How to run: Settings > Phone app screen position > **Test: picture on the call screen** (`mod coop phone card`). Then call any contact from the phone. Press the button again to end the override.

What to look for: does the card show? How much of it (which bands, which corners)? What does the call screen draw over it? Is it stretched or tiled ("Tiled" is in the field's name)?

### Test 6: the texture's own memory (VODKA)

The game's texture object (table entry +0x48) holds VODKA's texture at +0x20. Its method table is in `vodka.exe` (+0x1547440). VODKA is the Rust layer that runs the Xbox build on PC, and the object follows the `ID3D12Resource` layout: [10] GetDesc copies the description at +0x10 (2D, 512x1024, format 29 = RGBA8 sRGB). [12] WriteToSubresource returns E_NOTIMPL. [8] Map works: it gave S_OK and CPU memory at 0x1818c00000 (the same address after the target was re-created, 0x2c0000 bytes writable).

That memory was all zeros while the phone showed its lock screen, so the GPU's drawing never comes back to it. Magenta written there stayed (the next run read it back) but never reached the glass. For a render target, VODKA doesn't upload CPU writes. Pixels written by the CPU only reach the screen through textures VODKA uploads, such as pictures (`picture_rgba`).

### Test 7: the game's picture-only app (`app_texture_display_only`)

The phone's apps are data in `data.rpf/data/ui/ui_content.rpf/phone/`, as RBF0 files (`tools/rpf/rbf.py` reads and writes them, and all 1,459 UI files round-trip byte for byte). VODKA loads loose replacements from `VODKA/mods/<mount>/...`.

- `app_texture_display_only`'s only screen is one `UIImage` stretched over the phone. It is bound to `UiTextureDisplayOnly._textureDisplayTxd`, `_textureDisplayTxn` and `_textureDisplayTiledTextureId`.
- The launcher flow (`ui_content.rpf/9645f8a2a96c09f2.zmt`, `phone_launcher`) links the home screen to every app (`to_app_texture_display_only` among them).
- A tile press sends the script event `LaunchFocusedApp` (joaat 0xE15DE0A1) on `CELLPHONE`. The gamemodes script (`947d998bd81f7ac1`) maps app ids to link hashes at 0xbfc62: picture app 302610546 maps to `to_app_texture_display_only` (0x764C2EEE), weather 1578688043, gallery 444471228.
- A VISE clone tile (`phone_app_add_clone`, slot 47) with stock id 302610546 is accepted (status 0) but never lands. VISE places a clone only beside its stock app on the home screen, and the picture app isn't there.

### Test 8: Weather's tile to the picture app, served by vise-vfs

`tools/rpf/phone_picture_app.py` swaps the IDs of the `app_weather` and `app_texture_display_only` states in `phone/phone_launcher.zmt` (name64 `9645f8a2a96c09f2`), so the file keeps its size. `vicerpf mod pack --loose` then wrote `platform/data/ui/ui_content.rpf` in place, keeping the signature (verify: 0 problems). Copied to `VODKA/mods/platform/data/ui/ui_content.rpf`, with `allow_rpf_overrides=1` in `vise-vfs.ini`. vise-vfs found it ("1 loose override across 1 mount [platform:/]") and hooked `fiDevice::GetDevice`, but **the game crashed on launch**. vise.log ends at the font atlas read. VODKA's own log (`%LOCALAPPDATA%\larp\data`) wasn't readable from the agent. The install was removed.

vise-vfs may not serve a nested archive the way the game opens it. vicerpf's own mod loader (`vicerpf_mods.dll`) is the tested way: under larp, it serves rebuilt and loose nested archives (`platform/data/credits/credits.rpf`).

### Test 9: the same change through vicerpf's mod loader

`vicerpf_mods.dll` (downloaded by `vicerpf mod loader`, SHA-256 checked) in `VODKA\mods`, the change installed as the vicerpf mod `gta6coop-phone`. The VODKA launcher lists the DLL under native mods and first switched it off (`.disabled`). Switched on, it loaded under VODKA: `archive signature switch RVA 0x8EC200`, `open G:\data.rpf -> ...\mods\rpf\data.rpf`. With the launcher swap alone (signature kept), **Weather opened the picture app**: nothing on screen changed, and the phone froze with no way out.

Why: the picture app's screen has no Back behavior (a script closes it). Weather's screen has a `uiScreenHotkeyBehavior` "back" that sends script event `CELLPHONE`/`EXIT` on `rage__fwuiInputMessageBack`. `phone_picture_app.py` now copies that behavior onto `phone/app_texture_display_only/screens/app_texture_display_only_main`. The screen grows (1333 -> 1621 bytes), so the archives are rebuilt and need the loader's signature switch. Untested.

In the game: Back now leaves the app, and the rebuilt archive loaded under VODKA. The screen stayed empty, as nothing fills the script fields its image is bound to.

### Test 10: our picture by name

VISE files a picture under the **name64** of its name: the old test card `gta6coop_call_card` had key `0xC7AD5C4A66C00CDE`, and `vicerpf hash name64 gta6coop_call_card` gives the same. So the picture app's image drops its three script bindings and names `TiledTextureId` `gta6coop_screen`, the way Weather's background images name theirs. The mod uploads a 576x1024 test picture under that name with the tile icon: a cyan band at the top, a magenta one at the bottom, and the icon in the middle. It logs `screen picture 'gta6coop_screen' ...`. **In the game (2026-12-21): Weather showed the picture full-screen, the right way up: cyan band at the top, magenta at the bottom, the icon in the middle.**

## Recommendation

Spike **A** first. It's the only route today that puts the whole menu on the glass and is drawn by the game. Before writing any drawing code, check two things in the game:

1. Call `call_show` with a test background (a loud grid picture). Note how much of the glass it covers, what sits on top of it, and whether Back or putting the phone away ends it cleanly.
2. Upload again under the same name and call `call_update`. Check that the new pixels appear, and how quickly.

If the call screen covers too much, fall back to **D**. It's worth doing anyway as polish for the larp/no-VISE path. Keep **B** in mind for a small native "quick actions" card. **C** is a research project to start only if VISE or others make progress on the write point.
