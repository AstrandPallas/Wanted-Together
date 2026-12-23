<p align="center">
  <img src="docs/icon.png" width="180" alt="Wanted Together icon: two players and a controller">
</p>

<h1 align="center">Wanted Together</h1>

<p align="center"><b>Play GTA VI's story with a friend: two-player co-op for the VODKA and Larp PC runners.</b></p>

<p align="center">
  <a href="https://github.com/TalonEye/Wanted-Together/releases/latest">Download</a> ·
  <a href="#install">Install</a> ·
  <a href="#play">Play</a> ·
  <a href="docs/guide.md">Full guide</a> ·
  <a href="docs/development.md">Development</a>
</p>

One of you plays **Jason**, the other plays **Lucia**. You each run your own game and see each other in it: walking, driving, shooting, riding in the same car, and reviving each other when one goes down. One player hosts, the other joins by address. There's no server to set up.

Wanted Together used to be called **gta6coop**. The mod's files and folders still use that name, so updating replaces the old version cleanly.

> [!WARNING]
> This is an unofficial fan mod, and it's early. **Back up your save first.** The guest can't play the host's missions yet, and the shared world is experimental: it can stutter or crash the game.

## New in 0.5.0

- **No other mods needed.** On VODKA, Wanted Together used to need ViceHook, and VISE for the phone app. Now it runs on its own, so an update to either of them can't break it.
- **A real app on the in-game phone.** Co-op has its own tile on the home screen, and the phone itself draws the app. You can host from it and see how your session stands. Joining and settings are in the **F1** menu.
- **The VODKA file is now `gta6coop.dll`.** If you're updating, delete the old `gta6coop.asi`: see [Install](#install-on-vodka).

## What it does

**On by default**

