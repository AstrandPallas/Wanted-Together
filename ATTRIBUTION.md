# Attribution

Wanted Together is licensed GPL-3.0-or-later (see [LICENSE](LICENSE)), because it is built from GPL-3.0-or-later code:

| Here | From | Licence |
|---|---|---|
| `vendor/larp-mod-api/` (copied unchanged) | [SixM](https://github.com/traidy2222/sixm) `crates/larp-mod-api` @ `bf80927` | GPL-3.0-or-later |
| `vendor/larp-mod-api` native names and signatures (`src/natives.rs`, `src/script.rs`, `src/catalog.rs`) | the community GTAVI-Native-Database by RAGEngineer & Contributors, via SixM | MIT ([NATIVES-LICENSE](vendor/larp-mod-api/NATIVES-LICENSE)) |
| `mods/gta6coop/src/world.rs` (ported, trimmed) | SixM `mods/sixm/src/world.rs`, which includes code from [GotTwoApples](https://github.com/TideOPL/GotTwoApples) by TideOPL | GPL-3.0-or-later |
| The approach in `partner.rs`, `sync.rs` and `crates/coop-net` (own code, after SixM's design) | SixM `puppets.rs`, `walk.rs`, `scene.rs`, `combat.rs`, `crates/larp-net` | GPL-3.0-or-later |
| Protagonist model hashes | SixM `mods/sixm/src/ride.rs` | GPL-3.0-or-later |
| `mods/gta6coop/assets/font_regular.glyphs` (glyphs drawn from the font by `tools/make_phone_font.py`) | [DejaVu Sans](https://dejavu-fonts.github.io/), as matplotlib ships it | Bitstream Vera licence, DejaVu changes public domain ([FONT-LICENSE](mods/gta6coop/assets/FONT-LICENSE)) |
| How `mods/gta6coop/src/host/` finds the game's natives, runs on its script thread and calls them (own code, after its design) | [ViceHook](https://github.com/ACDevkit/vicehook) | MIT, notice below |
| Where in the game the phone's tiles, pictures and texts are, and how they are made, in `mods/gta6coop/src/host/phone/` (own code, from what it worked out) | [VISE](https://github.com/letilav0/VISE) | MIT, notice below |
| How the game's archives and UI files are read, in `mods/gta6coop/src/host/phone/files.rs` and `tools/rpf/` (own code, from what it worked out) | [vicerpf](https://github.com/0x000NULL/vicerpf) | MIT, notice below |

`mods/gta6coop/assets/phone_files.bin` holds no file of the game's: only which parts of three of the player's own to keep, and what is ours in between.

The licence of ViceHook, vicerpf and VISE:

> MIT License
>
> Copyright (c) 2026 Ethan Aldrich (ViceHook, vicerpf)
>
> Copyright (c) 2026 letilav0 (VISE)
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

Wanted Together is independent. It is not affiliated with SixM, Rockstar Games, Take-Two Interactive or FiveM.
