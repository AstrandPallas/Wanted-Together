"""Builds the phone change for the Co-op screen: the home screen's Weather tile
opens the game's own picture-only app (app_texture_display_only) instead.

The phone's launcher (ui_content.rpf/phone/phone_launcher.zmt, RBF0) links
the home screen to each app's state by the state's ID. The IDs of the
Weather state and the picture app's state are swapped, so "to_app_weather"
lands on the picture app (and "to_app_texture_display_only" on Weather).
The picture app's screen has no Back button of its own (a script closes it
when a mission is done with it), so Weather's Back behavior (the CELLPHONE
EXIT script event) is copied onto it. Its image is bound to fields a script
fills (UiTextureDisplayOnly._textureDisplay*); those bindings are replaced
by a fixed TiledTextureId, "gta6coop_screen", the picture the co-op mod
uploads through VISE (filed under the name64 of its name). That screen grows, so the archive is
rebuilt and its signature no longer holds: the game takes it only through
vicerpf's mod loader (vicerpf_mods.dll), which turns the check off.

The result is a vicerpf mod, "gta6coop-phone", installed into VODKA's mods
folder with `vicerpf mod install`. The game's files are not touched.
vise-vfs's archive override crashed the game on launch, so it isn't used.

  python phone_picture_app.py <game folder> <vicerpf.exe> <work folder> [<VODKA mods folder>]
"""
import subprocess
import sys
from pathlib import Path

import rbf

ARCHIVE = "data/ui/ui_content.rpf"
# phone/phone_launcher.zmt, as the archive lists it: by its name64 (vicerpf's
# name list doesn't have the name).
LAUNCHER = "9645f8a2a96c09f2.zmt"
PICTURE_SCREEN = "phone/app_texture_display_only/screens/app_texture_display_only_main.zmt"
WEATHER_SCREEN = "phone/app_weather/screens/app_weather_main.zmt"
WEATHER = "app_weather"
PICTURE = "app_texture_display_only"


def run(*args):
    r = subprocess.run([str(a) for a in args], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{args[1]} failed: {r.stderr.strip() or r.stdout.strip()}")
    return r.stdout


def swap_ids(xml_root):
    """Swaps the IDs of the Weather and picture app states; returns how many
    IDs were changed (two in build 1.0.2.1)."""
    swap = {WEATHER: PICTURE, PICTURE: WEATHER}
    changed = 0
    for i in xml_root.iter("ID"):
        texts = list(i.iter("rbf-text"))
        if len(texts) == 1 and texts[0].text in swap:
            texts[0].text = swap[texts[0].text]
            changed += 1
    return changed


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
    """Gives the screen's image our picture by name, in place of the script
    bindings (as Weather's background images name theirs)."""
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


def extract_one(vicerpf, archive, exe, entry, out):
    run(vicerpf, "extract", archive, "--exe", exe, "-p", "*" + entry, "-o", out)
    found = [f for f in out.rglob("*.zmt") if f.as_posix().endswith(entry)]
    if len(found) != 1:
        raise SystemExit(f"expected one {entry}, found {len(found)}")
    return found[0]


def main(argv):
    if len(argv) not in (3, 4):
        print(__doc__)
        return 2
    game, vicerpf, work = Path(argv[0]), Path(argv[1]), Path(argv[2])
    exe = game / "game_scarlett_master.exe"
    work.mkdir(parents=True, exist_ok=True)
    # The archive itself, then the launcher out of it.
    run(vicerpf, "extract", game / "data.rpf", "-p", "*ui_content.rpf", "-o", work / "archive")
    archive = work / "archive" / "data.rpf" / ARCHIVE
    original = extract_one(vicerpf, archive, exe, LAUNCHER, work / "launcher")
    version, root = rbf.load(original)
    x = rbf.to_xml(root)
    changed = swap_ids(x)
    if changed != 2:
        raise SystemExit(f"expected two state IDs to swap, changed {changed}")
    # A vicerpf mod with the one file, packed as loose files.
    mod = work / "mod"
    launcher = mod / "data.rpf" / ARCHIVE / LAUNCHER
    launcher.parent.mkdir(parents=True, exist_ok=True)
    launcher.write_bytes(rbf.dump(version, rbf.from_xml(x)))
    # The picture app's screen, with Weather's Back behavior.
    pv, picture = rbf.load(extract_one(vicerpf, archive, exe, PICTURE_SCREEN, work / "screens"))
    _, weather = rbf.load(extract_one(vicerpf, archive, exe, WEATHER_SCREEN, work / "screens"))
    px = rbf.to_xml(picture)
    add_back(px, rbf.to_xml(weather))
    show_our_picture(px)
    screen = mod / "data.rpf" / ARCHIVE / PICTURE_SCREEN
    screen.parent.mkdir(parents=True, exist_ok=True)
    screen.write_bytes(rbf.dump(pv, rbf.from_xml(px)))
    run(vicerpf, "mod", "init", mod, "--name", "gta6coop-phone", "--game", game)
    print(f"built {mod}: {WEATHER} opens {PICTURE}, which has a Back button and shows {SCREEN_PICTURE}")
    if len(argv) == 4:
        said = run(vicerpf, "mod", "install", game, mod, "--mods", argv[3])
        print(said.strip())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
