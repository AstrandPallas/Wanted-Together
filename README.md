<p align="center">
  <img src="docs/icon.png" width="200" alt="gta6coop icon: two players and a controller">
</p>

<h1 align="center">gta6coop</h1>

<p align="center"><b>Play GTA VI's story with a friend: two-player co-op for the Larp and VODKA PC runners.</b></p>

**gta6coop is a mod that lets two friends play the GTA VI story together.** One of you plays **Jason**, the other plays **Lucia**, and each of you sees the other in your own game: walking, driving, shooting, riding in the same car, and reviving each other when one goes down. You both install the mod, one of you hosts, the other joins by IP address, and you're together. It's an unofficial, fan-made mod and still early: missions aren't shared yet, so each game runs its own story while the host's world, save and clock are copied to the guest.

## Quick start

1. **Download** the latest `gta6coop-vX.Y.Z.zip` from the [Releases](https://github.com/TalonEye/gta6coop/releases/latest) page. Both players need the same version.
2. **Install** it: on VODKA, put `gta6coop.asi` beside ViceHook (see [Install on VODKA](#install-on-vodka)); on Larp, rename it to `gta6coop.dll` and put it in the runner's mods folder (see [Install on larp](#install-on-larp)). The zip's `INSTALL.txt` has the same steps.
3. **Load your story save**, open the co-op menu (**F1** on VODKA, **F7** on Larp, or the **Co-op** app on the phone with VISE), and pick **Host a session**. On the same network, the menu then shows the address your friend types (**Same network: join**); over the internet it's your public IP, with UDP 30140 forwarded on your router. Your friend picks **Join an address...** and types it. If nothing answers, the notice says what to check. No port forwarding? Use **No port forwarding (both at once)** in the menu instead (see [Play](#play)).

## About

Two players, two story saves, one world each. This is Tier 1 of the plan in [FEASIBILITY.md](FEASIBILITY.md): each game runs its own story, and the host is the authority over the guest's street, save, story and date.

A standalone native mod: no SixM server and no SixM DLLs needed. It is built from SixM's code (see [ATTRIBUTION.md](ATTRIBUTION.md)) and is GPL-3.0-or-later like SixM.

## What works now

**The core co-op is on by default:** hosting and joining, the partner's stand-in on foot and in cars, weapons, riding together, health, revive, shared wanted level, the map blip and corner panel, going to or bringing your partner, the host's time and weather, and reconnects. [TESTING.md](TESTING.md) checks it in 15 minutes.

**Everything else is under Co-op menu > Experimental, and starts off:** the host's street on the guest, explosions, objects and pickups, the story companion, the host's save, and notices when a script starts in only one game. Turn each on in both games. The choice is kept between games, in `extras.txt` in the mod's data folder. The street copies make the guest's game stutter on VODKA: each copy holds the game for about 0.4 s while it's made.

- **Host or join** over UDP: one player hosts, the other joins by address. An optional session code keeps strangers out. A third player is refused.
- **Roles.** Your role follows the character your save plays (Jason or Lucia), or you can choose it. If you both play the same one, the mod warns you.
- **Your partner in your world:** a stand-in of their character that walks, runs and sprints as they do, jumps and climbs when they do, and snaps to them when it falls too far behind.
- **Weapons:** the stand-in holds their weapon, raises it where they aim, and fires when they fire, with muzzle flash, tracer and sound. Those shots never hurt anyone in your game; their own game decides what they hit.
- **Health and death:** your partner's health shows in the corner panel, the stand-in dies when they die, and it comes back when they respawn.
- **Vehicles:** while your partner drives, a copy of their car follows theirs with the stand-in in their seat, with their doors, engine, body damage and siren. Both the car and the stand-in are played a moment ahead along their speed, by how old their latest state really is (time since it arrived plus half the round trip), so at speed the copy glides beside them instead of trailing and jumping. It's only put back in place when it's further off than 10 m or 0.6 s of their travel, whichever is more.
- **Riding together:** walk up to the copy of their car and press **H** to get in beside them. If they get into the passenger seat of your car, their stand-in sits there in yours.
- **Where they are:** a blue blip with their name on your map, a second blip on any waypoint they set, their name and distance over their head (VODKA only), and a corner panel with name, distance, direction, health and stars.
- **Shared trouble** (the host's rules; see [Playing together](#playing-together)):
  - **Revive:** at 1 health, or when a hit would kill you, you go down instead of dying, and your partner has 45 s to revive you.
  - **Shared wanted level:** when one of you has the police on them, so does the other.
  - **Friendly fire:** optional.
  - **Shared money:** optional; it splits what you earn.
- **Cutscenes:** the stand-in hides while either of you is in a cutscene or a fade.
- **Time and weather:** the guest follows the host's clock, date and weather (this can be turned off). They go back to normal when the session ends.
- **The host's world on the guest (Experimental, off by default):** the host is in charge. Within about 250 m of the host, the guest's own street people and traffic are switched off: no new ones are made, and the ones already there are hidden (never deleted, and shown again when the guest leaves). The guest then sees copies of the host's peds and cars, where the host's game has them, doing what they do there. When the guest hurts one, the hit goes to the host's real one, and the host decides whether it lives. Past about 320 m the guest gets its own street back. On VODKA the copies are made more slowly (each one holds the game a few frames there), and while the guest drives fast only nearby vehicles are copied. `mod coop crowd on|off|status`.
- **The host's explosions on the guest (Experimental, off by default):** when something blows up near either player in the host's game, the guest sees and hears the same explosion in the same place. It does no damage there: the host's game decides who it hurt. There is no native that lists explosions, so the host asks "is one going off here?" in ever smaller circles until it has the spot, then tries the explosion types to name it. `mod coop objects booms on|off`.
- **The host's objects and pickups on the guest (experimental, off by default):** both games have the same map, so only what differs is sent: objects the host moved or broke, and pickups. The guest finds its own matching one, moves it where the host's is, and hides it when the host's broke or was taken (it shows it again when you leave the host's street or the session ends; nothing of the guest's is deleted). A pickup the guest takes is reported, and the host hides its own so it can't be taken twice. `mod coop objects on|off|status`, or the Co-op menu. `mod coop objects spawn on` also makes a copy where the guest has none of its own (more untried natives: save first). It's off by default because the natives that list nearby objects have never been tried in this build and their arguments are a guess.
- **Swimming and fights:** when your partner swims, the stand-in is kept with them in the water, and when they dive it's held at their depth (a walking order can't take it under). When they fight hand to hand, the log says so; the stand-in doesn't swing yet.
- **The host's save:** the guest can take the host's newest story save and load it, so both play from the host's progress. The guest's own saves are backed up first, in VODKA's own backup format (`saves-backup-v1-…`), and `mod coop save undo` puts them back. It's off until you turn it on: `mod coop save follow on` fetches the save whenever the host saves, and `mod coop save get` fetches it once. Loading only happens from the menu or `mod coop save load`, because unsaved progress is lost. The first ask says that you'll then play the host's character, the same one as the host (the game can't switch you back yet), and a second ask within 15 s loads it. It finds the saves itself on VODKA (`LARP_DATA_DIR`, a `data` folder beside `vodka.exe`, or `%LOCALAPPDATA%\larp\data`) and on Larp (`Larp\data`); `mod coop save dir <path>` sets the folder by hand.
- **The host's story:** both games list the scripts they run. When the host starts something the guest isn't running (usually a mission), the log says so, and so does the screen with Experimental > **Notices when a script starts in one game** (`mod coop follow notices on`); the host's story missions get their own notice either way (see the mission channel below). `mod coop follow status|list`. On Larp, `mod coop follow strict on` also stops the guest's game from starting scripts the host isn't running. It's experimental, and not available on VODKA (ViceHook can't refuse a script start). On VODKA the guest can instead have its own mission scripts ended after they start: `follow_strict_vodka` (off by default, see [Experimental probes](#experimental-probes-save-first)).
- **Which scripts are missions:** the mod learns which of the game's scripts are missions as you play, and keeps the list in `missions.txt` in the mod's data folder. A script is **ambient** when it has been running from the start of at least 2 game runs and never started next to a cutscene or fade. It's a **mission** when it started during a run, within 20 s of a cutscene or fade. A judgment you make by hand always wins, and gives the script a name. `mod coop missions [status|now|list|tag <hex> mission|ambient|unknown [name]|name <hex> [name]]` shows the list and sets it by hand. `now` puts the mission running now first (`MISSION NOW: ...`), then the unknown scripts, which are the ones worth naming. `name` names a script without judging it (no name clears it). The notices about the host starting a script now name a mission (`started a mission (<name>)`) and stay quiet for ambient ones.
- **Taking over the story's partner (experimental):** on the host, the mod finds the story's own AI ped of the guest's character (Lucia, for a Jason host). Its mode is `mod coop companion [status|off|watch|drive|probe]`, or Co-op menu > **Story companion (experimental)**. **off** is the default. **watch** finds the ped and logs what it can, and steers nothing. **drive**: the guest walks up to within 4 m to take the ped over, and the stand-in hides meanwhile. The guest lets go when they get into a vehicle, a cutscene or fade starts, they go down or start swimming, the ped dies or vanishes, or the mission keeps putting it back. Each take-over and let-go marks the moment in both logs. It doesn't do cars or shots yet. `probe` calls IDA-only `PERSCHAR` natives and may crash the game: save first. The `companion_perschar` setting does the same lookup by itself (off by default, see [Experimental probes](#experimental-probes-save-first)). The session summary gives its counts: peds found, take-overs, why it let go (each reason with its count) and the furthest the ped strayed from the guest.
- **The host's missions on the guest:** when the host's game starts a script the mission list calls a mission, the guest gets a notice, "*host* started a mission: *name*" (the list's name, or the script's hash in hex). A guest who joins in the middle of one is told at once. When it stops, the host guesses how it went and the guest sees **Mission passed**, **Mission failed** or **Mission ended**. There's no native that says, so: the same mission starting again within 30 s (a retry), or the host dead from 10 s before the end on, is a failure; the game saving within 30 s after (its autosave) is a pass; a cutscene or fade within 8 s after is a pass too, once 30 s have gone by without a retry (a failure's retry comes with a fade as well); anything else is "ended". The log says why each time. The host's mission people and cars among the copies on the guest's street get a blip on the guest's map: the host sends, once a second, which of them have a blip on its own map. The blips go when the mission ends, the street copies go, or the session ends. `mod coop mission status|blips on|off`, or Co-op menu > **Blips on the host's mission people and cars**.
- **Go to partner:** teleports you to two metres behind them.
- **Reconnects:** a guest whose game restarted can join again straight away. If the link drops, the guest keeps trying for 2 minutes, and your partner's stand-in waits frozen where it was until they're back. The same happens when they go quiet without the link dropping, as on a loading screen (their game sends nothing then on VODKA): after 15 s the stand-in waits where it is instead of being deleted and made again, and the guest's copies of the host's street wait too. On VODKA the link allows 2 minutes of silence, since a story load can take over a minute.
- **No port forwarding (hole punching):** both players type each other's public IP and start at the same time. It works with most home routers, not all.
- **Bring your partner to you:** ask, and they press **H** to come (they can refuse). After a cutscene, the guest is offered a jump to the host if they're more than 100 m away.
- **Watch while down:** while you're down or dead, the camera follows your partner until you're back up.
- **Pings and quick lines:** press **J** to mark the spot you're looking at on your partner's map and screen. Send short lines ("Wait for me", "Need help!") from the menu.
- **Sharing:** give your partner 25 health (taken from yours), ammo for the weapon in your hand, or the weapon itself, when you stand within 5 m.
- **Driver swap:** a passenger can ask to take the wheel. Getting out and sliding over is also handled without asking.
- **What your partner is doing:** the corner panel says when they're paused, loading or in a cutscene.
- **Character switches:** if the story switches you both to the same character, the mod offers to switch you to the other one (experimental).
- **Version check:** a host refuses a different protocol and names both versions. A different build with the same protocol gets a warning.
- **Sending a log:** if your last game crashed, the mod says so when your partner joins. `mod coop log send` (or the co-op menu, Send a log to my partner) sends that log, with the game's crash report at its top, to your partner, whose game keeps it in its `logs` folder as `partner-<name>-<file>`. `mod coop log send current` sends this game's log. Nothing is sent unless you ask.
- **Session summary:** when a session ends, the log gets a short report: length, link quality, downs, revives, rides and each feature's counts.
- **The menu on the phone** (VODKA with [VISE](https://github.com/letilav0/VISE)): a **Co-op** app on the game's own phone opens the co-op menu on the phone's screen. See [The Co-op app on the phone](#the-co-op-app-on-the-phone).

## Not yet

- Shared missions: the guest sees the host's mission peds and cars with their blips, hears when the host's missions start and end (with a guess at passed or failed), and gets the host's save, but its game doesn't run the host's mission script. There are no objectives or mission text on the guest yet, the pass or fail is a guess, and the blips are the guest's own default ones (this build has no native to read a blip's sprite). Doors and fires aren't copied yet (explosions, pickups and objects are: see What works now).
- Explosions go one way only: the host's show on the guest, the guest's don't show on the host. Two at once within 8 m count as one, and the guest's copy does no damage.
- Melee: the stand-in doesn't throw punches when your partner fights (the log notes it). The catalogue's melee tasks need a target and arguments nobody has tried.
- A pickup the guest takes as a copy (with `objects spawn on`) gives the guest nothing: only its own game's pickups do.
- **Not possible in this game build:**
  - Car colours, headlights, the horn and armour: this game has no natives for them that the mod can use. The "give armour" button says so.
  - Knowing for sure whether you're in a mission: there's no mission-flag native. The mission list (see [What works now](#what-works-now)) guesses from when scripts start, and you can tag them by hand, but the mod's own mission start and end notices, which wait for that native, never show.
  - Setting *your* GPS route to your partner's waypoint: there's no native to set a waypoint. You get a blip on it instead.

### Not yet tried in the game

All of this builds and passes its tests. These features use natives nobody has confirmed in this game build, so expect surprises:

- the siren copy (`IS_VEHICLE_SIREN_ON` / `SET_VEHICLE_SIREN`);
- the police being told about you (`REPORT_POLICE_SPOTTED_PLAYER`), and how many stars that gives;
- reading and setting money (`GET_PED_MONEY` / `SET_PED_MONEY`). If taking half off doesn't work, the mod turns sharing off for the session and says so;
- catching a death. Going down happens at 1 health, but one hit usually takes you straight past that. Then the mod brings you back where you fell (`NETWORK_RESURRECT_LOCAL_PLAYER`) and puts you down. That native works in free roam, but whether the game's own "wasted" screen or a mission failure still happens hasn't been tried. The log says each time (`a hit killed you: bringing you back`);
- names over heads on screen, and blip labels;
- the spectator camera (`CREATE_CAMERA`, `ATTACH_CAM_TO_ENTITY`, `RENDER_SCRIPT_CAMS` and others). If anything fails, spectating turns itself off for the game run. If your view is ever stuck, **Reset my player** switches the camera off;
- ammo and weapon gifts (`GET_PED_AMMO_BY_TYPE`, `SET_PED_AMMO_BY_TYPE`, the weapon descriptor's ammo count);
- the character switch (`SET_PLAYER_MODEL`): its arguments are a guess, so save first;
- the pause and loading checks (`GET_IS_LOADING_SCREEN_ACTIVE`, `IS_SCREEN_FADED_OUT`, `IS_PLAYER_SWITCH_IN_PROGRESS`);
- the driver swap's seat moves and `SET_VEHICLE_EXCLUSIVE_DRIVER` being cleared;
- hole punching across real routers;
- the host's world on the guest (`crowd/`): `GET_PED_NEARBY_VEHICLES` (whose result is read in either of two possible forms; anything odd switches it off), `GET_ENTITY_POPULATION_TYPE`, `IS_ENTITY_A_MISSION_ENTITY`, `IS_PED_A_PLAYER`, `SET_CREATE_RANDOM_COPS`, `SET_RANDOM_TRAINS`, `SET_RANDOM_BOATS`, and the door locks;
- the host's save (`savesync.rs`): whether `_REQUEST_STORY_RESUME` picks up a save written while the game runs, and whether it loads the host's one and not a newer save of the guest's. If not, quit to the main menu and use Load Game, or restart the game;
- the guest's own street being held off: the `*_DENSITY_MULTIPLIER_THIS_FRAME` natives, and hiding people and cars with `SET_ENTITY_VISIBLE`, `SET_ENTITY_COLLISION` and `FREEZE_ENTITY_POSITION`;
- the date (`GET_CLOCK_DAY_OF_MONTH`, `GET_CLOCK_MONTH`, `GET_CLOCK_YEAR`, `SET_CLOCK_DATE`) and the script list (`SCRIPT_THREAD_ITERATOR_*`, `_GET_HASH_OF_THREAD`). Each turns itself off if the game gives nonsense;
- the Co-op app on the phone (`phone.rs`): the tile and its icon, the menu landing on the phone's screen (VISE's screen position is for 16:9; on a wider window the mod guesses the 16:9 middle, and Settings > Phone app screen position fixes it by hand), and whether the game's phone still moves behind the menu while it's open;
- the mission list's guesses (`missions.rs`): whether cutscene and fade timing picks out the missions in this game;
- the host's explosions (`objects.rs`): `IS_EXPLOSION_IN_SPHERE` (with type -1 for any, and each type in turn to name one) and `ADD_EXPLOSION` with no damage. If the first can't be called or says yes at every look for 15 s, or the second can't be called, explosions turn themselves off for the game run;
- the host's objects and pickups (`objects.rs`, off by default): the item set natives (`CREATE_ITEMSET`, `_GET_ENTITIES_NEAR_POINT`, `GET_ITEMSET_SIZE`, `GET_INDEXED_ITEM_IN_ITEMSET`, `DESTROY_ITEMSET`; the arguments are a guess), `IS_ENTITY_AN_OBJECT`, `DOES_PICKUP_OBJECT_EXIST`, `HAS_OBJECT_BEEN_BROKEN`, `BLOCK_PICKUP_FROM_PLAYER_COLLECTION`, `GET_CLOSEST_OBJECT_OF_TYPE`, and with `objects spawn on`, `CREATE_OBJECT` and `DELETE_OBJECT`. Anything odd (a call that fails, a list with no objects in it 30 times in a row, the wrong models found) turns objects off for the game run;
- swimming and fights (`moves.rs`): `IS_PED_SWIMMING_UNDER_WATER` and `IS_PED_IN_MELEE_COMBAT`. Each turns itself off if it can't be called or talks nonsense (diving on dry land for 5 s, a fight for 5 minutes on end);
- the companion take-over (`companion.rs`): whether the ped is found by its model near the host (`GET_PED_NEARBY_PEDS`), whether the mission's own tasks fight the go-to orders (the log's `drift` lines show how far it strays from the guest), and the PERSCHAR probe natives `_GET_PERSCHAR_INDEX_FROM_PED_INDEX` and `_IS_PERSISTENT_CHARACTER_VALID`;
- the companion's PERSCHAR lookup (`companion_perschar`, **save first**: IDA-only natives whose arguments are guesses): `_GET_PERSCHAR_INDEX_FROM_PED_INDEX` (the index is taken as a 16-byte handle), `_IS_PERSISTENT_CHARACTER_VALID`, `_GET_PERSCHAR_PED_INDEX`, `_GET_PERSCHAR_MODEL_NAME` (given the index's low 32 bits as an int; its answer is logged raw and never read as text) and `_IS_PERSISTENT_CHARACTER_DEAD`;
- ending the guest's own mission scripts on VODKA (`follow_strict_vodka`): `_REQUEST_THREAD_EXIT`, and `TERMINATE_THREAD` (**save first**: it ends a script without letting it clean up). The thread ids come from `SCRIPT_THREAD_ITERATOR_*` and `_GET_HASH_OF_THREAD`;
- the mission channel (`mission_sync.rs`): reading the host's blips on its mission entities (`GET_BLIP_FROM_ENTITY`, `DOES_BLIP_EXIST`; if the answers make no sense, the host sends every mission entity while a mission runs instead), the guest's blips on the copies (`BLIP_ADD_FOR_ENTITY`, whose arguments are a guess: after 3 failures it uses a map marker that follows the copy instead) and `SET_BLIP_SPRITE`, and whether the passed/failed guess matches what happened.

The log notes each of these as it happens. Please send it after trying them.

## Build

You need Windows, [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```powershell
cargo build --release -p gta6coop
```

The mod is `target\release\gta6coop.dll`. For VODKA and other larp forks that run plugins through ViceHook, copy it to `gta6coop.asi`: it's the same file, and the name decides how it starts.

```powershell
Copy-Item target\release\gta6coop.dll target\release\gta6coop.asi
```

Beside it, `gta6coop.pdb` holds the line tables that let a crash report in the log name the file and line.

## Install on VODKA

VODKA loads larp's mod DLLs but doesn't give them larp's mod table, so the mod runs there as a [ViceHook](https://github.com/ACDevkit/vicehook) plugin. Both players do this:

1. Close the game.
2. Install ViceHook if you don't have it yet. The simplest way is Kerosene's `install.bat` (the `-larp` zip), which supports VODKA. By hand, put ViceHook's loader `xinput1_4.dll` beside `vodka.exe` (not in a `bin` folder) and `ViceHook.dll` in the `mods` folder beside `vodka.exe`.
3. Copy `gta6coop.asi` into that same `mods` folder, beside `ViceHook.dll`. Add `gta6coop.pdb` too if you want readable crash reports. Don't copy the source folder or `gta6coop.dll` there.
4. Start the game with **Play** in the VODKA launcher and load your story save.

You end up with:

```
VODKA\xinput1_4.dll
VODKA\mods\ViceHook.dll
VODKA\mods\gta6coop.asi
VODKA\mods\gta6coop\        (made by the mod: settings.txt and logs\)
```

Under ViceHook:

- **F1** opens the menu (VODKA uses F5 to F10 itself, and Kerosene uses F2 to F4, F11 and F12). **Home** marks a moment. Change them with `menu_key` and `mark_key` in `mods\gta6coop\settings.txt`, for example `menu_key=F1` or `mark_key=End`.
- There's no console, so everything is in the menu. **Join an address...**, **Your name** and **Session code** open a field to type into: Enter to accept, Esc to cancel.
- **Type a command...** in the menu takes any command from the table below, without the `mod coop` (for example `probe clothes`). Its answer shows as a notice and in the log, and the field offers your last command again next time.
- The link is read once a frame. A loading screen pauses it, so a partner is only dropped after 60 s of silence (12 s under larp).
- Insert (ViceHook's hot reload) ends the session. The stand-in stays in the world until the game clears it, because natives can't be called while a plugin unloads.
- `ViceHook.log` in `mods` records whether `gta6coop.asi` loaded. The mod's own log is in `mods\gta6coop\logs`.

### The Co-op app on the phone

With [VISE](https://github.com/letilav0/VISE) installed (the VI Script Extender, which [FruitBowl](https://github.com/lethaltoast/FruitBowl) also uses), the co-op menu is an app on the game's phone:

1. Take out the phone. The home screen has a **Co-op** tile: two neon players and a pad (`mods/gta6coop/assets/phone_icon.png`).
2. Open it. The co-op menu fills the phone's screen, with your session in the bar along its top. Up and Down move, Left and Right change a value, Enter acts, as in the F1 menu.
3. **Backspace** at the top of the menu goes back to the phone's home screen. Putting the phone away closes the app.

While the app is up, only the app answers: the phone behind it and the player don't move. Each frame the mod switches off the phone's own controls (`INPUT_PHONE`, `INPUT_CELLPHONE_*`) and the play controls (`DISABLE_CONTROL_ACTION`, as VISE's own menus do), for the keyboard and every controller. The app takes its keys straight from ViceHook, so it still hears them.

**Controller:** the d-pad or left stick moves and changes a value, **A** chooses, **B** goes back. The app reads the controller two ways: from ViceHook (Xbox/XInput pads and the SDL pads it sees), and from the game's own menu controls (`GAME_MENU_*`, `SCRIPT_PAD_*`, `FRONTEND_*`, as VISE's menus read them), so any controller the game itself works with works in the app, PlayStation pads and Steam Input included. Only the phone's own back (`GAME_MENU_CANCEL`, `FRONTEND_CANCEL`) is switched off while the app is up, so B goes back in the app and doesn't put the phone away; the app reads B through `SCRIPT_RRIGHT` instead. The log says which one was heard ("controller: …"). The keys along the bottom of the app follow whichever you used last. Typing a name or an address needs the keyboard. The first time the phone would have seen one of its controls while the app is up, the log names it ("held from the phone while the Co-op app is up").

**F1** still opens the menu on the left side of the screen, for when the phone can't be used (a mission or a cutscene can take it away) or VISE isn't installed. Settings > **Co-op app on the phone (VISE)** turns the tile off and on (`phone_app=false` in `settings.txt`).

VISE knows where the phone's screen is on a 16:9 window. On a wider one (21:9, 32:9) the mod puts it in the 16:9 middle of the window. If the menu still isn't on the phone's screen, open the app and go to Settings > **Phone app screen position**: Left/Right on **Left edge**, **Top edge**, **Width** and **Height** move the menu at once, so you can line it up by eye. **Back to automatic** undoes it. It's kept as `phone_screen=x,y,w,h` (fractions of the window) in `settings.txt`.

To install VISE on VODKA:

1. Close the game and the launcher.
2. Download `VISE-Runner-Bundle-*-windows-x64.zip` from [VISE's releases](https://github.com/letilav0/VISE/releases/latest), extract it, and run `Install-VISE.cmd /install "<VODKA folder>" --no-trainer` (leave out `--no-trainer` for VISE's own trainer menu on Insert). It puts `xinput1_4.dll`, `vise_core.dll`, its own `ViceHook.dll`, `vise.ini`, `plugins\` and `scripts\` beside `vodka.exe`.
3. Move the old `mods\ViceHook.dll` out of `mods` (for example to `mods_disabled_external\`), so only VISE's ViceHook loads.
4. Move `gta6coop.asi` and `gta6coop.pdb` from `mods` into `plugins`. The mod's settings and logs then live in `VODKA\gta6coop\` (beside VISE's `ViceHook.dll`): copy `mods\gta6coop\settings.txt` there to keep your settings.

`tools\test.ps1 -Install` sees `vise_core.dll` and installs into `plugins` by itself. The mod finds `vise_core.dll` in the game by itself. Its log says what it found (lines from `phone`), and why there's no tile when there isn't one. VISE's own log is `vise.log` beside `vodka.exe`.

The app is drawn as a phone screen: round corners on the glass, a status bar, a header with the icon and the page's name, full-width rows with the choice in pink and values in cyan, messages as a toast and the keys along the bottom. It needs VISE's ViceHook (its fonts, shapes and pictures); an older ViceHook gets the plain menu panel on the phone instead. `tools\preview_phone_app.py` draws a Settings page as the app lays it out, without the game (see the file for the two commands).

How it works: VISE gives native plugins the same game-UI table its Luau scripts use (`vise_core_get_gameui_api`). The mod adds the tile with `phone_app_add`, hands it the icon's pixels (`picture_rgba`, from `assets/phone_icon.rgba`, which is `phone_icon.png` unpacked), and learns of a tap from `phone_app_poll`. The game's phone has no screen for a mod's own app, so the menu is drawn over the phone's screen (`phone_screen_rect`), the way VISE's `phone_app.luau` and FruitBowl's apps do, and the phone is marked as taken (`phone_overlay_set`) while it's there. That only works under ViceHook: on larp, F7 opens the menu as before.

## Install on larp

1. Close the game.
2. Copy `gta6coop.dll` (and, for readable crash reports, `gta6coop.pdb`) into the folder your Larp runner loads mod DLLs from. That's where `sixm.dll` goes if you use SixM: SixM's guide calls it the runner's mods folder, typically `bin\mods`.
3. Start Larp with mods enabled and load your story save. While the game runs, you can copy a new build over the old one and Larp swaps it within a second or so.

Both players need the same build: host and guest refuse each other across protocol versions.

**Don't join a SixM server at the same time.** Both mods would draw a stand-in for the same person.

## Play

In the game, press **F7** for the menu (**F1** on VODKA, or the **Co-op** app on the phone with VISE), or use the F9 console (larp only):

| Command | What it does |
|---|---|
| `mod coop` | Shows the session, your role and your partner. |
| `mod coop host [port] [code]` | Hosts on UDP `port` (default 30140), letting in only a guest with `code`. |
| `mod coop join <address[:port]> [code]` | Joins a host by IP or name. The menu remembers the last address. |
| `mod coop punch host <friend's IP>` | Hosts without port forwarding. Your friend uses `punch join` with your IP at the same time. |
| `mod coop punch join <host's IP>` | Joins without port forwarding. |
| `mod coop bring` / `accept` / `decline` | Asks your partner to come to you; answers their ask. |
| `mod coop catchup` | Takes the jump to the host while it's offered. |
| `mod coop ping` | Pings the spot you look at (same as **J**). |
| `mod coop say <n or words>` | Sends a quick line, e.g. `say 3` or `say need`. |
| `mod coop give health\|armour [n]`, `give ammo`, `give weapon` | Gives your partner something; you must be within 5 m. |
| `mod coop wheel` | As a passenger in their car, asks to take the wheel. |
| `mod coop switch` | Switches you to the other character (experimental). |
| `mod coop missions [status\|now\|list\|tag <hex> mission\|ambient\|unknown [name]\|name <hex> [name]]` | Which scripts are missions: the status, what runs now (the mission first), the list, tagging one by hand, or naming one. |
| `mod coop mission [status\|blips on\|off]` | The host's missions on the guest: what runs, the counts, and the blips on the host's mission people and cars. |
| `mod coop crowd on\|off\|status`, `mod coop objects [booms] on\|off`, `mod coop follow notices on\|off` | The experimental switches (also in the menu under **Experimental**), kept between games. |
| `mod coop companion [status\|off\|watch\|drive\|probe]` | The story companion experiment (see What works now): its mode, or probing the story's ped. |
| `mod coop probe auto\|stop\|traffic\|generators\|clothes\|native ...` | Try natives the game's code only hints at (see Experimental probes). Save first. |
| `mod coop spectate on\|off` | Watching your partner while down, for this game run. |
| `mod coop set <setting> <value>` | Changes a setting and saves it: `port`, `down_health`, `bleed_out`, `spectate`, `catch_up`, `companion_perschar`, `follow_strict_vodka`, `menu_key`, `mark_key`, `interact_key`, `ping_key`. All of them are in the menu under **Settings** too. |
| `mod coop leave` | Ends the session. |
| `mod coop role jason\|lucia\|auto` | Who you play. `auto` follows your save's character. |
| `mod coop name <name>` | Your name as your partner sees it. |
| `mod coop code <code>\|none` | The session code for the next session. |
| `mod coop sync on\|off` | As a guest, whether you follow the host's time and weather. |
| `mod coop rule ff\|wanted\|revive\|money on\|off` | The rules you host with: friendly fire, shared wanted level, revive, shared money. |
| `mod coop hud on\|off` | Your partner's blip, name tag and corner panel. |
| `mod coop reset` | **Reset my player**: unfreezes you, makes you hurtable again and fills your health. Use it if you're ever stuck kneeling, frozen or unkillable, for example after a hot reload (Insert) while you were down. |
| `mod coop selftest` | **Run the native self-test** (see [Before your first test](#before-your-first-test)). |
| `mod coop fieldtest` | The host starts the automatic two-player test (see [The field test](#the-field-test-with-a-real-partner)). `fieldtest stop` stops it, and `fieldtest learn car\|police` saves the car you sit in for it. |
| `mod coop tp` | Takes you to your partner. |
| `mod coop mark [note]` | Marks this moment in both players' logs (same as **F8**). |
| `mod coop dump` | Writes everything the mod knows right now into the log. |
| `mod coop log` | Shows where the log is, its level and its error and warning counts. |
| `mod coop log level <error\|warn\|info\|debug\|trace>` | How much goes in the log (default `debug`). |
| `mod coop log tail [lines]` | Shows the last lines of the log in the console. |
| `mod coop log new` | Starts a fresh log file. |

**Over the internet:** the easiest way is **No port forwarding** in the menu (`punch host` / `punch join`). Each player types the other's public IP (find it by searching "what is my IP"), and both start within a few seconds of each other. If that doesn't connect, the host forwards UDP 30140 (or the port they chose) on their router to their PC and allows it in the Windows firewall, and the guest joins normally. A VPN like Tailscale or ZeroTier also works. On the same network, use the host's local IP.

**Download instead of building:** every version is on the repo's **Releases** page as a zip with `gta6coop.asi`, `coop-bot.exe` and an `INSTALL.txt`. Both players need the same version. Every other push also builds a zip, under the Actions tab, the latest run, Artifacts.

## Making a release

Each version gets its own GitHub release. The version is `version` in the root `Cargo.toml`, and the mod shows it in game.

1. Commit your changes.
2. Run the release script. It bumps the version, commits "Release vX.Y.Z" and pushes:

   ```powershell
   tools\release.ps1 -Push
   ```

   That gives the next patch, `0.1.0` to `0.1.1`. Use `tools\release.ps1 minor -Push` for new features (`0.2.0`), `major` for a big step, or a version such as `tools\release.ps1 1.0.0 -Push`. Without `-Push` it only commits.
3. GitHub builds it, tags the commit `vX.Y.Z` and publishes the release. The zip is named `gta6coop-vX.Y.Z.zip`, and the notes list the commits since the last release. This takes about 10 minutes.

A push to main whose version already has a release only builds, and publishes nothing.

Settings are kept in `settings.txt` in the mod's data folder.

## Playing together

**The host's rules count for both players.** The host sets them in the menu (or with `mod coop rule`), and the guest's menu shows them. If you change them in the middle of a session, both players get a message.

| Rule | Default | What it does |
|---|---|---|
| Revive instead of dying | on | At 1 health, or when a hit would kill you, you go down instead of dying: on your knees, unable to move, for up to 45 s. If you're driving, the engine cuts out, the car brakes to a stop and you get out. As a passenger you stay in your seat. Your partner walks up to you and presses **H** to get you back up. The only ways to die are bleeding out, or having nobody left to help (your partner is down, dead or gone). Then the game's normal death goes ahead. |
| Shared wanted level | on | When your partner has more stars than you, the police are told about you too. When they lose the police, the stars you got from them go as well. Stars from your own crimes stay. |
| Friendly fire | off | Shooting or hitting your partner's stand-in hurts them in their game. |
| Share money (untested) | off | Whatever you earn, $100 or more at a time, is split: half stays with you and half goes to your partner. |

**H** is the interact key: revive your partner, get into the copy of their car beside them, or accept what your partner asks. Change it in the menu under **Settings**. To get out, use the game's own key.

The menu shows your live health and the health you'd go down at. To go down earlier, change it in **Settings** (or `settings.txt`):

- `down_health=40`: go down at 40 health instead. `0` (the default) means at 1 health. Either way, a hit that would kill you puts you down instead.
- `bleed_out=60`: how many seconds a downed player lasts (10 to 600, default 45).

### Experimental probes (save first)

Two settings try out natives nobody has confirmed in this game build. Both are **off** by default. Set them in the menu under **Settings > Experimental probes (save first)**, in `settings.txt`, or with `mod coop set` on Larp. **Save your game before you turn either on:** a wrong guess at a native's arguments can crash the game. Before each of these natives is called, the log says which one comes next and is written to disk, so after a crash the log's last line names the native. Anything that makes no sense turns the probe off for the rest of the game run.

- `companion_perschar=off|log|use` (on the host): the story companion's `PERSCHAR` lookup.
  - `log`: whenever the companion experiment finds the story's ped of the guest's character (in **watch** or **drive** mode), the mod asks the persistent-character natives about it, one at a time, at most every 30 s and 20 times a game run. It asks for the ped's index, whether that index is valid, which ped the index gives back (is it the same one?), its model and whether it's dead. The log's `perschar:` lines have the answers.
  - `use`: as `log`, and once an index has given the same ped back, it's kept in `companion.txt`. On that run and later ones, that index is tried first to find the ped, before the search by model. A ped it gives that isn't the right model is never taken.
- `follow_strict_vodka=off|log|exit|terminate` (on the guest, meant for VODKA, where a script start can't be refused): what happens to a mission script of the guest's own that the host's game isn't running.
  - The script must have started after the first comparison, been running for 3 s, and be judged a **mission** in `missions.txt` (tagged by hand or guessed). Unknown and ambient scripts are never touched. Neither are scripts the host runs, scripts that were already running at the start or have run on both games, or scripts allowed with `mod coop follow allow <hex>`.
  - Nothing happens without a fresh script list from the host, or while the guest has no player, is in a cutscene, fade, loading screen or the pause menu, or for 15 s after one. At most one script is ended every 5 s, and 30 a game run.
  - `log`: the log only says what would be ended (`vodka (log only): would end ...`). Start here.
  - `exit`: asks the script to end (`_REQUEST_THREAD_EXIT` on each of its threads), up to 3 times, 10 s apart. When it ends, the log says so and the guest gets a notice. If it doesn't, it's left running and the guest is told to leave the mission by hand.
  - `terminate`: as `exit`, then `TERMINATE_THREAD` as a last resort. This kills the script without letting it clean up, so it can leave the story in a broken state. **Save first**, and only use it on a save you can lose.

A test session: save, set `follow_strict_vodka=log` on the guest and `companion_perschar=log` on the host, play into a mission with both leads, and send both logs (look for `vodka` and `perschar:`). If `log` names only real missions, try `exit` next time.

The `mod coop probe` commands try natives that the game's code only hints at. What they found, and what was ruled out, is in [docs/game-map-notes.md](docs/game-map-notes.md): read it before probing again. Each runs once, when typed (on VODKA: the menu's **Type a command...**, without `mod coop`), on the next frame with a player in the world. Answers go to a notice and the log's `probe` lines. **Save first:** a wrong guess at a native's arguments can crash the game.

- `probe auto` (about a minute, beside a busy road): counts the new vehicles that turn up near you with traffic on, with traffic off and with the parked-car generators off, judges each, and switches them back on. `probe stop` ends it early.
- `probe traffic off [a b]` / `probe traffic on`, `probe generators off|on [radius]`, `probe clothes`: the same probes one at a time.
- `probe native <hash> [args]`: any native of this build, with `me`, `car`, `ped` (the nearest other ped), `here`, `i:N`, `f:X`, `b:0|1`, `h:HEX` or `q:HEX` as arguments. It refuses a hash that isn't in the catalogue. For trying a new candidate without a new build.

## The field test (with a real partner)

An automatic run through the co-op features, about 2 minutes. You don't have to find a car or walk anywhere: the mod teleports you, spawns the cars and "presses" **H** for each prompt.

1. Both of you load the same build, connect, and stand somewhere open on foot. Save first: the test sets your health and moves you around.
2. The host opens **F1 > Field test > Run the field test** (or types `mod coop fieldtest`). Both screens count down 5 s. Let go of the controls.
3. The 16 steps:
   - getting together;
   - each of you walking;
   - the host's weapon and shots, and their health;
   - each of you going down and being revived (including the camera on your partner);
   - the host driving a spawned car, the guest riding along and taking the wheel, both getting out;
   - a police car with its siren;
   - the host bringing the guest over from 40 m;
   - pings and quick lines both ways;
   - gifts of health, ammo and a weapon;
   - tidying up.
4. Each game checks what it sees and sends it to the other. The top right shows the step and the latest results. At the end it shows every failed and skipped check from both sides. Then send both logs: every result is under `fieldtest`.

Either player can stop it with **Stop the field test** in the same menu, or `mod coop fieldtest stop`. The cars it spawned are deleted.

**Cars.** The test spawns the model of the nearest car around the host. To choose it, sit in a car and press **Save the car I'm in as the test car** (`mod coop fieldtest learn car`). The police step needs a police car's model. It's saved by itself the first time you drive any car with its siren on, or you can sit in one and press **Save the car I'm in as the police car** (`learn police`). Until then that step is skipped. The models are kept in `settings.txt`.

**Not in it:** the shared wanted level (no native gives police stars in this build), money, friendly fire, catch-up after a cutscene, and a dropped link. Try those by hand.

The coop-bot can't run the field test, because it needs a second copy of the game. It says so and stops the test. Use its `tour` instead.

## Before your first test

For a session with a partner, follow [TESTING.md](TESTING.md): 15 minutes on the core co-op, and what to look for in the logs afterwards. The experimental features have their own checklist in [docs/testing-experimental.md](docs/testing-experimental.md).

1. **Run the native self-test.** In the menu, choose **Run the native self-test**, ideally sitting in a police car so the siren is tested too. In about 8 seconds it tries everything nobody has confirmed in this game build yet:
   - health;
   - money (it adds $1, then takes it back);
   - a police report (the stars are cleared again if you had none);
   - a named blip;
   - the screen position for name tags;
   - the siren.

   Each result shows top right as **ok** or **NO**, and goes in the log. A **NO** tells you which feature won't work before you go looking for it. Don't run it in the middle of a mission: it really does call the police on you for a moment.
2. **If you ever get stuck** (frozen, kneeling or unkillable), choose **Reset my player**.

## Testing and logs

Every time the game starts, the mod begins a log file in the `logs` folder of its data folder (`mod coop log` shows the full path). The newest 20 are kept. Lines are flushed as they're written, so a crash loses at most the last one.

**What goes in it:**

- **At the start:** the build (with its build time, so you can tell whether both players run the same one), this PC's clock, your settings (the session code itself is left out), and a check that every native the mod calls exists in this game build.
- **The link:** joins, refusals and why, goodbyes, time-outs, silences over 2 s, reconnects, refused or malformed packets, and every 10 s the round trip and the clock offset between the two PCs.
- **Your partner's stand-in:** each spawn (how long it took, how far from the spot), failures and retries, the game removing it, hiding and showing for cutscenes, model and car changes, seating, and snaps when it falls behind.
- **Time and weather:** the host's weather changes and the guest starting or stopping following them.
- **State changes for both players:** getting in and out of vehicles, cutscenes, deaths, model changes.
- **Every second:** a snapshot of both players and the stand-in: positions, the gap between the stand-in and where your partner really is, and how old their latest state is.
- **Every 5 s:** network and frame numbers: states per second, packets lost, late or impossible, bytes, ping, frame gaps and how long the mod's own work takes.
- **Problems:** every command and menu choice, the first failure of each native, and any crash of the mod with its backtrace. Larp would otherwise catch a crash silently and carry on.

At `trace` the log also gets every order given to the stand-in and every state sent. That's useful for a short repro, but large: past 256 MB only info and above is written.

**During a test**, press **F8** (**Home** on VODKA) the moment you see something wrong, and say out loud or note what you saw. The marker goes in both players' logs, with a full state dump from each game.

**Afterwards**, each player runs `mod coop log`, finds the file, and sends it over. Merge the two into one timeline with:

```powershell
python tools\merge_logs.py host.log guest.log
```

This writes `merged-host.log` beside the first log. The tool uses the clock-offset lines to put both logs on the first log's clock, accurate to a few milliseconds. If those are missing, it lines them up by the markers. The merged file starts with a summary: both players, every marker, then every warning and error, followed by the full timeline with each line tagged by player.

**Logs contain both players' IP addresses.** Share them only with people you'd give those to.

## Testing each update

After every change, run:

```powershell
tools\test.ps1
```

It builds the workspace, runs every test, runs clippy (any warning in `mods\` or `crates\` fails), builds the release, and runs the log checker's self-test. At the end it prints a PASS/FAIL table. Only a failed build stops it early.

Switches:

- `-Install`: copies the release into the game. In VODKA's mods folder (`-VodkaMods`, default `E:\Gta6lol\New folder\VODKA\mods`) it becomes `gta6coop.asi`, with the `.pdb` beside it. The old one is kept as `gta6coop.asi.bak`. If `E:\Gta6lol\Larp\mods` exists (`-LarpMods`), it goes there as `gta6coop.dll`. It refuses while the game is running.
- `-Log PATH` or `-LatestLog`: checks a game log, the given one or the newest in `<VodkaMods>\gta6coop\logs`. If the game crashed after that log began, it also shows the last crash from `crashes.log` (`-CrashLog`).
- `-Bot`: starts `coop-bot host --crowd 12` (`-Crowd N`) in a new window, and prints what to do in the game: join `127.0.0.1`, watch the street, shoot one copy, drive fast for a minute, then leave. The bot's `tour` now also drives fast (`fast`) and goes quiet for 25 s like a loading screen.

A typical round: `tools\test.ps1 -Install -Bot`, play, close the game, then `tools\test.ps1 -LatestLog`.

The log checker also runs on its own:

```powershell
python tools\check_log.py path\to\coop-....log [--since 2026-12-17T15:00:00Z] [--json]
```

It lists:

- warnings and errors, by area;
- panics;
- frame gaps and the mod's own work time. A gap the mod logged as a pause doesn't count. Otherwise, over 1 s fails and over 250 ms warns;
- how often your partner's states went stale and the stand-in was removed;
- car copy snaps: how many, the most in any minute (over 20 warns: the car jumps about) and how far. Your 0.2.0 session had 75 in one minute;
- behaviour checks added in 0.2.1: the stand-in waiting through a silence instead of being deleted, the guest's own street hidden and shown again, the save load warning about the shared character, and logs sent or received. A 0.2.0 behaviour seen in the log (the stand-in deleted for silence, the guest's own street deleted) is named;
- natives missing in this build;
- the first answers of natives not yet confirmed in this build. **Send these.**
- the session summary's crowd, savesync and follow lines.

It exits with 1 when something failed.

## Testing alone

`coop-bot` is a fake second player. It speaks the mod's own link, so to the game it's just another player: it plays the other protagonist and moves around you, based on the positions your game sends it. It runs in a terminal on the same PC as the game.

```powershell
cargo build --release -p coop-bot
```

**The game hosts and the bot joins.** This tests your partner's stand-in. In the game, open the menu (**F1** on VODKA) and host. Then run:

```powershell
target\release\coop-bot.exe join
```

**The bot hosts and the game joins.** This tests the guest's side: following the host's clock, spawning the host's character, and joining by typed address. Run this first, then pick **Join an address...** in the game menu and type `127.0.0.1`:

```powershell
target\release\coop-bot.exe host --role jason --time 21:30
```

Options:

- `--role jason|lucia`: who the bot plays (default Lucia).
- `--mode follow|circle|drive|mirror|ride|still`: how it moves.
- `--code CODE`: the session code, if one is set.
- `--name NAME`: the bot's name.
- `--log DIR`: where its log goes (default `bot-logs`).
- `--crowd N`: when hosting, start with a crowd of N (see `crowd` below).

While it runs, type commands into its window (`help` lists them):

| Command | What it tests |
|---|---|
| `follow`, `circle`, `mirror`, `still` | The stand-in walking. `mirror` copies you 4 m to your right, so it gets into cars when you do. |
| `drive` | The stand-in driving circles in a car. It uses the last car you were in, or `car HEX`. |
| `lag 200`, `jitter 150`, `loss 30`, `calm` | Late, uneven and lost position updates, and back to normal. |
| `freeze 70` | The other PC hanging. The game drops it after 60 s, then `rejoin`. |
| `quiet 20` | A loading screen: no positions, but the link stays up. Past 15 s the stand-in should wait frozen where it is, not be deleted. |
| `fast`, `fast off` | Drive mode at 35 m/s in a 120 m circle: the car copy should glide, and the log's car snaps stay few (`check_log.py` reports them per minute). |
| `scene`, `dead` | The partner in a cutscene (the stand-in hides), or dead. |
| `role jason`, `model 0` | A character swap, and a model the game has to fall back from. |
| `teleport` | The partner jumping 300 m away and back. |
| `insane` | One impossible position, which the game should drop and count. |
| `mark NOTE` | A marker in both logs, like **Home**/**F8** in the game. |
| `time 06:00` | The clock sent to the game (when the bot hosts). |
| `ride` | Drive a car of your own: the bot sits beside you in it. On foot it follows at your side. |
| `aim`, `shoot 5`, `weapon HEX` | The stand-in raising a weapon, firing, and holding another weapon (default a pistol). |
| `jump` | The stand-in jumping. |
| `wanted 3` | The shared wanted level: you should get police on you too. `wanted 0` should take your stars away again. |
| `waypoint`, `waypoint X Y`, `waypoint off` | Your partner's waypoint blip (without X Y, 60 m north of you). |
| `down`, `health 120` | Your partner down (walk up and press **H**), or hurt (the corner panel's health bar). |
| `hurt 40` | Friendly fire: the bot hits you for 40, which counts only with the rule on. Shoot the stand-in to hit the bot. |
| `revive` | The bot revives you while you are down. |
| `money 500` | The bot shares $500 with you (only with shared money on). |
| `rule ff on` | When the bot hosts: its rules. |
| `bring` | The bot asks you to come to it: press **H** to accept. Asking the bot to come (menu or `mod coop bring`) gets a yes after 2 s. |
| `ping`, `say 3` | A ping 10 m ahead of the bot (blip and marker), and quick line 3. Your pings and lines show in the bot's window. |
| `give health 25`, `give ammo`, `give weapon` | The bot gives you something. Your gifts to it show in its window. |
| `wheel` | The bot asks to drive your car (you drive, it rides): press **H** to let it. |
| `activity paused`, `activity cutscene`, `activity free` | What the corner panel says your partner is doing. |
| `crowd 12`, `crowd off` | When the bot hosts: **the host's street on the guest**. The bot tells the game to follow the host's crowd, then sends 12 made-up people and cars (up to 48) ten times a second, as a host's game sends its own: half are cars with a driver each, driving slow circles 30-80 m around you, the rest are people walking. Your game should hide its own street near you and show these instead. If you go over 150 m away, they move to you. `crowd off` should bring your own street back. |
| `crowd kill`, `crowd cops` | One of the walkers drops dead; one car becomes a police car with its siren on. When you shoot or hit a copy, the bot's window prints `IMPACT` with what it has left, and a walker at 0 health dies. |
| `crowd car HEX`, `crowd ped HEX` | The crowd's models. By default the cars are the last car you were in (get in one once), and the people are an ordinary street walker (`c938b3b02e22482c`). The other protagonist was used before, but several Jason or Lucia peds stopped the mod under ViceHook, so the mod now copies at most 2 of them (4 when they are the host's mission people). Until there's a car model, only the walkers are sent. |
| `mission NAME`, `mission pass`, `mission fail`, `mission end` | When the bot hosts: **the host's missions**. `mission NAME` (default "The Bot Job") starts a mission: your game should say so, and one crowd car and two walkers get blips (the car's driver is a mission entity without one). `pass`, `fail` and `end` end it: your game should say "Mission passed", "Mission failed" or "Mission ended", and the blips go. Needs a crowd for the blips (`crowd 12` first). |
| `crowd boom`, `crowd boom TYPE` | When the bot hosts: an explosion 15 m north of you. You should see and hear it, and not be hurt. |
| `crowd pickup`, `crowd prop` (each with an optional `HEX` model) | When the bot hosts, with `mod coop objects on` in the game: a pickup 3 m east of you, or an object the host moved 2 m, 6 m west of you. Without a real model hash your game finds none of its own to match (its log says so). Take the pickup in your game and the bot prints `COLLECTED`, says yes, and tells the game it's gone. `crowd off` clears them. |
| `swim`, `swim dive`, `swim off`, `melee`, `melee off` | The bot swims, dives or fights hand to hand. The stand-in is kept with it in water; the game's log notes each start and stop. |
| `sendlog`, `sendlog PATH` | Sends the bot's log (or any file, its last 256 KB) to the game, as a partner's log. A log the game sends comes back to the bot as `bot-logs\partner-<name>`. |
| `tour` | **Everything in turn**, about 5 minutes: walking, running, jumping, aiming, shooting, health, wanted, waypoint, down (revive it), riding, a quick line, a ping, a gift, bring, swimming, diving, a fist fight, activity. When the bot hosts, also the crowd: it appears, one dies, one car turns police, an explosion goes off, a pickup appears, a mission starts with blips and passes, a second one starts and fails, and it all goes. Each step says in the bot's window what you should see and puts a mark in both logs. Press **Home** when something looks wrong. `tour off` stops it. |
| `status`, `rejoin`, `quit` | `quit` says goodbye; closing the window makes the game time out instead. |

The bot writes a log in the mod's own format, so `tools\merge_logs.py` merges it with the game's log as if it came from a second player.

It can't stand in for a second copy of the game, so the bot alone doesn't test these:

- a second game drawing *your* stand-in;
- two real games' worlds side by side;
- routers and firewalls between two homes.

## Layout

| Path | What |
|---|---|
| `crates/coop-net` | The two-player link: protocol, handshake, keep-alive, time-outs. No game code, tested on its own (`cargo test -p coop-net`). |
| `mods/gta6coop` | The mod: the entry point, the frame and its events (`lib.rs`), the `mod coop` commands (`commands.rs`), the menu (`menu.rs`), the settings and keys (`settings.rs`), the log's header, marks and dumps (`report.rs`), the partner's stand-in (`partner.rs`), what is sent and the host's world on the guest (`sync.rs`), the shared rules (`team.rs`), the newer features (`feature.rs` is their common interface; `together.rs` bring and catch up, `spectate.rs`, `story.rs` activity and character switches, `signals.rs` pings and lines, `share.rs` gifts, `wheel.rs` driver swap), the session report (`summary.rs`), the two-player field test (`fieldtest.rs`), the native self-test (`selftest.rs`), blips, name tags and the corner panel (`hud.rs`), the host's street on the guest (`crowd/`: `mod.rs` the feature, `host.rs` collecting and sending, `guest.rs` hiding the guest's own street and keeping the copies, `bubble.rs` the distance it shows within), the host's explosions, objects and pickups (`objects.rs`), swimming and fights (`moves.rs`), the host's save (`savesync.rs`), the host's story (`follow.rs`), the host's missions (`mission_sync.rs`), sending logs (`logshare.rs`), the Co-op app on the phone (`phone.rs`), game natives (`world.rs`, ported from SixM), the log (`debug.rs`), and running as a ViceHook plugin (`vicehook.rs`). |
| `tools/test.ps1` | Builds, tests, lints and installs each update (see Testing each update). |
| `tools/check_log.py` | Checks a game log for problems. |
| `tools/release.ps1` | Bumps the version and starts a release (see Making a release). |
| `docs/` | The repo's icon and social preview image. |
| `crates/coop-bot` | A fake second player for testing alone (see Testing alone). |
| `tools/merge_logs.py` | Merges the two players' logs into one timeline. |
| `vendor/larp-mod-api` | Larp's mod API, copied unchanged from SixM. `TESTED.md` lists the natives known to work. |

## Tests

```powershell
cargo test -p coop-net -p coop-bot -p gta6coop
```

These cover:

- the protocol, its objects, pickups and explosions
- the link over loopback UDP: joining, codes, a third player, leaving, time-outs, reconnects, role changes, markers, round-trip and clock-offset measurement, and counting of lost, late, impossible and malformed packets
- command and address parsing
- the log's line format and UTC times
- the stand-in's movement decisions
- the link read once a frame with no thread (as under ViceHook), and the menu's typing fields and key names
- the mission channel: its messages, the host's passed/failed guess, and the notices
- the test bot: joining and following a host, lost updates, markers, being timed out when frozen, hosting and sending the clock, its crowd (the round's cars, drivers and walkers, hits, deaths, police cars, crowd off), its pickups, objects and explosions (and a pickup taken once), swimming and fights, its missions and their blips, sending its log, and its log
- the explosion finder (narrowing a circle down to a few metres), which objects are worth sending, and the decisions on a pickup taken
- the log checker: `python tools\check_log.py --selftest`

To run all of these with the lints and the release build, see "Testing each update".

These tests run without the game. What has and hasn't been tried in the game is listed under [Not yet tried in the game](#not-yet-tried-in-the-game).
