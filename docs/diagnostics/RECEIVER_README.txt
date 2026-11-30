WiiFlash Diagnostic Bridge receiver

What it does
  Waits for WiiFlash on your home network and saves each finished diagnostic session in its own folder.
  It needs Python 3 and nothing else. It only receives files. It cannot control the Wii, and it runs nothing it receives.

Start it
  python wiiflash_receiver.py

  It prints the address to put in bridge.ini, and where it saves files. Stop it with Ctrl+C.

Options
  --bind ADDRESS       Listen on this address, if it picked the wrong network adapter
  --port NUMBER        Default 47128. If you change it, change port= in bridge.ini too
  --out FOLDER         Where to save. Default: a "sessions" folder next to this script
  --max-total-mb N     Stop accepting when the folder reaches this size. Default 2048
  --idle-timeout S     Drop a silent connection after this long. Default 20
  --total-timeout S    Longest one session may take. Default 180
  --keep-rejected      For debugging: save a message that fails its checksum as rejected_message.bin in the session folder. Off by default

Convert a screenshot from the SD card, with no network
  python wfb_to_png.py X:\wiiflash\diagnostics\session_0001\framebuffer.wfb -o screenshot.png
  (X: = your SD card's drive letter; on the card the folder is SD:/wiiflash/diagnostics/session_0001.)
  wfb_to_png.py must be in the same folder as wiiflash_receiver.py, because it uses the same decoder.

Try it without a Wii
  In one window:     python wiiflash_receiver.py --bind 127.0.0.1
  In a second one:   python mock_wii_sender.py --host 127.0.0.1
  You should get a new session folder with a colour-bar framebuffer.png. This tests only your PC. It says nothing about the Wii or your network.

What it refuses
  Public network addresses. Connections from outside private address ranges. Any message that is too large, out of order, or fails its checksum.
  File names: the Wii sends a file number from a fixed list, so it cannot choose a path.

The receiver never changes Windows Firewall. Do not set up port forwarding on your router: this must never be reachable from the internet.

Safety note
  There is no password. Any device on your home network can send it a session, up to the limits in DIAGNOSTIC_FORMAT.md. Only run it while you are using it, and only on a network you trust.

Full steps for a first-time setup are in SETUP_GUIDE.txt.
