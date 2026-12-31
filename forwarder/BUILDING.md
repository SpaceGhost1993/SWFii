# SWFii — Wii forwarder channel

Builds two channels that boot `sd:/apps/SWFii/boot.dol` (or the same path on USB):

- `SWFii - SWFI [cmyksoda] (Wii).wad`, for an original Wii
- `SWFii - SWFI [cmyksoda] (vWii).wad`, for a Wii U's vWii

and the release zips `Wii-ONLY-SWFI-v<N>.zip` / `vWii-ONLY-SWFI-v<N>.zip`, each a `SWFI-v<N>/` folder with
README.md, LICENSE and that console's WAD. The names come from `TITLE`/`TITLE_ID`/`USERNAME` in
`build/tools/config.py`.

```
./build/build.sh        # both WADs, each checked by verify_wad.py
./build/build.sh 1      # the same, plus the v1 release zips
```

Both write to `build/out/`: first `sound.bin`, `banner.bin` and `icon.bin`, then the WADs. `package.py` (run by
`build.sh 1`) refuses to zip a WAD that fails its checks. The vWii zip's `LICENSE` also carries the vWii loader's
license, from `build/licenses/vwii-loader.txt`. Needs `wine` (for Benzin) and Python 3; `build.sh` makes the
venv in `build/.venv` on its first run:

```
python3 -m venv build/.venv
build/.venv/bin/pip install Pillow pycryptodome numpy
```

