# Future controls: documentation only

Nothing here is implemented. Mission 28 is read-only: the Wii sends finished files and reads acknowledgements, and no message from the PC can change anything on the Wii.

## Not implemented, and not to be added casually

- Remote GX filter tuning, or AA sample-pattern changes
- Live renderer parameter changes
- Arbitrary memory inspection
- Remote executable upload, DOL replacement or code execution
- Continuous gameplay streaming

The bridge has no authentication. Anyone on the same home network can reach an open receiver, and a future Wii listener would be exposed the same way. That is acceptable for receiving files on a PC, and it is not acceptable for anything that changes the Wii without a person agreeing on the Wii itself.

## What might be safe later, with a strict allowlist

If read-only diagnostics prove reliable on real hardware, a next phase could add **prevalidated presets**:

1. The developer prepares a small preset file on the PC, such as a named copy filter from a fixed list built into the WiiFlash build.
2. The Wii fetches the list only when the user opens a menu for it. It never listens for connections.
3. The Wii shows the preset's name and values, and the user must confirm on the Wii with the controller.
4. The preset is an index into values already compiled in and tested, never free-form numbers or data used as code.
5. It applies between frames, is never saved automatically, and is off after a restart.

Candidates, in order of risk: choosing between known copy filters, turning dither on or off for comparison, and selecting Adaptive Resolution. Each must have its own test on real hardware first.

Never candidates: raw GX register writes, memory reads or writes by address, and anything that loads code.
