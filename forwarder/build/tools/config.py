"""Shared configuration: paths, the donors and the channel's identity."""

import os
import subprocess

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
BUILD = os.path.join(ROOT, "build")
OUT = os.path.join(BUILD, "out")
BENZIN = os.path.join(BUILD, "tools", "benzin")
LAYOUT_DONOR = os.path.join(ROOT, "donor", "WiiRadioBNS-RADI.wad")
CHANNEL_DONORS = {
    "wii": os.path.join(ROOT, "donor", "FCE Ultra GX - FCEU [Tantric].wad"),
    "vwii": os.path.join(ROOT, "donor", "FCE Ultra GX vWii - FCEU [Tantric].wad"),
}

TITLE = "SWFii"
TITLE_ID = "SWFI"
BOOT_PATH = b"%s:/apps/SWFii/boot.dol"
USERNAME = "cmyksoda"

ICON_CAP = 102_400               # the System Menu's limit for icon.bin, uncompressed


def benzin(*args):
    """Run Benzin under wine. 'r' rips a binary to XML, 'm' makes it back."""
    r = subprocess.run(["wine", "BENZIN.EXE", *args], cwd=BENZIN,
                       capture_output=True, env={**os.environ, "WINEDEBUG": "-all"})
    out = (r.stdout + r.stderr).decode(errors="replace")
    if "Couldn't" in out or r.returncode != 0:
        raise RuntimeError(f"benzin {args}: {out}")
    return out
