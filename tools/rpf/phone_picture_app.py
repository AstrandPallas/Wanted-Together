"""Builds the phone change for the Co-op app: tiles of our own open the game's
picture-only app (app_texture_display_only), which shows our picture.

VISE's own tiles (phone_app_add) land on the home screen, but pressing one
opens nothing: the phone script (gamemodes, 947d998bd81f7ac1) asks f_bfc62
for the app's link, and for an id it doesn't know that returns 0. VISE numbers
its tiles 0x4C415001, 0x4C415002, ..., which fall in one leaf of f_bfc62's
search (between 626544054 and 1493973799). That leaf's "unknown app" exit,
`jmp` at code offset 0xbfe03, is pointed at the picture app's case (0xbff43,
link 0x764C2EEE) instead: a byte patch of two bytes (vicerpf `.patch.json`,
guarded by the program's SHA-256). Only ids no app uses reach that exit, so
stock apps are untouched, and every VISE tile opens the one picture app: the
host screen for any number of custom apps.

The picture app's screen has no Back button of its own (a script closes it
when a mission is done with it), so Weather's Back behavior (the CELLPHONE
EXIT script event) is copied onto it. Its image is bound to fields a script
fills (UiTextureDisplayOnly._textureDisplay*); those bindings are dropped for
a fixed TiledTextureId, "gta6coop_screen", the picture the co-op mod uploads
through VISE (filed under the name64 of its name). That screen grows, so the
archive is rebuilt and its signature no longer holds: the game takes it only
through vicerpf's mod loader (vicerpf_mods.dll), which turns the check off.

The result is a vicerpf mod, "gta6coop-phone", installed into VODKA's mods
folder with `vicerpf mod install`. The game's files are not touched.

Without --picture, the picture app's screen becomes the Co-op app's native
screen instead: Settings' Wallpaper screen, reading the UiSettingsApp object
the mod registers while the Co-op app is open.

  python phone_picture_app.py [--picture] <game folder> <vicerpf.exe> <work folder> [<VODKA mods folder>]
"""
import subprocess
import sys
from pathlib import Path

import rbf

ARCHIVE = "data/ui/ui_content.rpf"
PICTURE_SCREEN = "phone/app_texture_display_only/screens/app_texture_display_only_main.zmt"
WEATHER_SCREEN = "phone/app_weather/screens/app_weather_main.zmt"
WALLPAPER_SCREEN = "phone/app_settings/screens/app_settings_wallpaper.zmt"
# The apps' flows: each loads what its screens use (its "resource loader").
PICTURE_FLOW = "phone/app_texture_display_only/flow/app_texture_display_only.zmt"
SETTINGS_FLOW = "phone/app_settings/flow/app_settings.zmt"
# The object the Co-op screen reads. Bindings find fields by the class's own
# reflection, so a name the game doesn't know ("UiCoopApp") binds nothing
# (Test 54): the screen keeps UiSettingsApp, and the mod registers an object
# of that class under that name while the Co-op app is open.
COOP_OBJECT = "UiSettingsApp"
PICTURE = "app_texture_display_only"


