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

### Test 11: the menu drawn into the picture

The mod now draws the Co-op app in software (`src/raster.rs`): the same layout as the overlay (`phone_app_layout`), laid out for a 576x1024 "window". It uses glyphs made from DejaVu Sans by `tools/make_phone_font.py`, because ViceHook's Windows fonts can't be shipped. It sends the picture as `gta6coop_screen` whenever the menu changes, at most every other tick. Uploading under the same name replaces the picture and keeps its key (VISE's docs). A picture already on screen may keep the old texture until the game looks the key up again.

When the picture app counts as open: VISE's `phone_screen_state` (slot 76, `vise_gameui_phone_state_v1`, 128 bytes) reports the home screen's focus. The app counts as opened when Weather is focused (kind 3, stock app, id 1578688043) and the phone's select or the game's accept goes down. The menu then opens with the overlay off. It waits for that press to end, reads the game's controls as the overlay does, and keeps play still. On a page below the first, the game's back is switched off so only the menu goes back. Closing: the phone put away, the menu left (Back on its first page, which also leaves the app), or the focus changing. Every change in the focus is logged (`phone focus: ...`), since how it reads while a stock app is open isn't documented. Untested.

## Recommendation

Spike **A** first. It's the only route today that puts the whole menu on the glass and is drawn by the game. Before writing any drawing code, check two things in the game:

1. Call `call_show` with a test background (a loud grid picture). Note how much of the glass it covers, what sits on top of it, and whether Back or putting the phone away ends it cleanly.
2. Upload again under the same name and call `call_update`. Check that the new pixels appear, and how quickly.

If the call screen covers too much, fall back to **D**. It's worth doing anyway as polish for the larp/no-VISE path. Keep **B** in mind for a small native "quick actions" card. **C** is a research project to start only if VISE or others make progress on the write point.

### Test 12: does text change on the phone while it shows? (2026-12-21)

Test 11 in game: Weather opens the picture app and our menu is drawn in it,
and the menu takes the pad (the log shows up, down, left, accept and back
reaching it, and accept started hosting). But the phone keeps showing the
first picture: re-uploading `gta6coop_screen` under the same name replaces
the texture, but the image on screen never asks for it again. So the menu
looks frozen, and Back inside a sub-page only steps the (invisible) menu up
a page, which looks like Back not working.

VISE's docs have no call that makes an image on screen ask again. Its
`text_set` (slot 74) is documented as words that can change while shown.
So the picture screen gets a line of text whose label is `GTA6COOP_LIVE`
(style `WEATHER_APP_TEXT_TITLE`, 40 px from the top), and the mod sets it
4 times a second to a count and the highlighted row. If it changes live,
the app can be built from text lines instead of one picture.

Result: the line showed but never changed. Words named by a fixed label are
read once, when the screen is built, just like the fixed picture name.

### Test 13: the game's own way, a script object's field (2026-12-21)

How the game's apps update: the screen links an element to a field of a
named object (`UiWeatherApp._locationText`), a script registers that object
(`_REGISTER_OBJECT`, `N_a6f162820ac173a1(type hash, object)`), writes the
field and passes the field's address to `_EVENTS_UI_NOTIFY_FIELD_CHANGED`
(`N_635b9dbec306df1d`). The screen then reads the field again.

Watching those natives in play (uibind.rs):

- `UiTextureDisplayOnly` (fields `_textureDisplayTxd` i64 +0x28,
  `_textureDisplayTxn` i32 +0x30, registered by `gamemodes`) is never
  registered in play, so the picture app's own links stay empty.
- `UiWeatherApp` (0x09d92f7e) is registered the moment the Weather tile
  opens, still, since the tile's app logic runs whatever screen it shows,
  and let go (`N_74ec2c525d399f5c(object)`) when it closes. Its fields
  include `_currentIconTiledTextureId` (i64, +0x30), `_todayIcon…` (+0x40)
  and `_tomorrowIcon…` (+0x50): the same name64 keys VISE files our
  pictures under.

So the picture app's image now links `TiledTextureId` to
`UiWeatherApp._currentIconTiledTextureId`, and the mod:

- opens the Co-op app when Weather's object is registered and closes it
  when it is let go (no more guessing from button presses; Back at the
  menu's first page also closes the app in the same press);
- draws each change of the menu under one of two names in turn
  (`gta6coop_screen_a`/`_b`), writes the new key into the field and
  announces it, and puts it back if Weather's script writes its own icon;
- learns whether the script's field addresses sit 0 or 8 bytes from the
  registered object pointer from Weather's own announcements (+0x28/+0x2c
  or +0x34 seen), and writes nothing until it knows.

Result: Weather's object came at open (`UiWeatherApp registered at
0x264d71b50`), and its script announced +0x34 +0x38 +0x70 +0x78 in the same
tick, so the fields sit 8 bytes past the registered pointer (the icon field
at object + 8 + 0x30). The first picture went in with a call to the notify
native from the mod, and the game froze and crashed at once.

### Test 14: write the field, don't announce it (2026-12-21)

The mod writes our key into the icon field only, and logs what the field
held first and every announcement Weather's script makes on its object. If
this doesn't crash, calling the notify native from the mod's context was the
crash; if the screen shows our picture anyway, or at Weather's next
announcement, the key is the right kind.

Result: no crash. Our picture showed for a frame or two, then Weather's
cloud icon replaced it, though the field kept our key (the mod never had to
put it back). So the screen takes a field's value from the announcement,
which copies it: Weather's own announcement at open (cloud) arrived after
the screen first read our key.

### Test 15: announce through the game's own handler (2026-12-21)

`_EVENTS_UI_NOTIFY_FIELD_CHANGED`'s handler (RVA 0x44CC9A0) takes a lock of
its own, and the function it calls (0x141517f60) checks whether it runs on
the UI system's own thread and otherwise queues the change. So no outside
lock is needed. The mod now calls that handler directly from its script
fiber with a call context like the VM's (arguments at +0, count at +0x10),
after checking the handler's first bytes, in place of ViceHook's invoker
(which Test 13 used when it crashed).

Result: the handler wasn't called. Its first bytes at base + 0x44CC9A0
didn't match, most likely because the mod also asked ViceHook to watch that
native, and the watch patches the handler. The mod no longer watches the
notify natives (the 8-byte field offset is now fixed, as Tests 13 and 14
both measured), checks two pieces of the handler (its start and the
`movabs rcx, 0x635b9dbec306df1d` at +0x3a), and logs its bytes when they
don't match.

### Test 16: the handler is hooked by someone else

Result: same frame-then-cloud. The log showed the handler's first bytes are
`e9 5b 36 9c fb`, a 5-byte `jmp` over `push rsi; push rdi; sub rsp`: another
VODKA mod (likely VISE) hooks this native, even with ours no longer watching
it. The rest of the handler is unchanged.

Next: the mod does what the handler does itself, from its pieces, each
checked against the game file: take the UI lock (`0x140004b40` on
RVA 0xAAD44E0), call `0x141517f10` with the field address, then let the
lock go (`0x144d9dab0`).

### Test 17: the handler's pieces from ViceHook's tick

Result: the game froze inside the call (the "sent" line never came). The UI
lock is a per-thread recursive lock; another thread held it while waiting
on ours, so ViceHook's tick runs at a point in the frame where the game
can't take it.

### Test 18: announce on the script thread

The mod now only queues the picture on its tick. A watcher on
`GET_GAME_TIMER` (scripts call it every frame) writes the key into
Weather's field and runs the handler's pieces from there, on the script
thread while scripts run, where they announce their own fields.

Result: no freeze, same flash then cloud. ViceHook refused the watch: the
mod asked with an old (GTA V) hash for `GET_GAME_TIMER`, not this build's
(0x582c0998b0981713). Nothing was written or announced, so the flash of
our menu each time is the screen file's fixed `TiledTextureId` showing
before the binding takes over. The mod now takes the hash from the native
table, falling back to `PLAYER_PED_ID` and `GET_ID_OF_THIS_THREAD`.

### Test 19: announce after GET_GAME_TIMER (real hash)

Result: ViceHook took the watch, and the game froze in the announce on the
script thread too. Next: the watcher reads the UI lock's word first and
skips the frame when another thread holds it (free is
0xffffffff_00000000, the owner's thread index is the high half), marks
each step, and a watchdog thread logs the step an announce is stuck in.

### Test 20: lock check and watchdog

Result: froze, the lock check never fired and the watchdog logged nothing:
no announce was stuck inside one of its steps. So the freeze is either
before the steps or after an announce came back, as the screen takes our
picture.

### Test 21: dry announces first

The first three pictures announce Weather's field as it is (no change),
about a second apart, then ours goes in. A watchdog line every second for
15 s after each queue says how many announces (and dry ones) went through.

Result: no freeze. Both dry announces went through on the script thread
with the UI lock free (`0xffffffff00000000`). Only two pictures were sent
(a picture is drawn only when the menu changes), so ours never went in.
The announce is safe; the freezes came after it, with our key.

### Test 22: which key freezes

On a timer from the app's opening: 0.5 s a dry announce, 2.5 s the key of
the picture the screen file loaded (`gta6coop_screen`), 6 s our latest
picture's key (freshly uploaded `_a`/`_b`). Each step is logged.

Result: froze at step 2. The watchdog showed the dry announce done, then
the announce of `gta6coop_screen` stuck in `0x141517f10` (the change
itself) with the lock taken. The dispatcher (`0x141517f60`) takes a change
at once on the UI's own thread (`jmp 0x141b1a5a0`) and otherwise copies
the value into a queue. A real change on the script thread hangs there.

### Test 23: announce from the mod's own thread

The announce runs on a thread of the mod's (every 5 ms while one waits,
only when the UI lock is free), so the game queues the change for the
UI's thread. The script-thread watcher only notes the game's ids of the
script thread and of the UI's thread (UI manager at RVA 0x9E24DA8, +8)
for the log.

Result: crashed at once, in the copy of the value: `0x141c294f0` asks
`0x14133bda0` which script memory holds the field, from the running
script's context (null on the mod's thread: "read 0x50"). So an announce
must run while the script that owns the object (`gamemodes`) runs; inside
another script's `GET_GAME_TIMER` (Test 22) the lookup hangs. The mod's own
thread no longer announces.

`0x14133bda0` reads the thread's game allocator (`[TLS block + 0x1470]`)
to find the allocation the field is in; the mod's thread has none. It
isn't script-specific.

### Test 24: where the change hangs

Announces are back on the script thread (Test 22's setup, same timed
steps). If one doesn't come back in 2 s, the watchdog pauses that thread,
logs its RIP and the return addresses on its stack (as game RVAs or
module+offset), and lets it go, up to three times.

Result: froze in step 2 as expected, but the stack read was another
thread's (an idle game worker): every thread calling `GET_GAME_TIMER`
overwrote the noted id, and several do. Scripts run on more than one
thread. Next run notes the thread only as it starts an announce, and
scans 32 KB of its stack.

### Test 25

Result: froze in step 2. The announcing thread showed no frames of the
mod's: it was a game worker idling in the job system's wait
(`game+0x71bfd40` via `game+0x221c3c2`). Scripts run as fibers on worker
threads, and the change parks the script's fiber to wait on something.
Next run saves the fiber's stack pointer before the change and dumps the
return addresses below it (the parked frames inside the change).

### Test 26

Result: froze in step 2; the memory below the fiber's saved stack pointer
was not readable, so no frames. Next run logs that memory's region and
the callers above the pointer (whose stack the announce ran on).

### Test 27: the snapshot

A full dump of the frozen game (`cdb -pv`, `.dump /ma`, to E:) settled it:

- `vise.log` at the second of the announce: `[ViceHook] native watcher
  faulted and was dropped`. The change faulted on game script worker
  0x6344, ViceHook caught it and unwound past our code, and the UI lock
  (`game+0xAAD44E0`) stayed held: word `0x00006344_00000002`.
- ViceHook's thread 0x2374, running our mod's tick inside `nativeCall`,
  waits forever in the lock's take (`game+0x4bd6`): the freeze.
- The UI manager has no owner thread (`[mgr+8] = -1`), so the change
  always queues, and queueing looks the field up through the thread's
  current allocator (`[game TLS + 0x1470]`, read unchecked at
  `0x14133bdd1`). The worker had none; 0x2374 (inside a native call) and
  one other game thread had `0x115d25190`.
- larp swaps every `mov rax, gs:[0x58]` in the game for a call to a
  helper returning `gs:[0x58] + 0x70`: the game's TLS block is slot 14,
  not slot 0, so every earlier read of "the game's thread id" by the mod
  (and the "UI's thread" values in Tests 19–26) was of the wrong block.

Next run reads the block through larp's helper, announces only on a
thread whose current allocator is set (counting the chances passed
over), and watches all three per-frame natives.

### Test 28

Result: the thread data read through larp's helper gives real game ids
(the announce ran on 0x124c, script thread 0x124c), and that thread had
an allocator (0 chances passed over), yet the change still faulted
(`vise.log`: watcher faulted and dropped, the second of step 2). So the
allocator was not the whole story. Next run adds a vectored exception
handler that, on the announcing thread mid-announce only, notes the
fault (code, rip, address, registers, game frames on the stack), gives
the UI lock back, and lets the fault go on to ViceHook: the game should
not freeze, and the log names the faulting instruction.

### Test 29

Result: no freeze or crash. The fault was caught: `0xc0000005` at
`game+0x133c1c8`, `rcx = 0xd5630d2510683c10` (our key with its tag bits
cleared). The change looks up which heap block holds the field
(`0x133c160` walks block headers from a per-page table); it walked
onto the field itself (`rax = r8 = the field`) and read our key as a
block header. In the snapshot the "object" and everything near the
field is zeros: the field is script memory, not a heap object, and the
lookup isn't meant for it. Announcing into Weather's script fields from
outside is parked.

## A Co-op app of its own (2026-12-21)

Goal: a tile of its own (not Weather), and room for more custom apps.
The plan that scales: one "host" screen in the phone files that every
custom tile (VISE `phone_app_add`, one call per app) opens, showing the
picture of whichever tile was opened. Routing and live pictures are then
solved once.

### Test 30: what VISE's own tile opens

With `TILE_TEST` on (`phone.rs`), opening the Co-op tile draws nothing
of ours. The log gets the phone's focus and every UI object the game
registers or lets go in the next 20 s, so what the game puts up under
the tile can be seen and named.

**Result (Test 30).** VISE's Co-op tile lands in slot 14 and gets focus (kind 1, app 1279348737), but pressing it opens nothing: the phone stays on the home grid and the game registers no screen object. VISE only reports the press. Why: the phone script (`947d998bd81f7ac1`) asks `f_bfc62` for the pressed app's link hash, and for an id it doesn't know that returns 0, so no screen is opened.

## Test 31: every custom tile opens the picture app

`f_bfc62` is a binary search over the stock app ids. VISE's ids (0x4C415001 and up, 1279348737+) all fall in the leaf between 626544054 and 1493973799, whose "unknown app" exit is the `jmp` at code offset 0xbfe03 (to 0xc0099, return 0). `tools/rpf/phone_picture_app.py` now points that jump at the picture app's case (0xbff43, link `to_app_texture_display_only` 0x764C2EEE): a 4-byte operand change at file offset 0xbff85 of the stored script (`e1 5e a7 b6` → `f3 f1 a7 b6`, the operand coding from vicerpf's FORMAT.md), as a vicerpf `.patch.json` guarded by the script's SHA-256. Only ids no app uses reach that exit, so stock apps are unchanged, and **every** VISE tile now opens the one host screen: the base for any number of custom apps (the mod tells them apart with VISE `app_poll`).

The Weather launcher swap is gone: Weather is Weather again. The picture app's screen keeps Weather's Back behavior and shows `gta6coop_screen` by fixed name (no bindings, as in Test 10). With `TILE_TEST` on, the mod uploads the menu as `gta6coop_screen` once when the tile lands and again each time the tile opens, and the Weather path is off. `vicerpf mod check`: 0 errors. Untested in game.

**Result (Test 31).** The patched script was served (`vicerpf_mods.log` shows `story000_script.rpf` read from the mods folder, and the extracted script has `f3 f1 a7 b6` at 0xbff85), but the Co-op tile still opened nothing; Weather was normal again. The press never reached `f_bfc62`. The handler (around 0x1d720d) takes the focused app (`this+0xb8`) for `LaunchFocusedApp`, then returns if the app is in the set at `this+0xa0` or **not** in the set at `this+0xa8` (the apps the player has). VISE's ids are never in it. Also, `menu_picture` gives nothing while the overlay has never drawn the menu (no panel yet), so only the picture sent at load was up.

## Test 32: let unknown apps past the ownership check

A second byte patch: the `ret` after that check (code 0x1d72ad, file 0x1d742d, `50 62`) becomes `nop` (opcode 0, `00 00`). The earlier gate at 0x1d7230 already lets our id through (it pushes true for any app but 626544054 / -983591272). A tile has to be on the phone to have focus, so in play only VISE's tiles gain from this. `vicerpf mod check`: 0 errors. Untested.

**Result (Test 32).** Both patches were in the served script (checked by extracting it again), and the tile still opened nothing: VISE reported 14 opens, and the game registered no screen. If the script had got `LaunchFocusedApp` at all, it would now have gone past every check read so far, so the press most likely never reaches the script: VISE takes presses on its own tiles (it reports them through `app_poll`, and its guide says native apps "cannot be opened" from it). VISE's strings include `[io] %s: AppFocused %d`, so it watches the launcher's events. Not proven: the start of the handler (0x1d70d1 to 0x1d71ae) has other early returns that weren't followed.

Useful find: in the handler, an event that is not `LaunchFocusedApp` is read as "open the app whose id is this event's name hash" (0x1d7226). So a CELLPHONE script event named by an app id opens that app. If the mod could send one (named 302610546, the picture app) when VISE reports our press, every custom tile could open the host screen without VISE's tile doing it. What's needed: the game's function that sends a UI script event, called on the game's own thread (the lesson of Tests 22–29).

## Test 33: catch the event sender in the act

The executable has no names for the UI op types, and reading the event system statically was slow (`N_a1607a446d5b2865`, the script's "listen on a channel" native, takes the UI lock and calls `0x141dd7e70` with the channel hash, a hashed lookup of channel objects). The home screen file (`phone/app_homescreen/screens/homescreen_main`) shows how a press becomes an event: a `uiScreenHotkeyBehavior` "select" on `rage__fwuiInputMessageAccept` with `ScriptEventOp { EventChannel CELLPHONE, HashParameter LaunchFocusedApp }`. Other ops there send `LaunchSuggestionsView`, `TEMP_EXIT_SCREEN` and `SELECT_WIDGET` the same way.

`src/evtrace.rs` (on while `TILE_TEST` is): the first time the home screen is up, it scans committed read-write memory for the word 0xE15DE0A1 with 0xC44A10D7 within 32 bytes (the loaded op), logs each candidate with 64 bytes around it, and puts hardware read/write watches (DR0-DR3, 4 bytes) on up to four of them in every thread, for 3 minutes. Its exception handler notes each hit (thread, RIP, rcx/rdx/r8/r9/rax, the game's return addresses on the stack) and continues; a reporter logs them. Pressing Select on a stock tile should trip the watch inside the code that runs the op, which leads to the sender.

**Result (Test 33).** The search took 109 s (too slow: the next build only searches private memory and logs progress) and found one op at 0x130c1e680: `[class pointer 0x7fff1bc20af0, CELLPHONE, LaunchFocusedApp]`, with the next op (`CELLPHONE`, 0x42AB4B87) right after it. Opening each stock app tripped the watch once (14 hits), always at **game+0x22f8f5e**, on worker threads. That function (start 0x1422f8eb0, the op in `rsi`, channel at op+8, hash at op+0x10) builds a 24-byte event on the stack and sends it:

- `0x141b96570(ev, x)`: ev+0 = x (an input kind hash from `0x142a52a70`), clears +4..+0x14
- `0x144035020(ev, x)`: ev+4 = x
- `0x1411cf120(ev, hash)`: **ev+8 = the op's hash** (what the phone script reads: `sfld.i32 02 08`)
- `0x144035030(ev, x)`: ev+0x10 = x
- **`0x141b96760(dispatcher, channel, &ev)`**, the dispatcher being the global at game+0x74FC240 (loaded by `mov rdi, [rip+0x5203345]` at 0x1422f8ef4).

The sender reads the game's TLS (it checks a field at +0x1478), takes the dispatcher's lock (`dispatcher+8`, the same lock routine as the UI lock), then either calls the channel's listeners or queues the event. It runs on ordinary worker threads, so any game thread with the game's TLS can send.

## Test 34: our tile sends "open the picture app"

When VISE reports a press on the Co-op tile, the mod queues `CELLPHONE` with hash 302610546 (the picture app's id; event `{0, 0, 302610546, 0, 0, 0}`). `uibind`'s `GET_GAME_TIMER` watcher sends it on the next script thread that has the game's allocator, after checking the sender's first bytes and the dispatcher load. The phone script takes a hash that isn't `LaunchFocusedApp` as "open this app" (0x1d7226), and the ownership patch lets the hidden picture app through. The Test 33 watch is off (`EVENT_WATCH`).

**Result (Test 34).** Seven presses, seven events sent on the script thread (`phone event sent ... 7 in all`), no crash, nothing opened.

**Result (Test 35).** The tile sent Weather's id (1578688043) instead: Weather didn't open either (its own tile still did). So the phone script doesn't act on our event at all, whatever the app: the difference is in how we send, not in the picture app.

## Test 36: the game's event and ours side by side

An execute watch (DR0, RW 00, LEN 00, resumed with the RF flag) on the sender's first instruction, game+0x1b96760, in every thread for 3 minutes, from the first time the home screen is up (`SENDER_WATCH`). For each `CELLPHONE` send (edx) it notes the thread, the dispatcher (rcx), the event's 24 bytes (r8), the thread's game TLS field at +0x1478 (the sender takes a different path without it), and the game's return addresses. Opening a stock app and then pressing the Co-op tile logs the game's event and ours one after the other.

**Result (Test 36).** Thirteen `CELLPHONE` sends logged, all to dispatcher 0x7ffefc97bc28:

- Focus moves send `[0x984750E7, slot, app id, 0xC5A04DC4, 0, 0xC5A04DC4]`, from `game+0x233a7c4`. Our tile's focus was one of them: `[0x984750E7, 14, 0x4C415001, ...]`. So the script's focused app (`this+0xb8`) is VISE's id.
- Select sends `[0xB841988C, 0, LaunchFocusedApp, 0, 0, 0]` from `game+0x22f8f95`. **One came right after our tile got focus** (event 10): VISE doesn't swallow the press. The script got `LaunchFocusedApp` with our id focused and still opened nothing, so something past the checks read so far turns VISE's id down (Tests 31-32's patches weren't enough).
- Ours: `[0, 0, 1578688043, 0, 0, 0]` from the script thread, with game TLS +0x1478 = 0x13258e8c0. Every game Select send had +0x1478 = 0 (the sender's queue path); focus sends had both.

## Test 37: our event sent like a press

Word 0 is now 0xB841988C, and the script thread's TLS +0x1478 is cleared for the call (put back right after), so the sender queues it as it does a press. Still Weather's id, to see whether the phone acts on it.

**Result (Test 37).** Pressing the Co-op tile opened **Weather**. Our event works once it is sent like a press: word 0 = 0xB841988C and game TLS +0x1478 cleared for the call, so the sender queues it.

## Test 38: the picture app

The same send with the picture app's id (302610546), the event watch off. The script patches from Tests 31-32 (unknown-app jump to the picture case, ownership `ret` → nop) stay in the `gta6coop-phone` mod.

**Result (Test 38).** Pressing the Co-op tile opened the picture app with our picture: **Co-op is its own app on the phone**, through the phone's own app screen, with Weather untouched. The route for any custom tile: VISE reports the press (`app_poll`), the mod sends `CELLPHONE` with the picture app's id like a press (`uibind::send_phone_event`), and the patched phone script opens `app_texture_display_only`, which shows the VISE picture named by its fixed TiledTextureId.