> **The build will not run as-is from a fresh clone.** Four third-party inputs are deliberately not
> redistributed here. All have fixed homes inside the project, so nothing needs repointing:
>
> - `donor/FCE Ultra GX - FCEU [Tantric].wad`, the Wii channel this one is derived from, from the
>   [FCE Ultra GX](https://github.com/dborth/fceugx) channel installer.
> - `donor/FCE Ultra GX vWii - FCEU [Tantric].wad`, the vWii channel. Tantric ships it only inside his vWii
>   channel installer (`FCEUltraGX-vWii-Channel-Installer.zip`, FCE Ultra GX 4.0.3); my
>   [VBoy Color GX channel](https://github.com/cmyksoda/vboy-color-gx-forwarder-channel/blob/main/BUILDING.md#getting-the-vwii-donor)
>   has the tool that pulls it out.
> - `donor/WiiRadioBNS-RADI.wad`, the Wii Radio Channel (title ID `RADI`), whose banner and icon this channel
>   edits. I don't know of an official download; the SHA-1 below identifies the copy the release was built from.
> - `build/tools/benzin/BENZIN.EXE` and its `CYGWIN1.DLL`, for the `brlyt`/`brlan` XML round-trips. A Windows
>   binary that runs under plain `wine`.
>
> The donor WADs stay out because a fakesigned channel carries Nintendo's certificate chain and a ticket, which
> is a different matter from shipping GPL'd source. These are the copies the release was built from:
>
> | file | SHA-1 |
> |---|---|
> | `FCE Ultra GX - FCEU [Tantric].wad` | `4815e6af39e6f253ec54f177521784cede55855d` |
> | `FCE Ultra GX vWii - FCEU [Tantric].wad` | `96a8e142cf0ddb12dbbd5be4e313e95767be0e1f` |
> | `WiiRadioBNS-RADI.wad` | `c8ec3a8e947f807b8c3313facfb04c5599098ed0` |

## What goes on the SD card

```
sd:/apps/SWFii/boot.dol    <- SWFii itself
```

The channel passes no arguments, so SWFii starts as it would from the Homebrew Channel, and any build of it
dropped in as `boot.dol` is picked up without rebuilding the channel.

## Channel properties

```
Title ID     00010001-SWFI
Name         SWFii (all ten languages)
Boot IOS     58
Region       Free
NAND blocks  13 (Wii), 11 (vWii)
Looks for    apps/SWFii/boot.dol   on SD or USB
```

NAND blocks are the decrypted contents' total size over 128 KiB, rounded up. The vWii build is two blocks
smaller because the vWii donor's NAND loader and forwarder are smaller.

## Wii and vWii

Tantric's Wii forwarder can't boot on a Wii U's vWii: the channel installs and its banner plays, but Start gives
a black screen. His vWii channel is a separate build that starts fine there. So the two WADs share content 0
(the banner archive: icon, banner and sound) and the title ID, and take contents 1 and 2 (the NAND loader and the
forwarder) from the matching donor. `build_wad.py --vwii` picks the vWii donor.

## Changes made to the forwarder

The forwarder is Tantric's DOL with **three in-place data edits and no code touched**. `verify_wad.py` checks
that the whole `.text` section is byte-identical to his.

| what | Wii forwarder | vWii forwarder |
|---|---|---|
| 4:3 splash PNG | `0x081700`, 165,683 bytes of room | `0x056C00`, 165,683 bytes of room |
| 16:9 splash PNG | `0x0A9E40`, 157,270 bytes of room | `0x07F340`, 157,270 bytes of room |
| app path string | `0x0D3694` | `0x0A849C` |
| `.text` (untouched) | 529,888 bytes | 355,072 bytes |

`build_wad.splash_slots()` finds the two splash PNGs (the first two 640×480 RGB PNGs in the forwarder) and
`build_wad.py` finds the path string by searching for `%s:/apps/fceugx/boot.dol`, so neither offset is
hardcoded. `%s:/apps/SWFii/boot.dol` is shorter than the original and overwrites it in place; the rest of its
slot is zeroed.

### Splashes

Both put SWFii's logo on its own brushed-metal background, widened to fill the screen. They must stay
**colortype 2 RGB** (Tantric's PNGU decoder rejects palette PNGs) and fit their slot, which is zero-padded after
`IEND`: the 4:3 splash is 132,348 bytes and the 16:9 one 108,628.

The **16:9 splash** is the wide picture squeezed to 640 pixels, because the Wii stretches its 640×480 picture to
fill a widescreen set.

## Banner sound

`sound.bin` is a looping **mono BNS at 22,050 Hz**, built by `build_sound.py` from `audio/banner.wav`: one
second of fade-in, then sixteen bars of the Run 2 theme (135 bpm, from 0:14.794) that loop. `audio/banner.json`
holds the loop start, sample 22,050.

- **The fade-in lasts one second, as long as the banner's Start animation** once `build_banner.py` slows it to
  half speed, so the logo and the music reach full together.
- **The loop starts on a 14-sample ADPCM frame**, and the loop's bar length was measured from the drum hits
  (135.0004 bpm), so the seam lands just before a downbeat.
- **INFO stores the loop's predictor and history** (the decoded samples just before the loop start), so the DSP
  resumes each pass exactly as the first pass decoded it.
- **The loop end is the last sample played, not a count.** In a recording of the real Wii Menu (Dolphin's audio
  dump), a BNS whose loop-end field held the sample count played one sample too many on every pass.
- **The last ADPCM frame is padded with the loop's opening**, not zeros, so a player that reads one sample past
  the end still plays the song.

The BNS is 371,136 bytes. It stays at the 22,050 Hz of the Wii Radio Channel's own banner sound.

## The banner

The layout and both animations are the Wii Radio Channel's. `build_banner.py` edits them through Benzin's XML
rather than rebuilding them, so every pane, material and section the System Menu expects is still where it was.

- **Three panes change size.** `bg` widens to 880×480 so it covers a 16:9 set (the Menu shows 832 units there).
  `Picture_01`, under `Null_00` at scale 0.9, takes the shape of SWFii's logo with its drop shadow (289.3×203.4
  units), shifted so the shadow reaches right and down without moving the mark. `m_hudson`, which held the
  SHOUTcast badge, takes the "Powered by Ruffle" badge at 170×78, moved to (94, −17), clear of the Menu frame's
  rounded corner.
- **Textures replaced:** `bn_bg` (the backdrop), `bann_00` (the swirl), `bann_01_eu` (the logo, RGBA8),
  `HUDSONCI_us` (the badge) and `m01` to `m10` (the tiles), all RGB5A3 except the logo. The four textures that
  were already blank in Wii Radio's banner (`bann_00_eu`, `bann_02_eu`, `Dolby_PLII_v7_large`, `moji_eu`) become
  4×4 transparent stubs that keep their names.
- **`banner_Loop` is untouched:** a 1,000-frame loop in which the ring `n02` turns once while each tile turns once
  the other way, so the games stay upright, the swirl turns, and the tiles pulse in turn.
- **`banner_Start` runs at half speed**, to match the sound's fade-in: its frame count goes from 31 to 61, which
  is 60 frames from the first key to the last, one second.

The tiles, in slot order (`m01` to `m10`): Fireboy and Watergirl, Hungry Blocks, Duck Life, The Fancy Pants
Adventures, Happy Wheels, The World's Hardest Game, Run 2, Bloons Tower Defense, Chronotron and Meat Boy. Each is a
128×128 texture in the shape of Wii Radio's tiles: a rounded square with a pale rim and a fading reflection.

The red is a hue, saturation and value move of every blue pixel in Wii Radio's textures, toward the red of
SWFii's logo. The PNGs in `banner/` and `icon/` are the finished textures; the build only converts them to TPL.

## The icon

`build_icon.py` keeps the Wii Radio Channel's icon layout and its 200-frame loop, in which the logo bobs between 3
units below its place and 3 above, and replaces its two textures: `back` (the backdrop) and `title` (SWFii's logo,
with its drop shadow, on the red dot pattern).

## Sizes

The icon is 67,232 bytes uncompressed, 66% of the System Menu's 102,400-byte cap. The banner is 672,960 bytes
uncompressed.

## Previews

`preview/` holds captures of the real Wii Menu in Dolphin, the same way as my VBoy Color GX channel's: the
banner open in 4:3 (640×480) and 16:9 (836×456), and the icon as a GIF of one exact 200-frame loop of its tile
on the channel grid, every fifth Menu frame. The capture tool isn't part of this repository.

## Verification

Run `verify_wad.py <wad>` before installing anything (`build.sh` and `package.py` do). It checks:
- the certificate chain;
- every content's SHA-1 against the TMD;
- both fakesignatures, and TMD `0x19A` left zero;
- IOS58, and the title ID against system channels and known homebrew channels;
- that content 1 is the donor's untouched NAND loader (Wii or vWii);
- that the forwarder differs from Tantric's only in its splash slots and boot path, and that its `.text` is
  untouched;
- both splash slots;
- the IMET MD5, sizes and name;
- that the icon is under the Menu's cap;
- that the icon, banner and sound are exactly what the build scripts wrote, and that the sound loops from an
  ADPCM frame.

## Assets

| path | used for |
|---|---|
| `banner/logo.png` | SWFii's logo with its drop shadow, 292×206 |
| `banner/badge.png` | the "Powered by Ruffle" badge |
| `banner/swirl.png`, `banner/bn_bg.png` | the red swirl and backdrop |
| `banner/tiles/` | the ten game tiles, named by ring slot |
| `icon/back.png`, `icon/title.png` | the icon's backdrop, and SWFii's logo on the dot pattern |
| `splash/` | both splash screens |
| `audio/banner.wav`, `audio/banner.json` | the banner song and its loop start |
| `build/fonts/RussoOne-Regular.ttf` | the badge's "Powered by" lettering, under the SIL Open Font License (`RussoOne-OFL.txt`) |
| `build/licenses/vwii-loader.txt` | the vWii loader's license, added to the vWii zip's `LICENSE` |

#### AI Disclosure

The entirety of *this* `.md` file was generated using Claude Code.