def run(*args):
    r = subprocess.run([str(a) for a in args], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{args[1]} failed: {r.stderr.strip() or r.stdout.strip()}")
    return r.stdout


# The phone script and the jump patched in it (see the top).
SCRIPT = "pack/story000/story000_script.rpf/6f50e302767e8a04.rpf/947d998bd81f7ac1.zscript"
SCRIPT_SHA256 = "ece274f74d3cdec22d66b61661f7b91d41b5149b18b7354c52a9b04b04557f58"
# The jump's i32 at file offset 0xbff85 (code at 0x180, the jmp at 0xbfe03,
# its operand 2 bytes in), coded as the file stores it: 0x294 (to 0xc0099,
# "no app") becomes 0x13e (to 0xbff43, the picture app).
# The press handler (around 0x1d720d) first checks that the focused app is
# one the player has (the set at this+0xa8) and returns if not: VISE's ids
# never are. The `ret` at code offset 0x1d72ad (file 0x1d742d) becomes a
# `nop` (opcode 0, two zero bytes), so an app outside that set goes on to be
# opened. Its tile has to be on the phone for it to have focus, so in play
# that is only a VISE tile.
SCRIPT_PATCHES = [
    {"offset": 0xBFF85, "find": "e1 5e a7 b6", "replace": "f3 f1 a7 b6"},
    {"offset": 0x1D742D, "find": "50 62", "replace": "00 00"},
]


def add_back(picture_root, weather_root):
    """Copies Weather's screen behaviors (its Back hotkey) onto the picture
    app's screen, after its LayoutParams, as Weather has them."""
    if picture_root.find("BehaviorSet") is not None:
        raise SystemExit("the picture app's screen already has behaviors")
    behaviors = weather_root.find("BehaviorSet")
    if behaviors is None or "EXIT" not in [t.text for t in behaviors.iter("rbf-text")]:
        raise SystemExit("Weather's screen has no Back behavior to copy")
    layout = list(picture_root).index(picture_root.find("LayoutParams"))
    picture_root.insert(layout + 1, behaviors)


SCREEN_PICTURE = "gta6coop_screen"



def show_our_picture(picture_root):
    """Drops the image's script bindings and names our picture as its fixed
    TiledTextureId, the way Weather's background images name theirs."""
    import xml.etree.ElementTree as ET
    images = [i for i in picture_root.iter("Item") if i.get("type") == "UIImage"]
    if len(images) != 1:
        raise SystemExit(f"expected one image on the picture app's screen, found {len(images)}")
    image = images[0]
    bindings = image.find("BindingSet")
    if bindings is None:
        raise SystemExit("the picture app's image has no bindings")
    image.remove(bindings)
    tiled = ET.SubElement(image, "TiledTextureId")
    ET.SubElement(tiled, "rbf-text").text = SCREEN_PICTURE


def coop_list_screen(wallpaper_root):
    """The Co-op app's native screen: Settings' Wallpaper screen (a grid of
    picture cards, a footer line, Back = CELLPHONE EXIT like Weather's),
    reading the mod's object instead of the Settings app's."""
    if COOP_OBJECT == "UiSettingsApp":
        return sum(1 for t in wallpaper_root.iter("rbf-text") if t.text and t.text.startswith("UiSettingsApp."))
    renamed = 0
    for t in wallpaper_root.iter("rbf-text"):
        if t.text and t.text.startswith("UiSettingsApp."):
            t.text = COOP_OBJECT + t.text[len("UiSettingsApp"):]
            renamed += 1
    if renamed == 0:
        raise SystemExit("the Wallpaper screen binds nothing of UiSettingsApp")
    return renamed


def load_settings_parts(picture_flow, settings_flow):
    """Adds what Settings loads for its screens' parts (the card templates,
    their textures, its feedback context) to the picture app's resource
    loader: without them the Co-op screen's grid has no template to build
    tiles from and stays empty (Tests 53-59). Settings' own screens aren't
    added: the Co-op app has one screen of its own."""
    def resources(root):
        found = [r for r in root.iter("Resources")]
        if len(found) != 1:
            raise SystemExit(f"expected one resource list in a flow, found {len(found)}")
        return found[0]
    ours, theirs = resources(picture_flow), resources(settings_flow)
    have = {ET_text(i) for i in ours}
    added = 0
    for item in theirs:
        if item.get("type") == "UIObjectSceneStreamingDependencyResource" or ET_text(item) in have:
            continue
        ours.append(item)
        added += 1
    if added == 0:
        raise SystemExit("Settings' flow loads nothing to add")
    return added


def ET_text(item):
    return " ".join(t.text or "" for t in item.iter("rbf-text"))


def extract_one(vicerpf, archive, exe, entry, out):
    run(vicerpf, "extract", archive, "--exe", exe, "-p", "*" + entry, "-o", out)
    found = [f for f in out.rglob("*.zmt") if f.as_posix().endswith(entry)]
    if len(found) != 1:
        raise SystemExit(f"expected one {entry}, found {len(found)}")
    return found[0]


def main(argv):
    # --picture: the earlier screen (our one picture) instead of the list.
    picture_only = "--picture" in argv
    argv = [a for a in argv if a != "--picture"]
    if len(argv) not in (3, 4):
        print(__doc__)
        return 2
    game, vicerpf, work = Path(argv[0]), Path(argv[1]), Path(argv[2])
    exe = game / "game_scarlett_master.exe"
    work.mkdir(parents=True, exist_ok=True)
    # The archive itself, then the launcher out of it.
    run(vicerpf, "extract", game / "data.rpf", "-p", "*ui_content.rpf", "-o", work / "archive")
    archive = work / "archive" / "data.rpf" / ARCHIVE
    # A vicerpf mod, as loose files. Weather keeps its own state now.
    mod = work / "mod"
    if mod.exists():
        import shutil
        shutil.rmtree(mod)
    patch = mod / (SCRIPT + ".patch.json")
    patch.parent.mkdir(parents=True, exist_ok=True)
    import json
    patch.write_text(json.dumps({"sha256": SCRIPT_SHA256, "patches": SCRIPT_PATCHES}, indent=2))
    # The picture app's screen, with Weather's Back behavior.
    pv, picture = rbf.load(extract_one(vicerpf, archive, exe, PICTURE_SCREEN, work / "screens"))
    _, weather = rbf.load(extract_one(vicerpf, archive, exe, WEATHER_SCREEN, work / "screens"))
    if picture_only:
        px = rbf.to_xml(picture)
        add_back(px, rbf.to_xml(weather))
        show_our_picture(px)
        what = f"shows {SCREEN_PICTURE}"
    else:
        _, wallpaper = rbf.load(extract_one(vicerpf, archive, exe, WALLPAPER_SCREEN, work / "screens"))
        px = rbf.to_xml(wallpaper)
        n = coop_list_screen(px)
        fv, flow = rbf.load(extract_one(vicerpf, archive, exe, PICTURE_FLOW, work / "flows"))
        _, settings_flow = rbf.load(extract_one(vicerpf, archive, exe, SETTINGS_FLOW, work / "flows"))
        fx = rbf.to_xml(flow)
        added = load_settings_parts(fx, rbf.to_xml(settings_flow))
        flow_out = mod / "data.rpf" / ARCHIVE / PICTURE_FLOW
        flow_out.parent.mkdir(parents=True, exist_ok=True)
        flow_out.write_bytes(rbf.dump(fv, rbf.from_xml(fx)))
        what = f"shows the Wallpaper grid reading {COOP_OBJECT} ({n} bindings), loading {added} of Settings' parts"
    screen = mod / "data.rpf" / ARCHIVE / PICTURE_SCREEN
    screen.parent.mkdir(parents=True, exist_ok=True)
    screen.write_bytes(rbf.dump(pv, rbf.from_xml(px)))
    run(vicerpf, "mod", "init", mod, "--name", "gta6coop-phone", "--game", game)
    print(f"built {mod}: VISE's tiles open {PICTURE}, which has a Back button and {what}")
    if len(argv) == 4:
        said = run(vicerpf, "mod", "install", game, mod, "--mods", argv[3])
        print(said.strip())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
