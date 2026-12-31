#!/bin/sh
# Build both SWFii channel WADs from scratch and check them; with a version number (build.sh 1), also the
# release zips. Needs wine (for Benzin), Python 3 and the donor files in donor/ (see BUILDING.md).
set -eu
cd "$(dirname "$0")/.."

if [ ! -x build/.venv/bin/python ]; then
    python3 -m venv build/.venv
    build/.venv/bin/pip install -q Pillow pycryptodome numpy
fi
# an absolute path: Python warns about a venv reached through ".."
PY="$PWD/build/.venv/bin/python"

cd build/tools
"$PY" build_sound.py
"$PY" build_banner.py
"$PY" build_icon.py
if [ $# -gt 0 ]; then
    "$PY" package.py "$1"
    exit
fi
"$PY" build_wad.py
"$PY" build_wad.py --vwii
"$PY" verify_wad.py "../out/SWFii - SWFI [cmyksoda] (Wii).wad"
"$PY" verify_wad.py "../out/SWFii - SWFI [cmyksoda] (vWii).wad"
