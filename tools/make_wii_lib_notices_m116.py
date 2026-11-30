"""WII-LIBRARIES-NOTICES.txt: the notices of every C library linked into boot.dol (link.py), each text VERBATIM.

Sources: the devkitPro install (C:/devkitPro) where the text is there, otherwise the copies in tools/licenses/texts/
(downloaded on 2026-11-29 from the libraries' official repositories; URLs and SHA-256 in tools/licenses/SOURCES.txt).
Fails if any source is missing or if link.py links a library this file does not cover.

Usage: python tools/make_wii_lib_notices_m116.py OUT.txt
"""
import re, sys
from pathlib import Path

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE / 'tools')); import buildenv   # SWFii repo: tool locations
DKP = buildenv.devkitpro()
TX = HERE / 'tools/licenses/texts'
GCC_EXC = buildenv.rust_toolchain() / 'share/doc/rust/licenses/GCC-exception-3.1.txt'
COVERED = {'wiikeyboard', 'wiiuse', 'bte', 'fat', 'ogc', 'm', 'c', 'sysbase', 'gcc'}


def read(p):
    p = Path(p)
    if not p.is_file():
        sys.exit(f'missing notice source: {p}')
    return p.read_text(encoding='utf-8')


def leading_comment(p, end):
    """The file's leading licence comment, verbatim (from line 1 up to and including the line containing `end`)."""
    out = []
    for ln in read(p).splitlines():
        out.append(ln)
        if end in ln and len(out) > 1:
            return '\n'.join(out)
    sys.exit(f'no leading comment in {p}')


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    libs = set(re.findall(r"'-l([A-Za-z0-9_]+)'", read(HERE / 'link.py')))
    if libs - COVERED:
        sys.exit(f'link.py links libraries without a notice here: {sorted(libs - COVERED)}')
    S = [
        ('libogc 3.1.0 (-logc): Wii system library (threads, video, audio, IOS, GX)',
         'C:/devkitPro/libogc/LICENSE (identical to libogc v3.1.0 LICENSE on GitHub)',
         read(DKP / 'libogc/LICENSE')),
        ('libwiiuse (-lwiiuse): Wii Remote support, part of libogc',
         'C:/devkitPro/libogc/include/wiiuse/wpad.h (licence header) and libogc v3.1.0 wiiuse/license_libogc.txt '
         '(https://github.com/devkitPro/libogc/blob/v3.1.0/wiiuse/license_libogc.txt). The wiiuse licence is the GNU GPL '
         'v3 WITH the linking exception in its section 18: linking it into a program is allowed and the program may be '
         'distributed under terms of the distributor\'s choice. The unmodified source is libogc v3.1.0 on GitHub.',
         leading_comment(DKP / 'libogc/include/wiiuse/wpad.h', '---*/') + '\n\n' + read(TX / 'libogc-3.1.0-wiiuse-license_libogc.txt')),
        ('libbte (-lbte): Bluetooth stack (lwBT), part of libogc',
         'C:/devkitPro/libogc/include/bte/bd_addr.h (licence header; the same notice heads the lwBT sources hci.c, '
         'l2cap.c and others in libogc)',
         leading_comment(DKP / 'libogc/include/bte/bd_addr.h', '*/')),
        ('libfat (-lfat) = devkitPro libdvm 2.1.0 with FatFs R0.15a: SD card file system',
         'Copyright line: C:/devkitPro/libogc/include/fat.h and dvm.h (SPDX headers: ZPL-2.1, "Copyright fincs, '
         'devkitPro"). Licence text: libdvm v2.1.0 COPYING (https://github.com/devkitPro/libdvm/blob/v2.1.0/COPYING). '
         'FatFs notice: devkitPro/fatfs-mod source/ff.c (branch dkp-mods, commit 6d3e8f89), verbatim header.',
         'Copyright fincs, devkitPro\n\n' + read(TX / 'libdvm-2.1.0-COPYING') + '\n\nFatFs (included in libfat):\n\n'
         + read(TX / 'fatfs-R0.15a-ff.c-header.txt')),
        ('libwiikeyboard (-lwiikeyboard): USB keyboard support, part of libogc',
         'assets/LIBWIIKEYBOARD-NOTICES.txt (shipped before as LIBWIIKEYBOARD-NOTICES.txt; unchanged)',
         read(HERE / 'assets/LIBWIIKEYBOARD-NOTICES.txt')),
        ('newlib C library (-lc, -lm) from devkitPPC',
         'COPYING.NEWLIB of devkitPro\'s newlib (https://github.com/devkitPro/newlib, branch devkitPPC). Not in the '
         'devkitPro install, downloaded 2026-11-29.',
         read(TX / 'newlib-COPYING.NEWLIB')),
        ('libsysbase (-lsysbase): devkitPro system-call layer, in newlib\'s libgloss',
         'COPYING.LIBGLOSS of devkitPro\'s newlib (https://github.com/devkitPro/newlib, branch devkitPPC). Not in the '
         'devkitPro install, downloaded 2026-11-29.',
         read(TX / 'newlib-COPYING.LIBGLOSS')),
        ('libgcc (-lgcc): GCC 16.1.0 runtime support routines from devkitPPC',
         'Licence: GPL-3.0-or-later WITH GCC-exception-3.1. The GCC Runtime Library Exception allows these routines in '
         'any program with no obligations for the program. Exception text: the Rust toolchain\'s licences folder '
         '(GCC-exception-3.1.txt, the standard SPDX text), included for completeness.',
         read(GCC_EXC)),
    ]
    W = '=' * 100
    out = ['SWFii - NOTICES OF THE WII C LIBRARIES LINKED INTO boot.dol', W,
           'boot.dol is linked (see link.py) with the following devkitPro / devkitPPC libraries, all unmodified. Each',
           'library\'s copyright notice and licence is reproduced below in full, as published by the library.',
           'Generated by tools/make_wii_lib_notices_m116.py.', '', 'Contents:']
    out += [f'  {i}. {t}' for i, (t, _, _) in enumerate(S, 1)]
    for i, (t, src, text) in enumerate(S, 1):
        out += ['', W, f'{i}. {t}', W, f'Source of this text: {src}', '', text.rstrip()]
    Path(sys.argv[1]).write_text('\n'.join(out) + '\n', encoding='utf-8', newline='\n')
    print(f'{len(S)} libraries; link.py libraries {sorted(libs)} all covered; {Path(sys.argv[1]).stat().st_size} bytes')


if __name__ == '__main__':
    main()
