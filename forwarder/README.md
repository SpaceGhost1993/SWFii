# SWFii Forwarder Channel

A Wii channel that boots straight into [**SWFii**](https://github.com/SpaceGhost1993/SWFii), a Wii port of [**Ruffle**](https://github.com/ruffle-rs/ruffle), the Flash Player emulator.

## Screenshots

<table>
  <thead>
    <tr>
      <th width="50%">4:3 Icon</th>
      <th width="50%">4:3 Banner</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><img width="100%" alt="channel icon as a 4:3 set shows it" src="preview/icon_4_3.gif" /></td>
      <td><img width="100%" alt="channel banner as a 4:3 set shows it" src="preview/banner_4_3.png" /></td>
    </tr>
  </tbody>
</table>

<table>
  <thead>
    <tr>
      <th width="50%">16:9 Icon</th>
      <th width="50%">16:9 Banner</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><img width="100%" alt="channel icon as a 16:9 set shows it" src="preview/icon_16_9.gif" /></td>
      <td><img width="100%" alt="channel banner as a 16:9 set shows it" src="preview/banner_16_9.png" /></td>
    </tr>
  </tbody>
</table>

## Requirements

- **IOS58** — on an original Wii, update to System Menu 4.3, or use the [IOS58 Installer](https://wiibrew.org/wiki/IOS58_Installer). Wii U's vWii already has its own IOS58; don't use the Wii installer there.
- **SWFii installed to `apps/SWFii/boot.dol`** on SD or USB.

| Title ID | Region | NAND Blocks |
|---|---|---|
| SWFI (0001000153574649) | Free | 13 (Wii), 11 (vWii) |

## Install

> **Install BootMii and/or Priiloader first.** I took time to make sure that this `.wad` is safe, but one should always have protections in place in case of a banner brick.

1. Download the `.zip` for your console from the releases page and extract the `.wad` inside.
2. Install using the WAD manager of your choice.
3. Ensure SWFii is installed to `apps/SWFii/boot.dol` on SD or USB — that exact folder name.

## Uninstall

- Use the WAD manager you used to install the channel to uninstall it, or, delete it from the Wii system settings.

## Repository contents

| path | |
|---|---|
| `audio/` | source for the banner sound, and its loop point |
| `banner/` | the banner's textures: SWFii's logo, the "Powered by Ruffle" badge, the ten game tiles, and the red swirl and backdrop |
| `build/` | the Python toolchain that rebuilds everything |
| `icon/` | the icon's textures: its backdrop, and SWFii's logo on the dot pattern |
| `preview/` | the icon animation as GIFs and the banner as stills, captured on the real Wii Menu |
| `splash/` | forwarder loading screens (4:3 and 16:9) |
| `BUILDING.md` | how to rebuild, and what was changed in the GPL'd components |

<sub><sup>The banner archive still carries a texture called `Dolby_PLII_v7_large`, four by four pixels and fully transparent. It was already blank in the Wii Radio Channel, and it stays because the layout still names it.</sup></sub>

## Credits

### App forwarded to

- [**SWFii**](https://github.com/SpaceGhost1993/SWFii) by **Below Average Gaming**, a Wii port of [**Ruffle**](https://github.com/ruffle-rs/ruffle) by the Ruffle contributors.
- The SWFii and Ruffle logos are their projects' own. The drop shadows on them are mine.

### Channel base

**Wii Radio Channel** — the banner and icon design this channel is built on: *I couldn't find who made it; if it's yours, please open an issue so I can credit you.*

**FCE Ultra GX Channel** — donor for the banner archive, the NAND loader stub and the forwarder; the vWii build takes its NAND loader and forwarder from the **FCE Ultra GX vWii Channel**.

*Two PNG files and the path pointing towards the boot.dol have been changed.*
- **wilsoff**: coding
- **MrNick666**: artwork
- **Tantric**: forwarder and installer
- **svpe** and **megazig**: installer exploit
- **FIX94**, megazig, the TinyLoad authors and dimok: [vWii NAND loader](https://github.com/FIX94/tiny-vwii-nand-loader)

### Game tiles

**Every tile shows the game's name. Most are drawn from the games' own art, taken from their SWF files with JPEXS Free Flash Decompiler; the Fancy Pants Adventures, Happy Wheels and Hungry Blocks tiles were made from pictures of their logos and title art.**

*All games and characters are the intellectual property of their owners: Fireboy and Watergirl of Oslo Albet, Hungry Blocks of The Game Homepage, Duck Life of Wix Games, The Fancy Pants Adventures of Brad Borne, Happy Wheels of Fancy Force, The World's Hardest Game of Snubby Land, Run 2 of Joseph Cloutier, Bloons Tower Defense of Ninja Kiwi, Chronotron of Scarybug Games, and Meat Boy of Edmund McMillen and Jonathan McEntee.*

### Graphics and sound

- The "Powered by" lettering is set in **Russo One**, © 2011-2012 Jovanny Lemonad, under the [SIL Open Font License 1.1](build/fonts/RussoOne-OFL.txt).
- The banner sound is the theme of **Run 2**, a game by **Joseph Cloutier (player_03)**: a one-second fade-in, then sixteen bars from 0:14.8 on repeat.

### Tools used

- **Benzin 2.1.12BETA** by **SquidMan (Alex Marshall)**, **comex** and **megazig**, © 2009 HACKERCHANNEL, for `brlyt`/`brlan` XML round-trips
- **JPEXS Free Flash Decompiler**, for the games' art
- **NumPy**, **Pillow** and **PyCryptodome**, which the Python tools use
- **Dolphin**, for testing on the real Wii Menu
- Everything else is in `build/tools/`: a Python implementation of the WAD container, U8, LZ77, IMD5/IMET, TPL and a DSP ADPCM encoder, carried over from my [VBoy Color GX channel](https://github.com/cmyksoda/vboy-color-gx-forwarder-channel), plus the build for the banner, icon and banner sound, and the checks every WAD has to pass.

## License

The parts of the source code here that are mine — the build toolchain in `build/`, the channel art, and the documentation — are free software under the [GNU General Public License, version 3 or later](LICENSE).

This channel is built out of other people's work, which stays under the licenses it came with:

- the forwarder, NAND loader and banner archive are derived from [FCE Ultra GX](https://github.com/dborth/fceugx), which is GPL
- the vWii build's NAND loader is [FIX94's](https://github.com/FIX94/tiny-vwii-nand-loader), under GPL version 2; its license is also included in the vWii ZIP's `LICENSE`
- the banner and icon layouts and animations come from the Wii Radio Channel, and stay with its maker
- the Russo One font in `build/fonts/` is under the [SIL Open Font License 1.1](build/fonts/RussoOne-OFL.txt), which sits beside it
- the app it launches, [SWFii](https://github.com/SpaceGhost1993/SWFii), is **not** redistributed here

The games' art, the SWFii and Ruffle logos, and the banner music are used for a non-commercial fan project and are not covered by any of the above; they remain the property of their owners.

---

*This project was made with AI assistance. For more information, see [my AI usage statement](https://github.com/cmyksoda/cmyksoda/blob/main/AI_USAGE.md).*