- **Your partner in your world**, on foot and in cars, with their weapon, aim and shots
- **Riding together** in one car, and swapping drivers
- **Revive:** a hit that would kill you puts you down instead, and your partner has 45 seconds to get you up
- **Shared wanted level:** when one of you has the police on them, so does the other
- **The host's time and weather** on both sides
- **Mission notices:** the guest hears when the host starts and ends a mission
- **Finding each other:** a map blip, a corner panel, pings, quick lines, and a jump to your partner
- **Sharing** health, ammo and weapons
- **Reconnecting** after a dropped link or a restart
- **A Co-op app on the in-game phone** (VODKA): [host and see your session](docs/guide.md#the-co-op-app-on-the-phone)

**Experimental: the host's world on the guest's screen**

These start off. Turn them on in both games, under **Co-op menu > Experimental**. Fires, doors, rain and wind need v0.4.0 or newer.

| Shared | How far it is |
|---|---|
| Street people and traffic | Works. Each one jumps about once a minute, and copies carry no guns. |
| Explosions and fires, both ways | Works. |
| Moved or broken objects, and pickups | The host sends them. Little tested on the guest. |
| Doors the host holds open or locks | Opening works. Not yet confirmed: locks, and shutting fully afterwards. |
| Rain and wind | Rain falls for both, but its strength isn't matched. |
| The host's save, loaded by the guest | Little tested. |

**How it was tested:** "works" means in the real game, with a [bot](docs/development.md#testing-alone) as the second player. Two real players have only tried an early version (0.2.0), and never the shared world as it is now. Riding together was checked by driving the bot around; how it looks to the passenger hasn't been.

For 0.5.0, hosting, joining and the phone app's menu were tested on VODKA with no other mod installed (game version 1.0.2.1). Not tried yet in this version: a whole session hosted from the phone app, a controller, riding together, other mods running beside it, Larp, and two real players. If you try any of it, please [say what you find](#something-went-wrong).

**Not there yet**

- Playing the host's missions together: the guest gets no objectives or mission text
- More than two players
- Your partner's car colour, clothes and punches

The full list is in the [guide](docs/guide.md#not-yet).

## Install

Both players need the **same version**. Download the latest zip from [Releases](https://github.com/TalonEye/Wanted-Together/releases/latest), and close the game first.

### Install on VODKA

No other mod is needed.

1. Copy `gta6coop.dll` into the `mods` folder beside `vodka.exe` (make the folder if it isn't there). Add `gta6coop.pdb` too if you want readable crash reports.
2. **Coming from 0.4.2 or older?** Delete the old `gta6coop.asi` from `mods` and `plugins`. Your settings are kept.
3. Press **Play** in the VODKA launcher and load your story save.

```
VODKA\mods\gta6coop.dll
VODKA\mods\gta6coop\        (made by the mod: settings.txt and logs\)
```

You can keep ViceHook, VISE or Kerosene for your other mods: Wanted Together doesn't need or use them.

Play in a window or borderless: the menu is drawn above the game, and exclusive full screen hides it.

### Install on Larp

1. Copy `gta6coop.dll` into your runner's mods folder, typically `bin\mods`.
2. Start Larp with mods enabled and load your story save.

Don't join a SixM server at the same time: both mods would draw the same person.

## Play

1. Both players load a story save, ideally one as Jason and one as Lucia.
2. Open the co-op menu: **F1** on VODKA, **F7** on Larp.
3. One player picks **Host a session**. On VODKA, the **Co-op** app on the phone can do this too.
4. The other picks **Join an address...** in the menu and types the host's address. The phone app can't take an address yet.

| Where you are | What to do |
|---|---|
| Same network | Type the address the host's menu shows under **Same network: join**. |
| Over the internet, no router setup | Both pick **No port forwarding (both at once)** and type each other's public IP within a few seconds. It should work with most home routers. |
| Over the internet, with port forwarding | The host forwards **UDP 30140** and allows the game through Windows Firewall. The guest types the host's public IP. |
| Neither works | Use a VPN such as Tailscale or ZeroTier. |

### Keys

| Key | What it does |
|---|---|
| **F1** (VODKA), **F7** (Larp) | Co-op menu |
| **H** | Revive your partner, get in their car, or accept what they ask |
| **J** | Ping the spot you're looking at |
| **Home** (VODKA), **F8** (Larp) | Mark a bug in both players' logs |

Change them under **Settings** in the menu. The host also chooses the [rules](docs/guide.md#playing-together): revive, shared wanted level, friendly fire and shared money.

## Something went wrong

- **Stuck, frozen or can't die?** Pick **Reset my player** in the menu.
- **Can't connect?** Check that both versions match, then read the notice on screen: it says what to try.
- **No menu, or no Co-op app on the phone?** On VODKA, `mods\gta6coop\host.log` says why. After a game update, the phone app may stay away until the mod is updated too.
- **Saw a bug?** Press **Home** (**F8** on Larp) the moment it happens. Then [open an issue](https://github.com/TalonEye/Wanted-Together/issues) with what you saw.

The logs are in the mod's `logs` folder. **They contain both players' IP addresses**, so remove those before posting a log in public.

## Build it yourself

You need Windows, [Rust](https://rustup.rs) 1.88 or newer, and the Visual Studio C++ build tools.

```powershell
cargo build --release -p gta6coop
```

The mod is `target\release\gta6coop.dll`, for VODKA and Larp alike. [Development and testing](docs/development.md) covers the tests, the bot, the logs and releases.

## More to read

| Page | What's in it |
|---|---|
| [Full guide](docs/guide.md) | Every feature, command and setting |
| [Development and testing](docs/development.md) | Building, testing alone or with a partner, logs, releases |
| [World sync](docs/world-sync.md) | What the host sends, and what each game keeps |
| [Core co-op test](TESTING.md), [world sync test](docs/testing-world-sync.md) | Checklists for two players |
| [Game notes](docs/game-map-notes.md) | What was learned about the game, and what didn't work |
| [Feasibility](FEASIBILITY.md) | The original plan |

## Credits and licence

Wanted Together is [GPL-3.0-or-later](LICENSE). It's built from code by SixM and others; [ATTRIBUTION.md](ATTRIBUTION.md) has the full list.

It's independent, and not affiliated with SixM, Rockstar Games, Take-Two Interactive or FiveM.
