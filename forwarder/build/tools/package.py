"""The release: package.py <version number, e.g. 1>

Builds the Wii and vWii WADs, checks both, and zips each as Wii-ONLY-<ID>-v<N>.zip and vWii-ONLY-<ID>-v<N>.zip,
each holding a <ID>-v<N>/ folder with README.md, LICENSE and that console's WAD.
"""

import os
import subprocess
import sys
import time
import zipfile

sys.path.insert(0, os.path.dirname(__file__))

import build_wad as BW
from config import BUILD, OUT, ROOT, TITLE_ID

# The vWii loader is FIX94's (GPL version 2), so the vWii ZIP's LICENSE carries its license too.
LOADER_LICENSE = os.path.join(BUILD, "licenses", "vwii-loader.txt")


def main(n):
    gpl = open(os.path.join(ROOT, "LICENSE"), "rb").read()
    for console, label in (("wii", "Wii"), ("vwii", "vWii")):
        wad, *_ = BW.build(console)
        r = subprocess.run([sys.executable, os.path.join(os.path.dirname(__file__), "verify_wad.py"), wad],
                           capture_output=True, text=True)
        assert r.returncode == 0, f"{os.path.basename(wad)} fails its checks:\n{r.stdout}"
        license_text = gpl
        if console == "vwii":
            license_text += b"\n\n" + open(LOADER_LICENSE, "rb").read()
        folder = f"{TITLE_ID}-v{n}"
        zpath = os.path.join(OUT, f"{label}-ONLY-{folder}.zip")
        with zipfile.ZipFile(zpath, "w", zipfile.ZIP_DEFLATED) as z:
            d = zipfile.ZipInfo(folder + "/")
            d.external_attr = 0o40755 << 16 | 0x10          # a bare ZipInfo stores mode 000, which unzips unopenable
            z.writestr(d, b"")
            z.write(os.path.join(ROOT, "README.md"), f"{folder}/README.md")
            lic = zipfile.ZipInfo(f"{folder}/LICENSE", time.localtime()[:6])
            lic.external_attr, lic.compress_type = 0o100644 << 16, zipfile.ZIP_DEFLATED
            z.writestr(lic, license_text)
            z.write(wad, f"{folder}/{os.path.basename(wad)}")
        print(f"  {os.path.basename(zpath)}: {os.path.getsize(zpath):,} bytes "
              f"({os.path.basename(wad)} passes its checks)")


if __name__ == "__main__":
    main(sys.argv[1])
