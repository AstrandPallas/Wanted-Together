"""Writes the mod's changes to the phone's UI files as differences only, for
the DLL (`mods/gta6coop/src/host/phone/files.rs` puts them in as the game
loads each file).

No file of the game is kept: each changed file is written as "copy these
bytes of a file the player's own game has, then these few of ours", with the
length and hash of the file it starts from and of the result. A game with
other files gets no change.

First build the changed files with phone_picture_app.py; its work folder
holds both the game's files and ours. Then:

  python phone_delta.py <work folder> <mods/gta6coop/assets/phone_files.bin>
"""
import struct
import sys
from pathlib import Path

UI = "ui_content.rpf"
PICTURE = "phone/app_texture_display_only"
LAUNCHER = "9645f8a2a96c09f2.zmt"
# (the game's file that is replaced, the game's file ours was made from,
#  ours), each under its folder of the work folder.
FILES = [
    (f"launcher/{UI}/{LAUNCHER}", f"launcher/{UI}/{LAUNCHER}", LAUNCHER),
    (f"flows/{UI}/{PICTURE}/flow/app_texture_display_only.zmt", f"flows/{UI}/{PICTURE}/flow/app_texture_display_only.zmt",
     f"{PICTURE}/flow/app_texture_display_only.zmt"),
    (f"screens/{UI}/{PICTURE}/screens/app_texture_display_only_main.zmt", f"screens/{UI}/phone/app_settings/screens/app_settings_main.zmt",
     f"{PICTURE}/screens/app_texture_display_only_main.zmt"),
]
OURS = f"mod/data.rpf/data/ui/{UI}"
MAGIC = b"GCPF"
# The shortest run worth copying: one copy takes nine bytes.
RUN = 10


def fnv(data):
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def ops(source, wanted):
    """`wanted` as copies out of `source` and bytes of its own."""
    places = {}
    for i in range(len(source) - RUN + 1):
        places.setdefault(source[i:i + RUN], []).append(i)
    out, own, i = bytearray(), bytearray(), 0

    def end_own():
        if own:
            out.extend(struct.pack("<BH", 0, len(own)) + own)
            own.clear()

    while i < len(wanted):
        best, at = 0, 0
        for p in places.get(wanted[i:i + RUN], ()):
            n = RUN
            while p + n < len(source) and i + n < len(wanted) and source[p + n] == wanted[i + n]:
                n += 1
            if n > best:
                best, at = n, p
        if best:
            end_own()
            out.extend(struct.pack("<BII", 1, at, best))
            i += best
        else:
            own.append(wanted[i])
            i += 1
    end_own()
    return bytes(out)


def main(argv):
    if len(argv) != 2:
        print(__doc__)
        return 2
    work, to = Path(argv[0]), Path(argv[1])
    out = bytearray(MAGIC + bytes([len(FILES)]))
    for replaced, source, ours in FILES:
        r, s, w = ((work / p).read_bytes() for p in (replaced, source, f"{OURS}/{ours}"))
        change = ops(s, w)
        for b in (r, s, w):
            out.extend(struct.pack("<IQ", len(b), fnv(b)))
        out.extend(struct.pack("<I", len(change)) + change)
        print(f"{ours}: {len(w)} bytes, as {len(change)} of change")
    to.write_bytes(out)
    print(f"wrote {to} ({len(out)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
