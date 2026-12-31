# Changelog

All notable changes to SWFii, newest first (from `wiiflash/CHANGES.txt` of the release packages).
Rollback switches named here are empty files in `SD:/wiiflash/`; see [docs/rollback-switches.md](docs/rollback-switches.md).

## beta 1.56

- Public release: the first one since beta 1.18. It contains everything listed below down to beta 1.19; the versions in between were test builds that were not published.
- The project owner played this version on a real Wii: most of the games tried work well, Run 3 is still slow, and Super Mario 63 still gets choppy in some places. The measurements named below come from a computer or an emulator.
- Automatic diagnostic files are off in this public build (Developer Settings > Diagnostics > "Automatic diagnostics"). Everything you start yourself still works: Record Performance, Measure Gameplay and Export Diagnostic Bundle.
- Run 3 (crash in level 10, "20480 bytes"): the list of triangles for a line of text needed one piece of free memory. When there is none, the text is now drawn from its original outlines, with the same picture.
- Run 3 and other ActionScript 3 games: functions and classes take less memory. A function's "prototype" object is only made when the game asks for it, and the name tables of classes are stored without gaps.
- The program and the embedded files of an ActionScript 3 game stay compressed in memory while they are not needed (Run 3: about 2 MB less).
- 3D games such as Run 3: a drawn background that is not shown for a while is kept compressed (no loss), and its memory goes to the next one. Before, there was sometimes no room for a new background: the stars behind the tunnel were missing, and SWFii asked for the memory again in every picture. The triangles of a 3D picture are kept in small pieces of memory.
- ActionScript 3 speed: loops that turn only a few times are now also translated to machine code, and compiled loops call functions and read class variables without leaving it.
- Super Mario 63 (Bob-omb Battlefield became slow after a while): animations with round colour gradients filled the memory with one texture per picture. When a request was then refused, SWFii threw away the shapes and the prepared ActionScript it needed again at once, about every 7 seconds. These textures are now limited when memory gets short, and making one takes less work. The picture is the same.
- Long texts, text replacement, and ActionScript 3 objects with thousands of entries no longer stop SWFii when a large piece of memory is missing: they use a smaller piece, or the game gets Flash's own "out of memory" error.
- When the memory is full, SWFii no longer asks for it thousands of times in vain.
- After a crash, the report is written in smaller steps, and it says when it could not be saved.
- The diagnostic bundle begins with a list of its files: which SWFii version and which game each one is from, and what is missing.
- Developer Settings > Performance > "Mission 156 changes" = Off goes back to beta 1.55.2 for these, except the corrected crashes.

## beta 1.55.2

- Physical Wii tester build (complete SD installation) about memory during long games. Tested on a computer and in an emulator, not yet on a Wii.
- Run 3 (crash after several minutes, "22256 bytes"): sorting a long list needed one large piece of free memory. When there is none, the list is now sorted in small pieces, with the same result. Lists and arrays that grow, are joined or are cut can no longer stop SWFii in the usual cases: the game gets Flash's own "out of memory" error instead.
- Fancy Pants Adventure World 2 (no ground beneath and beside the cannon in the third level): that part of the ground is a picture of 1204 x 208 pixels. When its texture did not fit in one piece, it was not drawn at all. Pictures of every size can now be drawn from small tiles.
- Large level pictures (Fancy Pants Adventure World 2) are kept in squares of 256 x 256 pixels. When there was no free piece of memory large enough for a square, it was shown blurred or not at all. It is now shown from smaller pieces, with exactly the same pixels.
- Of such a large picture, only the squares that are on the screen now use texture memory. Before, squares far outside the screen could use all of it, and the ground that is on the screen was then blurred or missing.
- Drawing a detailed shape into a large picture no longer fails when its list of parts, or the stored form of a square, does not fit in one piece of memory.
- 3D games: a picture that is loaded into a 3D texture no longer needs one large piece of memory when there is none. If its texture is refused, SWFii frees textures that are not in use and tries again (before, it stayed invisible).
- 3D games: very large pictures with soft edges use half the memory (Run 3: 2 MB less). Their colours are rounded slightly.
- Saving in ActionScript 3 games (ByteArray.compress) no longer needs a 32 KB piece of memory; when memory is short, the data is stored uncompressed, which every Flash program can read.
- More places where refused memory ended SWFii now go on in smaller pieces, try again later, or give the game Flash's error: the memory cleaner's own work list, a frame's list of drawing commands, PNG pictures, large ActionScript 3 methods and classes, long texts, and lists of 3D triangles.
- Exports have a new line that counts only the current game (most memory used, least left, first refused request).
- ActionScript 3 classes share the parts of their method tables that are the same as in their parent class.
- Memory cleaning in ActionScript 3 games is less frequent while several megabytes are still free.
- ActionScript 3 loops that cannot be compiled are remembered as such. Two of them could make SWFii forget each other, and it then tried to compile them thousands of times. Whether that happened depended on memory addresses.
- Developer Settings > Performance > "Mission 155.2 changes" = Off goes back to beta 1.55.1 for these.

## beta 1.55.1

- Physical Wii tester build (complete SD installation) about stability: restarts between games, memory after ActionScript 3 games, and the slow second level of Super Mario Crossover. Tested on a computer and in an emulator, not yet on a Wii.
- Restarting SWFii between games (black screen, or back to the Wii Menu, with beta 1.55): SWFii left two connections to the console's system software open when it started itself again, which can confuse the new start. They are now closed first, as other homebrew programs do, and the reloaded system software is tested before SWFii goes on.
- If a restart still gets stuck, a text says where after 10 to 45 seconds (before, nothing could be shown that early), and SWFii goes back to the Homebrew Channel by itself. The next start keeps a report of it.
- Restarts are needed much less often: a game's small memory blocks now have their own place. Before, a few short texts of SWFii written during a game kept 10 to 30 MB of its memory in pieces after it was closed.
- Super Mario Crossover, World 1-2: at every jump to another animation frame SWFii looked at all objects the game had taken off the screen (about 1,500, three times). It now knows which of them have something to do.
- Names of animation frames that ActionScript 3 games read again and again are kept once instead of once per object (about 36,000 per level in Super Mario Crossover).
- ActionScript 3 loops over many objects (World 1-2 checks all of its ground blocks for every moving character) take fewer steps: a function that only returns a value of its object is read directly, objects from a typed list are not checked again, and "not ... or ..." conditions are one step.
- The game list tries again when the theme picture cannot be read, says why it is missing, and never forgets your choice.
- New: Diagnostics > "Export Diagnostic Bundle" (HOME menu in a game), also in the game list under Settings > 2: Developer Settings. It copies all logs, reports and saved exports into one file, SD:/SWFii_Diagnostic_Bundle.txt. Nothing is changed or deleted, and it never runs by itself.
- ActionScript 3 loop code: a check before a loop is translated could read memory that was already given back.
- Developer Settings > Performance > "Mission 155.1 changes" = Off goes back to beta 1.55 for the restart, the memory pages, the object walk and the ActionScript 3 steps.

## beta 1.55

- Physical Wii tester build (complete SD installation) about the speed of ActionScript 3 games, tested mainly with Super Mario Crossover and Run 3. Tested on a computer and in an emulator, not yet on a Wii.
- Frames cost less when little changes: SWFii no longer visits every object on the stage at every frame step, and no longer makes events that no part of the game listens to.
- ActionScript 3 runs faster: small functions and simple built-in functions (such as reading x, y or width) are called with much less preparation. Common sequences ("and"/"or" conditions, "for each" loops, "is" tests) are one step instead of several. Type checks are remembered.
- Number conversions, Math.floor, Math.round and the remainder (%) use exact short calculations. These also help ActionScript 1 and 2 games.
- Long ActionScript 3 loops now run as Wii machine code. A self-test runs first on your console; if one result differs, the loops stay in the interpreter. Developer Settings > Performance > "ActionScript 3 loop code".
- 3D shaders now run as Wii machine code by default. Each shader is first compared with the interpreter, bit for bit, on your console, and only used if they agree. Developer Settings > Performance > "Stage3D shader code".
- 3D models: SWFii only stores the values a shader really uses, and simple shaders are worked out once per model.
- Games that fill the memory (such as Run 3): cleaning the memory now starts earlier and works in many short steps, so the game is stopped for a long moment less often. It also reads ahead, and waits longer when the last one freed very little.
- "Restart Game" and "Change start file" now check the memory first, as starting from the list does. Before, a game could start again with less than half of the memory it had the first time.
- Diagnostics: Measure Gameplay shows the game's own work inside the picture step ("Event.RENDER") on its own line.
- Developer Settings > Performance > "Mission 155 changes" = Off goes back to beta 1.54 (the exact number calculations stay on).

## beta 1.54

- Physical Wii tester build (complete SD installation), again dedicated to Fancy Pants Adventure World 2: the first bonus room that took about 84 seconds to load on a Wii with beta 1.53. Not yet tested on a Wii.
- The cause: the game draws the whole room into three very large pictures, and SWFii draws those in pieces. Since beta 1.52 a list says which shapes touch which piece, but that list had a size limit and this room was above it, so most shapes were worked through again for every piece. The list now has no such limit (its memory stays bounded).
- One-colour, gradient and bitmap triangles of such pictures use shorter calculations with the same results. All pictures compared on the computer are identical to beta 1.53.
- Cutting shapes into triangles is faster: edges that clearly lie left or right of a point skip the exact calculation. The triangles are the same (60,000 random shapes compared).
- Square roots (used when curves are split into lines) use the Wii processor's own estimate instruction, with the same results as before.
- When memory is very short while a level picture is drawn, the last attempt to finish a shape frees its unfinished copy first and uses smaller pieces. This leaves fewer pictures with a part missing (seen on the computer model, also with beta 1.53; never reported on a Wii), but it can still happen when the memory is completely full.
- Diagnostics: the slowest drawings of the last loading are listed with their size and where the time went.
- Developer Settings > Performance > "Mission 154 changes" = Off goes back to beta 1.53's drawing.

## beta 1.53

- Physical Wii tester build (complete SD installation), again dedicated to Fancy Pants Adventure World 2: the crash "OUT OF MEMORY 4 KiB" on entering a bonus area. Tested on a computer and on a computer model of the Wii's memory, not yet on a Wii.
- The crash: a small working block for a level shape was needed while the normal memory was split into thousands of tiny pieces. About 15 MB were free in the graphics memory area, but small requests could only use 2 MB of it. Small requests can now borrow up to 12 MB of its free gaps when the normal memory has nothing left, and give it all back.
- A second crash was found the same way (beta 1.52 on the memory model, in the 8th bonus area visit): two buffers for a level picture were requested and thrown away again for every window that was drawn. They are no longer made.
- Building large shapes no longer needs any long block: working lists are made of 4 KB pieces that are reused. The largest shape of the game (116,971 triangles) needed a 400 KB block before; its largest block is now 6 KB. A shape that cannot get memory is reported as incomplete and tried again, never shown with missing parts as if it were complete.
- Fewer places can end the program when memory is refused: the queue of ActionScript actions, the MP3 frame buffer, the lists of drawn shapes, and the split of large meshes.
- Automatic restart: after a storage step was abandoned, SWFii no longer touches that device again, and the memory for the restart's helper threads is taken before the first step. Whether this was the freeze seen on a Wii is not known.
- Diagnostics: a crash during loading now shows how long the loading had run and where the time went; the borrowed memory is shown; the times in the loading line no longer include the quiet seconds after the load.
- Developer Settings > Performance > "Mission 153 changes" = Off brings back the 2 MB limit of beta 1.52.

## beta 1.52

- Physical Wii tester build (complete SD installation), again dedicated to Fancy Pants Adventure World 2: loading time, dark levels after bonus areas, and the freeze when SWFii restarts itself. "Mission 152 changes" = Off in Developer Settings goes back to beta 1.51.1 behaviour. Tested on a computer and in the Dolphin emulator, not yet on a Wii.
- Much faster level loading (measured on a computer: about 9 tenths less work for level 1 and level 2 of Fancy Pants Adventure World 2, with identical pictures). The game draws every level into very large pictures, and SWFii used to go through all shapes of the level again for each of up to 72 pieces. Now each piece only handles the shapes that touch it, one-colour, gradient and bitmap fills are done row by row, and untouched pieces are left alone. The time on a Wii is not known yet.
- Dark level after a bonus area: the cause was found and fixed on the computer model of the Wii's memory. The level's sky picture (720 x 480) needed one free block of 1.4 MB to be drawn; after a bonus area only smaller blocks were left and the drawing was silently skipped. It is now drawn in small windows directly into the picture. Drawings that are skipped for any reason are now counted in the diagnostics.
- Missing parts of a level (for example grass or a tree trunk): a long outline needed working blocks of 32 to 56 KiB, and was left out when free memory was split into smaller pieces, although megabytes were free. The blocks are now 4 to 7 KiB. Also, a shape that could not get memory was only completed a moment later, but a level picture is drawn once and kept the gap. Such a shape is now completed before the picture is drawn, if memory can be found for it.
- Automatic restart: every step of the restart (network, keyboard, Wii Remotes, SD, USB, graphics, IOS) now has a time limit. A step that never answers is abandoned and the restart goes on; if the console's IOS itself does not answer, a readable message says so instead of a black screen. Sound is stopped before the first of these steps. Which step froze on the Wii is not known yet: the restart log now records the time of each step.
- More memory between games: small permanent values that were created in the middle of a game stayed there and split the free memory. They now have a fixed place. (This change is not covered by the "Mission 152 changes" switch.)
- New in the session log (diagnostics, on in tester builds, off in public builds): one line for each long loading phase with its length and where the time went.

## beta 1.51.1

- Physical Wii tester build (complete SD installation), a revision of beta 1.51 dedicated to Fancy Pants Adventure World 2. "Mission 151 changes" = Off in Developer Settings still behaves like beta 1.50 (it also turns off the change below). Not yet tested on a Wii.
- Fancy Pants Adventure World 2 dark level 2, fixed in testing on a computer (not yet on a Wii): a large BitmapData that is still empty no longer needs a 1.9 MB picture in one piece. It is kept as full-resolution pieces (cells) from the start, so its drawings no longer fail when free memory is split into smaller blocks. On a computer model of the Wii's memory, level 2 now starts with no refused memory and looks exactly like the reference (beta 1.51: 34 refusals and a missing background layer). A drawing that still cannot get memory is retried once after freeing memory, and if it still fails it is counted ("draws lost") instead of being skipped silently; the bitmap then stays unchanged.
- Faster level building: no downscaled copy of each level picture is computed after every drawing any more.
- Drawing a BitmapData into itself is now exact for large bitmaps.
- When memory is short, a large picture is used without its optional full-resolution copy instead of depending on a memory clean-up (seen on the computer memory model while level 3 of Fancy Pants Adventure World 2 loads).
- A BitmapData.draw into part of a bitmap no longer ends the program with a memory error when its temporary drawing memory cannot be found (seen on the computer memory model in Fancy Pants Adventure World 2, about 2 MB): the draw now takes the same controlled path as other refused draws (freeing memory, one retry, then counted as lost).
- Full-resolution pieces of large pictures no longer take memory that the rest of the game needs (counted until the next memory check; after a refusal the picture is shown at half resolution for a moment). On the computer memory model, later visits of Fancy Pants Adventure World 2 level 2 no longer have black backgrounds.
- A picture up to 1024 pixels a side that cannot get one block of memory is kept in full-resolution pieces instead of not being shown (computer memory model: the sky and player at the start of Fancy Pants Adventure World 2 level 3).

## beta 1.51

- Physical Wii tester build (complete SD installation). "Mission 151 changes" = Off in Developer Settings behaves like beta 1.50. Beta 1.50 was not tested on a Wii; its changes (faster BitmapData.draw, memory recovery after Super Smash Flash, bounded warning texts) are included unchanged.
- Fancy Pants Adventure World 2 level 2 darkness, cause found (not yet fixed on a Wii): the game builds its level pictures with BitmapData.draw into new 2880 x 1501 bitmaps and removes the drawn clips right after. When a bitmap could not get its 1.9 MB picture memory in one piece, the draw was not done and that part of the level stayed black. The memory of the previous level's pictures comes free only when unused objects are collected; after such a refusal SWFii now collects after 4 frames instead of 30, so the next pictures should find the memory. Please report whether level 2 still looks dark (with a diagnostics export taken in level 2).

## beta 1.50

- Physical Wii tester build, now again as a complete SD installation (themes, controller mapping pictures, licences, both forwarder channels beside it). "Mission 150 changes" = Off in Developer Settings behaves like beta 1.49.
- BitmapData.draw: a whole-pixel move of one bitmap onto another (up to 1024 pixels a side) is copied directly instead of being drawn again pixel by pixel (Plants vs. Zombies menu, about 38 such draws per frame: on PC the draw time fell from 21.0 s to 1.5 s over the same 900 frames, with identical pictures). Not yet measured on a Wii.
- One-colour shapes drawn into large bitmaps are drawn faster, with byte-identical pixels (PC: about a quarter less draw time in a test that copies the Fancy Pants Adventure World 2 level-picture pattern).
- Memory between games: the Nellymoser sound decoder's tables are made when SWFii starts. In 1.49 they were made in the middle of the first game with such sounds (Super Smash Flash) and stayed there, so only about half of the memory came back for the next game (PC model: 19.9 MB instead of 53.0 MB; now 53.0 MB).
- Warning texts are cut at 512 bytes, and their extra copy for the SD trace log is made only when that log is on (the beta 1.49 Raze 3 FATAL happened while such a copy grew). A FATAL screen now shows 24 return addresses.
- Diagnostics export: the Input line counts keys pressed again within 3 loops of their release (to investigate the Super Smash Flash left/right snapping, which did not happen in PC tests).
- Still open: Fancy Pants Adventure World 2 level 2 darkness and its slow level 1 to 2 change, Raze 3 running out of memory while loading, Super Smash Flash snapping, Super Mario 63 speed. Please send a diagnostics export taken at the place where it happens.

## beta 1.49

- Physical Wii tester build (tester hand-off only). Every change can be switched off in Developer Settings ("Mission 149 changes" = Off behaves like beta 1.48), except the faster pixel access (same pixels).
- A game's decompressed SWF is kept in many small memory blocks instead of one block of the whole movie (PC: Raze 3 needs about 1.2 MB as its largest block instead of 25 MB, Super Mario 63 1.3 MB instead of 18.9 MB). The game sees exactly the same bytes.
- floodFill out of memory: done completely or not at all. ActionScript 3 tables and BitmapData.compare out of memory: a red message or an error result for the game instead of a FATAL screen. ByteArray.compress out of memory keeps the game's data.
- Large JPEGs with transparency, large loaded PNGs and GIFs are decoded into small row blocks when used.
- Fewer "grow by doubling" memory requests (character, font and outline tables reserved once).
- BitmapData pixel access is back to beta 1.47 speed.

## beta 1.48

- Physical Wii tester build (tester hand-off only). "Mission 148 changes" = Off behaves like beta 1.47.
- Large BitmapData images (for example 2880 x 1501, the size Fancy Pants Adventure World 2 uses for a level) stay in small row blocks; loadBitmap images and big loaded JPEGs stay compressed until used.
- Child SWFs loaded from the card are decompressed straight from their file.
- Idle shape geometry is freed when memory runs out, before the game's own memory does; large shapes are registered from their tag header (no 9.8 MB record list in Fancy Pants Adventure World 2).
- ActionScript 3 tables are read in exact-size blocks. SD media cache: safer deletion, sound files counted, a missing USB drive no longer invalidates its games' cache files; new Developer Settings entry "SD media cache".

## beta 1.47

- Physical Wii tester build (tester hand-off only). "Mission 147 changes" = Off behaves like beta 1.46.
- Shapes are built directly from the SWF in small pieces and every growth can fail: a shape that cannot get memory is drawn later instead of ending the game (Fancy Pants Adventure World 2 FATAL); such shapes are retried only after memory was really freed.
- A sub-movie that cannot get its memory: SWFii frees optional caches and idle textures and tries again a limited number of times; if it still fails, the game gets its load error and a red message appears (HOME returns to the game list) instead of an endless wait (Jurassic Fight Club at ~75 %).
- Super Mario 63: predecoded ActionScript blocks are admitted at a paced rate (no decode/drop/rebuild cycles).
- Exports and the FATAL screen list the largest live memory blocks with their owner.

## beta 1.46

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC and, where stated, in the Dolphin emulator only (emulator speed is not Wii speed). Every change gives the same pictures and the same game behaviour as beta 1.45, and each can be switched off in Developer Settings (Performance); "Mission 146 changes" = Off switches all of them off at once (behaves like beta 1.45).
- ActionScript 1/2 runs faster: each property read or write in a game's code remembers where it found its property last time and checks that place first, and changes to objects now only invalidate what they really affect. Dolphin, Super Mario 63: ActionScript and timeline about 18 % less time per frame than beta 1.45.
- Shapes that are drawn again and again are sent to the graphics chip as prepared command lists (Dolphin, Super Mario 63: about 27 % less time spent sending the picture).
- Mouse/pointer picking remembers which clips have no button handlers until a handler could have changed.
- Pictures of a game file that is loaded again in the same session (for example a level, a menu or a fighter loaded a second time) are reused instead of decoded again (Dolphin test file: the second load's 32 pictures took 11 ms instead of 864 ms).
- Drawing into very large bitmaps (wider or taller than 1024 pixels, as some games do to build a level picture) now updates only the area drawn instead of the whole bitmap, and reading such a bitmap's pixels back (for example before a fillRect) no longer searches the stored picture pixel by pixel. In a test file reproducing a level being built into a 2880 x 1501 bitmap, the emulator was still stuck in that read-back after 15 seconds with beta 1.45, while 1.46 had finished building the level. Fancy Pants Adventure World 2 itself was not measured, and its level 2 darkness is still not confirmed fixed.
- Glow and drop-shadow filters do less arithmetic per pixel (no measurable difference in the emulator).
- The Wii's clock is read without a slow 64-bit division.

## beta 1.45

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC and, where stated, in the Dolphin emulator only (emulator speed is not Wii speed).
- JPEG pictures are turned into textures faster, with exactly the same pixels: the colour conversion, the chroma upscaling, the clamping in the decoder and the texture tiling were rewritten for the Wii's processor (no stack traffic and no unpredictable branches per pixel). Dolphin, Jurassic Fight Club from the character select into a fight: about 13 % less time per texture build, the largest picture 510 -> 457 ms.
- Mouse/pointer picking does a little less work in every update in games without buttons named like event handlers (Dolphin, Super Mario 63: that part -14 %).
- Diagnostic files are kept small: at most 8 crash reports and 4 reports of interrupted sessions are kept, and all automatic diagnostic files together stay at about 1 MB. Only SWFii's own automatic diagnostic files are ever removed (never saves, settings, exports, games or your own files). Developer Settings > Diagnostics > "Automatic diagnostics" (Default / On / Off) turns all automatic diagnostic files on or off; this tester build's default is On. Off stops them without switching off any crash protection.
- Optional experiments, off by default (empty files in SD:/wiiflash/): m145-native-on.txt translates the busiest ActionScript 1/2 code blocks into Wii machine code (no speed gain measured in the emulator yet, so it is off); m145-lookup-big-on.txt uses a 4x larger ActionScript lookup cache (faster in the emulator, but the emulator does not model the Wii's memory cache, so only a real Wii can tell).

## beta 1.44

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC and, where stated, in the Dolphin emulator only. Findings from real-Wii tests of beta 1.43 guided this version.
- Memory between games: after a game ends, SWFii now waits until its last temporary memory is freed and returns it in one piece. Dolphin, four games in a row (Fancy Pants World 2, Super Mario 63, Jurassic Fight Club): 97.6 to 99.98 % of a fresh start's memory is available as one block after each game.
- Automatic restart: the restarted SWFii no longer looks frozen on the "no saved controls" question or the controller list (the screen stayed black, and the restart check counted the waiting time as a freeze). When a game still does not start after an automatic restart, the next restart goes to the game list instead of trying the same game again.
- Pictures larger than 1024 pixels that the game draws into (BitmapData): full resolution with much less memory. Only the pieces being drawn are unpacked, untouched pieces stay in a compact exact form, one-colour pieces are kept as their colour, and the number of full-size pieces follows the free memory. PC, Fancy Pants World 2 town with limited memory: identical to unlimited memory (beta 1.43: blurry backgrounds and text).
- Filters (glow, blur...) applied to a picture and then read back by the game (getPixel, copyPixels, hit tests) now return the filtered pixels at the right place (all games; before, a corner of the result could land elsewhere).
- Filtered or cached clips that show a small window (scrollRect) of a large picture keep their filters.
- Blend mode Difference is now drawn (was drawn as Normal), also with masks and hardware anti-aliasing.
- Shapes drawn in one colour use less vertex memory (Jurassic Fight Club in Dolphin: vertices -33 %, vertices + indices -21.5 %).
- The memory for compact copies of dropped pictures now follows the free memory (1 to 12 MB instead of a fixed 4 MB).
- ActionScript 1/2 compact code (1.43) stays active in the next game: in 1.43 it could stay switched off for the rest of the session after a game with heavy memory use.
- JPEG pictures are prepared for the GPU faster (same pixels).
- Fewer FATAL stops when memory is short: large fonts, compressed SWF data and pictures, and games that load other SWF files (a refused load is retried instead of leaving a part of the game missing).
- Crash evidence: a short status file is saved every minute of play in SD:/wiiflash/diagnostics/; when a session did not end normally (crash, freeze, power off), the next start says so and keeps that file (interrupted-<number>.txt). Developer Settings > Crash checkpoints turns it off.
- Diagnostics exports list every setting (default or changed, and when a change applies).
- Developer Settings: "Mission 144 changes" (Performance) turns the changes above off (beta 1.43 way) for comparison.

## beta 1.43

- Physical Wii tester build: NOT yet tested on a real Wii (beta 1.41 and 1.42 were not tested on a Wii either). Every change below was tested on a PC and, where stated, in the Dolphin emulator only.
- ActionScript 1/2 games run faster: often-run code is translated once into a compact form, and common pairs of actions run as one step. Super Mario 63 in Dolphin: ActionScript time per frame 20.4 -> 18.4 ms (-10 %); PC: -6 %. Uses at most 512 KB of memory, less when memory is short; the same results as before in every PC test.
- JPEG pictures dropped from memory are kept in a compact exact form when that is clearly smaller, so they come back without decoding the JPEG again (PC: -57 % rebuild time; Dolphin under real memory pressure: about -16 %, varies). The streamed JPEG reader also reads compressed bytes more cheaply.
- Smooth large pictures drawn in pieces (wider or taller than 1024 pixels): no visible seams at the piece edges any more (also after the game changes part of the picture).
- Pictures the game changes in a small area: only the changed area is sent again (same pixels).
- Blend mode Invert is now drawn (was drawn as Normal). Difference is still drawn as Normal.
- Fewer FATAL stops when memory is short while loading large ActionScript 3 classes, PNG pictures and shapes.
- Developer Settings: "Mission 143 changes" (Performance) turns the changes above off (beta 1.42 way) for comparison.

## beta 1.42

- Physical Wii tester build: NOT yet tested on a real Wii (beta 1.41 was not tested on a Wii either). Every change below was tested on a PC and, where stated, in the Dolphin emulator only.
- Memory between games: one small lock object made during the first game (Super Mario 63, for example) stayed in the middle of the freed memory and kept about a quarter of it from being used as one large block; the next game then needed a restart. Such objects are now made when SWFii starts, and small objects fill the lowest free memory first. Dolphin: after Super Mario 63 -> game list, 99.98 % of the memory of a fresh start is available as one block again (beta 1.41: 78 %), so Automatic return no longer restarts there.
- Fewer FATAL stops when memory is short: drawing shapes (Impossible Quiz Deluxe, Alien Hominid), checking large AVM2 (ActionScript 3) methods, decoding large PNG pictures (now decoded in rows), and drawing into large pictures with masks now leave the affected shape or picture out for a moment, or report a normal Flash error, instead of stopping SWFii. PC tests with memory refused at the reported sizes: no stop.
- Pictures larger than 1024 pixels: idle full-resolution pieces are now kept in a compact exact form (no quality loss) instead of being dropped to the reduced size.
- JPEG pictures that must be rebuilt after memory was freed (games with many large JPEG pictures): decoded in rows (less memory at once), and only the visible part of a picture is rebuilt more often. Rebuild time itself is unchanged (Dolphin).
- Automatic return: when SWFii is started after an automatic restart froze, it makes no automatic restart in that session (it starts the next game directly and says why on screen and in SD:/wiiflash/restart-log.txt).
- Diagnostics: old crash reports are removed (the newest are kept); exports count drawing blend modes the Wii draws as normal.
- Developer Settings: "Mission 142 changes" (Performance) turns the changes above off (beta 1.41 way) for comparison.

## beta 1.41

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC and, where stated, in the Dolphin emulator only.
- Fancy Pants Adventure World 2 stop after level 1 (owner's Wii, beta 1.40: "FATAL ... 2,457,600 B"): drawing into a picture wider or taller than 1024 pixels needed about 10 MB at once and stopped SWFii when it was not available. It is now drawn in strips of at most 256 KB (thinner strips when memory is short), with the same pixels. A second place that needed the same 2.4 MB at once (preparing such a picture for the Wii) now builds it directly. PC tests: same pixels, no stop at any refused size down to 100 KB free (switch m141-bands-off.txt).
- Return to Game List: now goes straight back to the list again (no restart). Before the NEXT game starts, SWFii checks how much memory came back; only when it is clearly less than after starting SWFii (below 85 %, or too little for the chosen game), SWFii restarts by itself and starts the chosen game at once. The reason is written to SD:/wiiflash/restart-log.txt. Developer Settings can choose "Always direct" or "Always restart" (beta 1.40 way).
- Developer Settings (new): in the game list press 1 (Settings), then 2. Groups: Game Switching, Graphics, Performance, Diagnostics, Legacy Marker Files. Saved in SD:/wiiflash/config/developer-settings.txt (the previous copy is kept as developer-settings.bak). The old empty "m1xx-...txt" switch files still work and are listed there; the setting "Legacy marker files: Ignore" turns them all off at once.
- Pictures larger than 1024 pixels: "Automatic" (default) shows them at full resolution in pieces while enough memory is free, otherwise the softer reduced size (beta 1.39 way). Developer Settings: Full resolution / Memory saving.
- Sounds and memory: the last two places where starting an MP3 sound or the menu music could stop SWFii when memory was short (64 KB stream buffer, 22 KB decoder state) now just skip the sound (a game waiting for it to finish still goes on, as in beta 1.39).
- Diagnostics: SD:/wiiflash/diagnostics/session-log.txt (memory at every game load and unload, at most about 128 KB) and, when SWFii stops with a FATAL screen and enough memory is left, a copy of that screen's text (crash-<number>.txt). Both can be turned off in Developer Settings. Exports now list the developer settings, legacy switch files in use, the return decisions and a memory census after each game.

## beta 1.40

- Physical Wii tester build: NOT yet tested on a real Wii (beta 1.38 and 1.39 were not tested on a Wii either). Every change below was tested on a PC (and, where stated, in the Dolphin emulator) only.
- Memory between games: after a game is closed, more of the Wii's memory comes back as one large free area. Two causes were found and fixed: empty memory pages of the small-object pool were kept after a game and later pinned memory in the middle of the next game's area, and a text-processing table (XML) was built in the middle of a game's memory the first time a game used XML and then stayed there forever (it is now built at start-up). On a PC model of the Wii's memory, the largest free block after closing each of six games in a row stays at the clean start value (53 MB) instead of dropping to about 25-28 MB (switches m140-spare-off.txt, m140-warm-off.txt).
- ActionScript 2 speed: smaller savings in the interpreter's hottest paths (setting an existing variable of an object takes one lookup instead of four; no atomic operations for new objects and function calls on the Wii; a leftover diagnostic walk removed). About 3 % less work per update in Super Mario 63 on a PC; the Wii gain is not measured yet (switch m140-avm1-off.txt for the variable change).
- EXPERIMENTAL, off by default: full-resolution pictures larger than 1024 pixels (for example Fancy Pants Adventure World 2 terrain, 2653 x 584). With the empty file SD:/wiiflash/m140-tiles-on.txt, such pictures are drawn and shown at full resolution in 512 x 512 pieces instead of the softer reduced size of beta 1.39 (needs more memory: up to 16 MB for all such pictures together; beyond that, or when memory is short, the beta 1.39 way is used). m140-tile-256.txt / m140-tile-1024.txt choose other piece sizes.

## beta 1.39

- Physical Wii tester build: NOT yet tested on a real Wii (beta 1.38 was not tested on a Wii either). Every change below was tested on a PC and, where stated, in the Dolphin emulator only.
- Fancy Pants Adventure World 2: missing terrain (hills and ground showing the sky through them; grass, doors and the character visible). The game draws its terrain into very wide pictures (BitmapData, for example 2653 x 584 pixels). The Wii's textures are at most 1024 pixels wide, and SWFii used to refuse drawing into such a picture, so it stayed empty. It is now drawn at the size the Wii can show (a little softer than on a PC). Fixed on a PC and in Dolphin (switch m139-scaleddraw-off.txt).
- Sounds and memory: since beta 1.38, an MP3 sound that could not get its decoder memory was skipped. A game waiting for that sound to finish (Sound.onSoundComplete: music intro then loop, cut-scenes) could then wait forever. The sound is still silent, but it now "finishes" at the right time, so the game goes on (switch m139-recovery-off.txt).
- Memory recovery (BitmapData): draw, applyFilter, copyPixels and bitmap fills that cannot get memory now leave the picture exactly as it was and say so (counted in the export; AS3 copyPixels gets Flash's out-of-memory error) instead of half-changing it. Memory for a picture's pixels and rows is prepared before anything changes (Canabalt: 294,400 B stop fixed). Morphing shapes (Bloons) and very large shapes no longer stop SWFii when memory is short: the shape is drawn at the next frame instead.
- MP3 sounds that loop no longer allocate a new 20 KB decoder buffer at every loop (same sound, byte for byte).
- Return to Game List freeze: new lines in restart-log.txt ("[M139 hand-off]") show how far the hand-off to the new SWFii got before a freeze (player stopped, audio stopped, network, USB keyboard, Wii Remotes).
- Export: a new "M139 G3" line shows what still moved in the last 8 seconds (game timeline, sounds, memory refusals), so an export taken while a game seems stuck shows why.

## beta 1.38

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC (including a new memory fault-injection test that refuses memory on purpose in 21 games) and in the Dolphin emulator only.
- Super Mario 63: SWFii stopped with "FATAL ... 580490 B a2 alloc" when a sound played for the second time (pressing Skip in the level 2 introduction). SWFii keeps a copy of a replayed sound's samples so it does not unpack it again; that copy needed one 580 KB block. The copy is optional: when the block cannot be found the sound now plays the normal way (unpacked as it plays, same sound) instead of stopping SWFii (switch m138-optional-off.txt).
- Fancy Pants Adventure World 2: SWFii stopped with "Failed to register bitmap: GX texture allocation failed". A game picture (BitmapData) that cannot get texture memory now first frees textures SWFii can rebuild and tries once more; if it still cannot, that picture waits for a later frame (its pixels are kept) instead of stopping SWFii (switch m138-bmpretry-off.txt). The same now holds for BitmapData.draw, applyFilter and bitmap fills.
- Memory: more places that used to stop SWFii when memory was short now recover or skip one optional step (counted in the export): picture copies for BitmapData, the GPU's CPU drawing buffers (filters, BitmapData.draw), starting an MP3 sound, AS3 ByteArray growth (the game gets Flash's own "Error #1000: The system is out of memory", as on a PC), unpacking a loaded SWF (a load error instead of a stop) and reading large shapes (drawn at the next frame).
- Memory fragmentation: each frame's drawing list is now kept and reused instead of being rebuilt in about ten growing steps (switch m138-cmdreuse-off.txt), and turning a shape into drawable paths no longer reserves 20 KB for every shape (switch m138-pathfit-off.txt). JPEG unpacking reuses its line and block buffers (same pixels; switch m138-jpegreuse-off.txt). On a PC model of the Wii's memory, the largest free block during a long SM63 session grew by about 23 %.
- Texture memory (all games, most visible in Jurassic Fight Club): when a texture cannot get one block of memory, SWFii now frees the cheapest group of NEIGHBOURING idle textures that, with the free gaps beside them, makes one block of the size needed, instead of freeing old textures scattered over memory that leave no single block large enough. Used when a texture is rebuilt during drawing, when a picture is first uploaded, and when a shape is retried. Textures drawn in the current frame are never freed. In the Dolphin emulator (same memory layout as the Wii, not its speed), JFC rebuilt about 20 % fewer textures and placed about 28 % fewer texture blocks in the general memory heap (switch m138-window-off.txt).
- Return to Game List freeze: SD:/wiiflash/m138-restart-trace.txt (empty file, optional) shows each restart step on the screen, so a photo shows where a freeze happens. SD:/wiiflash/m116-relaunch-off.txt (existing) returns to the list without restarting SWFii, for comparison.
- Audio mixer thread stack: 128 KB instead of 256 KB (owner exports and every test used at most 13 KB), which leaves 128 KB more memory in one piece. An MP3 sound now also checks that its 64 KB read buffer fits before it starts.
- Diagnostics export: new "M138:" line (declined optional copies, recovered/skipped pictures, sounds, ByteArray).
- Every M138 change can be turned off with m138-off.txt in SD:/wiiflash/.

## beta 1.37

- Physical Wii tester build: NOT yet tested on a real Wii. Every change below was tested on a PC and in the Dolphin emulator only.
- Super Mario 63: SWFii stopped with "FATAL ... 1760000 B a1 alloc, shape registration" near a pipe. One SM63 picture (1100x400, wider than the Wii's 1024-pixel texture limit) was unpacked as one 1.76 MB block, and SWFii also kept a second 1.76 MB copy of it; when memory was split into small pieces the block could not be found. Pictures that are part of the game file (never changed by the game) no longer keep that copy and are built row by row straight into their texture (same picture). If memory is still too short, the picture is built at a later frame instead of stopping SWFii (switches m137-charback-off.txt, m137-deferdecode-off.txt).
- Wii GPU (GPU timeouts, Papa's Burgeria green/multicoloured shapes on the title screen): the Wii's GPU command queue holds 256 KB; when it is nearly full, the Wii pauses the program that writes into it. In 1.36 the paused program was the wrong one (the start-up thread, not the game thread that writes the GPU commands), so the game thread kept writing over commands the GPU had not read yet. The 1.36 reports showed exactly that (up to 977 KB written ahead of the GPU). The game thread is now the one that waits (switch m137-gxthread-off.txt). After a GPU reset, a program paused this way is now always released (switch m137-gxresume-off.txt), and a GPU that stops in the middle of a frame is now detected and reset after 1 second (switch m137-gxwatch-off.txt).
- Return to Game List: a GPU reset at the wrong moment could leave SWFii's start-up thread paused for good, so leaving a game froze until a hard reset (likely the Papa's Burgeria freeze; fixed by the change above, not yet confirmed on a Wii). Every exit now also writes its steps to SD:/wiiflash/restart-log.txt ("[M137 exit]" lines), so a freeze leaves the last step on the card (switch m137-exittrail-off.txt). GPU timeout lines there now name the game and build.
- Jurassic Fight Club: when a picture released for memory was needed again, SWFii unpacked the whole JPEG first and only then asked for the texture memory; when that was refused, the unpacking was wasted. The texture memory is now asked for first (same picture; switch m137-pretex-off.txt).
- Diagnostics export: new "M137:" line (pictures without the extra copy, GPU queue use and resets, exit steps).
- Every M137 change can be turned off with m137-off.txt in SD:/wiiflash/.

## beta 1.36

- Physical Wii tester build (not published as a release); tested by the owner on a real Wii.
- Super Mario 63: SWFii stopped with "FATAL ... 65,536 bytes align 1" after some play. Each round (radial) colour gradient was first drawn into a 64 KB temporary picture and then copied into its texture; when memory was split into small pieces, that temporary picture could not be found and SWFii stopped. Gradients are now drawn straight into their texture (same pixels, half the memory per gradient, no temporary picture). A gradient that still cannot get memory is drawn later instead of stopping SWFii or vanishing for good: SWFii frees room in the frame (only pictures not drawn in this frame) and tries again (switch m136-gradient-off.txt).
- Wii GPU (Papa's Burgeria freezes): while the GPU was still drawing the previous frame, SWFii wrote two cache commands into the GPU command queue. If the GPU had to be reset at that moment, a half-written command could leave it drawing garbage. Those redundant writes are now skipped while a frame is drawn (every frame issues them anyway before drawing), and after a GPU reset SWFii sends its whole GPU set-up again (switch m136-gpu-off.txt). The diagnostics export shows the counts on its "M136:" line.
- Optional experiment, OFF by default: an empty SD:/wiiflash/m136-residency-on.txt makes SWFii keep pictures that were needed again soon after their last release for last when it must free texture memory (the same amount is freed). In the emulator it gave no measurable gain (Jurassic Fight Club); test it only for an A/B comparison, then delete the file.
- Diagnostics export: new "M136:" line (gradient bakes, refusals and retries, GPU counts, how soon released textures were needed again).
- Every M136 change can be turned off with m136-off.txt in SD:/wiiflash/.

## beta 1.34

- Wii Remote: the live diagnostics overlay is now shown and hidden with 1 + 2 + D-pad Down + B (all four held together; it toggles once per press). Before it was 1 + 2 + Down, which some games use for play. Any part of the combination is ordinary game input; controller mappings, HOME and the other controllers are unchanged.
- Jurassic Fight Club: Turf Wars: dinosaurs no longer blink or vanish during attacks. A dinosaur picture whose texture had been released for memory and could not be rebuilt at once was left out of that frame; SWFii now makes room during the frame (releasing only pictures not drawn in this frame) and draws it (switch m134-inframe-off.txt). Emulator test: two fights with and two without the change. Textures rebuilt after a release now hold only the visible part of a picture, without its transparent margins (same pixels; switch m134-bbox-off.txt).
- Shapes that were prepared while memory ran out kept their missing parts for good (for example invisible ground or walls); they are now prepared again later (switch m134-shaperetry-off.txt). Fancy Pants Adventures missing ground near the end of level 1 was not reproduced (not tested that far).
- Memory: when the 384 KB emergency reserve cannot be taken back in one piece, SWFii keeps up to four 96 KB pieces instead (never more than the same 384 KB), used for a request that would otherwise stop the game (switch m134-pieces-off.txt).
- Wii GPU: when the GPU did not finish a frame within 1 second, SWFii stopped it and still put that unfinished picture on the TV, which can look like a frozen or flashing green screen. The last good picture now stays on the TV (switch m134-holdfb-off.txt), and the last 8 such events are listed in the diagnostics export ("M134 GPU events") and in SD:/wiiflash/restart-log.txt. Papa's Burgeria: please send these lines if it still freezes. Not tested on a real Wii.
- Every M134 change can be turned off with m134-off.txt in SD:/wiiflash/.

## beta 1.33

- Samurai Jack: Code of the Samurai: the red and dark block over the left quarter of the stage and the HUD is gone. The game loads a tracking address that is only a "?id=..." query (meant for the web page that hosted it); SWFii loaded a second copy of the game itself there, whose title curtain covered the stage. A web-page-relative address ("", "?...", "#...") now fails like a missing file, as there is no hosting page on the Wii (switch m133-pageref-off.txt). Emulator test: level 1 played in 4:3; PC test in 16:9.
- Large JPEG pictures: their textures are now built a few rows at a time (same pixels) instead of from two whole decoded copies of the picture. Jurassic Fight Club: Turf Wars ran out of memory when a fight started (2400x750 arena backgrounds); in the emulator a whole fight now plays with its background, and the game returns to the list and starts again (switch m133-jpegrows-off.txt). When a picture still does not fit, SWFii first releases pictures that were not drawn in the last frames and otherwise draws it later, instead of stopping the game (switch m133-decodeguard-off.txt).
- Memory: shapes that change form over time (morph shapes) no longer keep their outlines decoded for the whole game; they are read again from the game file when needed (Snail Bob 2: 1.7 MB less; switches m133-morphlazy-off.txt, m133-morph-off.txt), and the shape cache counts its real memory use (switch m133-shapeest-off.txt). Snail Bob 2 still runs out of memory on its intro.
- Error screens and the pause menu now show the build stamp (for example "b1.33 #1210.1500"), so a screenshot tells exactly which SWFii build was running. Check the installed version on a PC with Get-FileHash <SD drive>:\apps\SWFii\boot.dol -Algorithm SHA256 (compare with the release notes).
- Every M133 change can be turned off with m133-off.txt in SD:/wiiflash/.
- Known: Snail Bob 2 still runs out of memory in its intro story after Play (emulator); Plants vs. Zombies Adventure still runs out of memory when the first level starts.

## beta 1.32

- Wii Remote (Vertical): button 1 now sends the R key by default (Flash key code 82, "reload/restart" in many games). Requested by BenoitAdam (GitHub issue #2). Games you already saved controls for keep them; choose Reset in the controls screen to get the new default. The sideways Wii Remote, Nunchuk, Classic, GameCube, USB keyboard and player 2 settings are unchanged.
- Game folders: .swf files that another .swf of the same folder loads (music, levels, interface parts) are no longer listed as separate games, and when exactly one .swf of a folder is not loaded by any other, SWFii starts the game from it without asking (you can still choose another one with "Change start file"). Example: the Shadow the Hedgehog folder is now one game instead of five list entries. Folders that hold only another folder (zip extraction) are looked through up to three levels deep, also when a readme, web page or pictures sit beside it.
- Memory: games with very large embedded fonts load again. Such fonts now keep the outline of each letter packed in the game file until the letter is first drawn (fonts with 512 or more letters; smaller fonts are unchanged). Jurassic Fight Club: Turf Wars (two fonts with 54,046 letters each) ran out of memory while loading and now reaches its title screen (emulator test).
- Memory (from Mission 131, first released now): a 384 KB emergency reserve is held while a game runs and given back once when the Wii heap refuses a request (switch m131-reserve-off.txt), and the optional ActionScript 3 translator calls ActionScript functions faster (emulator: Run 3 route about 14 % faster than beta 1.29 with both translators on; unchanged with them off).
- README: site-locked games. Some downloaded games check which web site they run on and refuse to start from a memory card ("this site does not have the rights to host this game", or a loading screen that never moves; for example Wheely and Dino Run). SWFii does not bypass such checks by itself; a game folder with a swfii.txt base_url line can report a web address to the game.
- Known: Snail Bob 2 runs out of memory in its intro story after Play (emulator); Sticky Ninja Academy, A Koopa's Revenge, Sugar Sugar and Sweet Drmzzz were not available for testing; Plants vs. Zombies Adventure still runs out of memory when the first level starts.

## beta 1.31

- The optional ActionScript 3 translator (SD:/wiiflash/m128-jit-on.txt) can now keep up to 512 KB of machine code (192 KB before), so in busy games it has to drop machine code far less often (emulator Run 3 test: 30 times with 512 KB, 112 times with 256 KB). In an emulator test of the recorded Run 3 gameplay with both translators on, the whole route ran about 3 % faster than beta 1.29 and the busiest part about 5 % faster (about 28.4 updates per second). Without the translators the speed is unchanged (within 1 %). Emulator timing, not yet measured on a real Wii. The game did exactly the same work as without the translator.
- Memory: ActionScript 3 objects are stored more compactly, Stage3D frame storage is reused instead of being allocated again (switch m130-recycle-off.txt), and copied bitmaps share their unchanged pixel rows until one of them is drawn on (switch m131-cow-off.txt). Exactly the same pictures and results.
- Known: Plants vs. Zombies Adventure still runs out of memory when the first level starts. Both translators are experimental and only tested in an emulator.
- An empty SD:/wiiflash/m130-off.txt turns off the Stage3D frame storage reuse (for comparisons).
- (There was no public beta 1.30: Mission 130 was an internal step.)

## beta 1.29

- Faster optional ActionScript 3 machine code (the translator of beta 1.28; still off unless you turn it on with an empty file SD:/wiiflash/m128-jit-on.txt). It now translates whole functions, including the steps it cannot do itself (these call the normal engine from the machine code), reads object values directly and keeps the most used machine code when its memory is full. In an emulator test of the recorded Run 3 gameplay, the measured part of the game ran at about 27.1 updates per second with the translator and the new 3D translator below on (beta 1.28 with its translator: about 20.3; without any translator: about 18.6). Emulator timing, not yet measured on a real Wii. The game did exactly the same work in every update (same memory allocations). It now uses up to 192 KB for the machine code (128 KB before).
- New, optional (off unless you turn it on): 3D (Stage3D) vertex programs can be translated into Wii machine code too. Turn it on with an empty file SD:/wiiflash/m129-vjit-on.txt. Same results (checked against the normal 3D code on random programs); only tested in an emulator so far.
- Speed (3D games): triangles wholly outside the screen are dropped earlier, 3D state changes that repeat the last value skip their bookkeeping, and the 3D vertex loop copies less. Exactly the same pictures. Switches m129-trivreject-off.txt, m129-notekey-off.txt, m129-vcopy-off.txt.
- Speed (ActionScript 3): starting a function clears only its own local values. Same results. Switch m129-frameinit-off.txt.
- Known: Plants vs. Zombies Adventure still runs out of memory when the first level starts. Both translators are experimental and only tested in an emulator.
- An empty SD:/wiiflash/m129-off.txt turns off every switchable change of this version (for comparisons).

## beta 1.28

- New, optional (off unless you turn it on): an experimental translator that turns the busiest ActionScript 3 loops into Wii (PowerPC) machine code while the game runs. Turn it on with an empty file SD:/wiiflash/m128-jit-on.txt. It checks itself when it starts and stays off if the check fails. In an emulator test of the recorded Run 3 gameplay it raised the speed on the measured part of the game from about 18.2 to about 20.3-20.7 updates per second (about +12%; emulator timing, not yet measured on a real Wii); the game did exactly the same work (same memory allocations in every update). It uses up to 128 KB of extra memory for the machine code. Please report whether games behave differently with it on.
- Memory (Flash pictures, BitmapData): a picture that a game has finished changing and that has not changed for about a second can be kept only in the graphics memory instead of twice (main memory and graphics memory). If the game changes or reads it again, the exact pixels are read back first. Switch m128-gpushare-off.txt.
- Speed (ActionScript 3): "if (object == null)" on an ordinary object is decided without a slow general comparison. Same results. Switch m128-nullobj-off.txt.
- Optional (off unless turned on): memory cleanups under memory pressure can be split into short pieces instead of one long pause (empty file SD:/wiiflash/m128-gcslice-on.txt). In the emulator Run 3 test this removed every long full cleanup (fewer updates over 150 ms: 58 instead of 71) but caused some refused memory requests, so it stays off by default.
- Known: Plants vs. Zombies Adventure still runs out of memory when the first level starts (the game needs more memory than the Wii has free at that point). The optional machine-code translator is new and only tested in an emulator.
- An empty SD:/wiiflash/m128-off.txt turns off every switchable change of this version (for comparisons).

## beta 1.27

- Speed (ActionScript 3): Run 3 plays faster. In an emulator test of the same recorded Run 3 gameplay (four levels), gameplay went from about 14.9 to about 18.0 updates per second on the same part of the game (about +20%; emulator timing, not yet measured on a real Wii). What changed:
  - Reading a value stored in an object (one of the most frequent ActionScript 3 steps) no longer goes through a separate function call. Same results.
  - Comparisons of two numbers, and tests against null, followed by a jump are decided in one step. Switch m127-cmpfuse-off.txt (the fused steps).
  - A hidden cost in the combined steps of version 1.25 (an unused result that was cleaned up every time) is gone.
- Speed (3D games, Stage3D): vertex programs that compute only one component of a value now compute only that component, and only the registers a program can read before writing them are cleared per vertex. Exactly the same results (checked on 60,000 random programs). Switch m127-s3dlane-off.txt.
- Memory: large ActionScript 3 Vector and Array storage (8 KB and more) now grows by a quarter instead of doubling, so it asks for a much smaller block of memory at once (Run 3: largest such request 48 KB instead of about 77 KB). This targets the kind of failure seen on a real Wii in Run 3 (a 29 KB Vector request with only 26 KB left in one piece). Same contents. Switch m127-vgrow-off.txt.
- Memory pauses: when memory is low but not critical, the full memory cleanup now waits until at least 1 MB more has been used since the last one, instead of running every half second. In the emulator Run 3 test this ran the cleanup 32 times instead of 122 (3.1 instead of 10.5 seconds in all), freeing the same memory, with no failed allocations. A failed allocation or very low memory still starts it at once. The length of each single cleanup pause is unchanged. Switch m127-gcgrow-off.txt.
- Diagnostics: a new optional per-update timing log for recorded gameplay replays (a "timing" line in SD:/wiiflash/m113-replay.txt writes SD:/wiiflash/m127-timing-NNN.csv when the replay ends; "profile=60" adds a sampling profile). Measure Gameplay and Record Performance have a new "M127" line.
- Known: the longest single memory-cleanup pause is unchanged (it depends on how much the game keeps in memory). Plants vs. Zombies Adventure still runs out of memory when the first level starts.
- An empty SD:/wiiflash/m127-off.txt turns off every switchable change of this version (for comparisons).

## beta 1.26

- Speed (3D games, Stage3D): pictures that a 3D game draws into a texture (render-to-texture) are now drawn by the Wii's graphics chip instead of the main processor, whenever the drawing can be done exactly the same way (no depth test, simple colour blending, the target texture fully opaque); every other drawing still uses the previous path. In an emulator test, the pause at the start of a Run 3 level went from about 1.1 seconds to under 0.01 seconds (emulator timing, not yet measured on a real Wii). The pictures match the previous path except for single star dots that can land one texel over (0.4% of the texels in the Run 3 test). Switch m126-gxrtt-off.txt.
- Memory (3D games): such a texture is now rewritten in place instead of in a second copy (about 0.35 MB less in Run 3). Switch m126-rttinplace-off.txt.
- Diagnostics: Measure Gameplay and Record Performance have a new "M126" line (graphics-chip texture drawings, drawings left on the main processor and why).
- Known: Run 3 can still run out of memory after a long time in its later levels: the levels themselves need most of the Wii's memory (investigated in this version, not yet solved). Plants vs. Zombies Adventure still runs out of memory when the first level starts.
- An empty SD:/wiiflash/m126-off.txt turns off every change of this version (for comparisons).

## beta 1.25

- Speed (3D games, Stage3D): Run 3 plays faster. In an emulator test of the same Run 3 level, gameplay went from about 29 to about 36 updates per second (emulator timing, not yet measured on a real Wii). What changed:
  - Pictures a 3D game draws into a texture are now drawn straight into the Wii's texture layout instead of being converted back and forth (about 2.2 times faster per drawing; this is the pause at the start of a Run 3 level). Switch m125-tiledraster-off.txt.
  - Large triangles that are split into small ones for perspective share their corner points instead of computing each one several times. Switch m125-subgrid-off.txt.
  - Triangles that are fully on screen skip the clipping steps that would not change them, and are copied less. Switch m125-clip-off.txt.
  - The simplest vertex programs are computed directly, and the vertex inputs are looked up once per drawing instead of once per vertex. Switch m125-vertex-off.txt.

  All of these give exactly the same pictures (checked on random drawings, 30 games and 68 test movies).
- Speed (ActionScript 3): frequent short instruction sequences (read two values, test and jump) now run as one step. In Run 3 about 28% fewer steps are run. Same results. Switch m125-avm2fuse-off.txt.
- Memory (ActionScript 3 pictures): a large picture that a game fills with copyPixels now only takes memory for the rows that really change; rows that keep their starting colour (for example fully transparent rows) take none. Plants vs. Zombies needs about 6.8 MB less memory at its title and menu. Same pixels. Switch m125-lazybands-off.txt.
- Memory: a picture that a game clears and draws again every frame keeps its memory instead of giving it back and taking it again each time. Switch m125-refill-off.txt.
- HOME: SWFii now reads HOME from every Wii Remote report that arrived since the last update, so a very short press during a slow moment should no longer be missed. A missed press could not be reproduced in the emulator, so the benefit is not yet confirmed on a real Wii. Switch m125-input-off.txt.
- Diagnostics: Measure Gameplay and Record Performance have a new "M125" line (3D texture drawing times, the parts above, fused instructions, picture memory not taken).
- Known: Plants vs. Zombies Adventure still runs out of memory when the first level starts (a little later than in beta 1.24). The game needs more memory than SWFii has at that point; work on it continues.
- An empty SD:/wiiflash/m125-off.txt turns off every change of this version (for comparisons).

## beta 1.24

- Returning to the game list after a big game: SWFii restarts itself cleanly again. After a game that used most of the memory (for example Run 3), the restart needed two free blocks the size of the whole program (about 11 MB each), could not get them, and fell back to a return that kept the scattered memory; the next big game (for example Super Mario 63 after Run 3 and Run 2) then said "not enough memory in one piece". The restart now reads the program in small pieces (about 2.5 MB in total). Tested in an emulator (Run 3 -> Run 2 -> Super Mario 63, and 20 games in a row): the game list is back to the memory of a fresh start every time. Not yet tested on a real Wii. Switch m124-session-off.txt.
- Memory (all games): small pieces of memory (up to 256 bytes; games make hundreds of thousands of them) are now kept together in 16 KB pages instead of being spread through the whole memory, and need no bookkeeping header each. The big free areas between them stay usable. Canabalt no longer runs out of memory after about 20 seconds (it did in beta 1.23 in the same emulator test); in Run 3 about 2 MB more memory stays free. Tested in an emulator, not yet on a real Wii. Switch m124-allocator-off.txt.
- Returning to the game list now keeps the selected game, the Display/Audio settings and the restart count also after games with long names or long exit messages (before, a too long hand-off to the restarted SWFii was lost).
- Memory: the 3D (Stage3D) report texts made during play are freed when the game ends (they were left scattered in the freed memory).
- Saves: a game that saves the same data again no longer rewrites its save file on the SD card. Switch m124-saves-off.txt.
- Speed (3D games that draw into textures with real shader arithmetic): those shader programs now run on the faster interpreter of beta 1.23 too. Same pixels (checked on random programs). Switch m124-s3d-off.txt.
- Diagnostics: Measure Gameplay's slowest-loop lines now say how much of a slow update went to garbage collection, 3D drawing (also on the GPU path), save writes and the rest, and the "M124" line counts the clean restarts, the memory-pressure collections and the 3D render-to-texture work.
- Known: in Run 3 the first frames of a level can take about half a second (the game draws its textures on the CPU). During such a slow moment a very short HOME press can be missed: hold HOME a little longer.
- An empty SD:/wiiflash/m124-off.txt turns off every change of this version (for comparisons).

## beta 1.23

- Speed (3D games, Stage3D): the shader programs that 3D games send are now run by a faster interpreter (flat registers, no copies per vertex) and the 3D triangle loop no longer copies every vertex. Same results (checked on 60,000 random programs and whole draws). Run 3 gameplay in an emulator: about 1.7 times as many updates per second in the same test (emulator timing, not yet measured on a real Wii). Switch m123-s3dfast-off.txt.
- Memory (ActionScript 3 pictures from library images): a picture a game makes from a library image (JPEG or lossless) is kept as small row bands decoded from the image instead of one large block. Same pixels. Switch m123-streambitmap-off.txt.
- Memory (ActionScript 3 pictures that a game copies into): pictures of 256 KB and more that a game writes with copyPixels keep their rows in small bands too, instead of needing one large free block. Same pixels. Switch m123-writebands-off.txt.
- Diagnostics: Record Performance and Measure Gameplay reports have an "M123" line (switches and counters).
- Known: Plants vs Zombies still runs out of memory when the adventure starts (it now gets further, but the game needs more memory in total than is free).
- An empty SD:/wiiflash/m123-off.txt turns off every change of this version (for comparisons).

## beta 1.22

- Exit to Homebrew Channel now returns to the Homebrew Channel also when SWFii was started from a Wii Menu channel (a forwarder) instead of from the Homebrew Channel itself. Before, it went to the Wii Menu. SWFii starts the installed Homebrew Channel; if none is found it goes to the Wii Menu as before. Started from the Homebrew Channel, nothing changes. Tested in an emulator only (Wii and Wii U vWii consoles: not tested yet). Switch m122-hbcexit-off.txt.
- Memory (3D games, Stage3D): a texture that a game draws into keeps a second set of picture memory and its depth buffers, instead of asking for new large blocks each time; a full clear no longer copies the old picture first; if memory runs out the draw is skipped instead of SWFii stopping. Same pixels. Switch m122-rttres-off.txt.
- Memory and speed (3D games): fixed a slow build-up in the 3D drawing that grew by one entry for every vertex buffer a game made (Run 3 made one per draw: 68,000 entries in about 4,000 frames). Switch m122-s3dslots-off.txt.
- Memory (ActionScript 3 pictures from JPEG images): a picture that a game copies from a library JPEG image is decoded a row at a time, without a second full-size copy of the image. Same pixels. Switch m122-jpegrows-off.txt.
- Run 3 now plays (tested for 5 minutes in an emulator: running, jumping, falling and the next attempt) without running out of memory. Not yet tested on a real Wii.
- Known: Plants vs Zombies still runs out of memory when the adventure starts (one picture needs a 1.5 MB block that is no longer free).
- Diagnostics (only with an empty SD:/wiiflash/m121-diag.txt): the log also notes how SWFii was started (Homebrew Channel or not) and which way Exit went.
- An empty SD:/wiiflash/m122-off.txt turns off every change of this version (for comparisons).

## beta 1.21

- Speed (games that draw into pictures, ActionScript 3 BitmapData.draw): a draw into a picture now redraws only the part it covers. Before, every draw also redrew everything still waiting in that picture (Plants vs Zombies redrew about 6 times more than it drew). A clip mask that covers the whole drawn area is no longer drawn twice, and the software drawing of textured shapes is faster. Same pixels. On a PC test, Plants vs Zombies does about 3.4 times less work per frame; Run 3 gets through its start-up about 10 times faster in an emulator. Switches m121-drawwin-off.txt, m121-clipskip-off.txt, m121-raster-off.txt.
- Memory (all games): the ActionScript 3 value stack (3.2 MB, reserved for every game, even ActionScript 1/2 games that never use it) is now made in small pieces when a game needs them. Switch m121-avm2stack-off.txt.
- Memory: a sound read from the SD card is no longer copied a second time when it starts (Run 3 ran out of memory there). Switch m121-nocopy-off.txt.
- STILL LOADING: holding HOME (Wii Remote / Classic Controller) or START (GameCube controller) for 2 seconds while "STILL LOADING" is shown returns to the game list. Saves already on the card are kept; unsaved progress of that game is lost. During normal play HOME opens the pause menu as before. Switch m121-escape-off.txt.
- Diagnostics (only if you create an empty SD:/wiiflash/m121-diag.txt): SD:/wiiflash/m121-diag-log.txt notes the game start, the first picture, very slow frames, long scripts, low memory, HOME escape and Exit. Nothing is written without that file.
- Known: Run 3 now gets into the first level and starts running in an emulator, but runs out of memory after about 10 seconds of play (its 3D drawing needs a 1 MB block that is no longer free).
- Known: Plants vs Zombies still runs out of memory when the adventure starts (its level pictures need more memory than is left).
- An empty SD:/wiiflash/m121-off.txt turns off every change of this version (for comparisons).

## beta 1.20

- Memory (ActionScript 3 games): large ActionScript 3 games need several MB less memory, with the same behaviour:
  - the game's code is no longer copied out of the game file (SWFii reads it where it is), and the prepared code keeps no spare room. Switches m120-coderef-off.txt and m120-opshrink-off.txt.
  - classes share identical property tables (for example a class and the class it extends, when it adds nothing), and each table entry is smaller. Switch m120-vtshare-off.txt.
  - objects get their table for extra properties only when the game adds one. Switch m120-objslim-off.txt.
- Memory (3D games): when a Stage3D game draws into a texture, SWFii no longer makes a full extra copy of every texture it uses, and works on the target texture a strip at a time (same picture). Switch m120-rttdirect-off.txt.
- Known: Plants vs Zombies (the complete game in its folder) now gets past "click to start" to its main menu. Starting the adventure still does not work on the Wii: the level needs about 20 MB more memory for its pictures, and the game does so much work per frame that the Wii shows "STILL LOADING" for a long time.
- Known: Run 3 now gets further after "Play" (to the first picture of the level), but still runs out of memory there.
- An empty SD:/wiiflash/m120-off.txt turns off every change of this version (for comparisons).

## beta 1.19

- Memory: music and sounds that a game loads from its own .mp3 files (ActionScript 3 Sound.load, ActionScript 2 loadSound) are no longer read into memory: SWFii plays them straight from the SD card, a piece at a time. Up to 8 such sounds play this way at once; more are read into memory for as long as they play. Switch m119-mp3stream-off.txt (the beta 1.18 way).
- Memory: large sounds and pictures inside the extra .swf files that a game loads (for example Plants vs Zombies' resources.swf) also stay on the SD card, like those of the game file itself. Switch m119-childmedia-off.txt.
- Memory: large MP3 sounds that a game makes from its own data (Sound.loadCompressedDataFromByteArray) are written to the SD card cache while the game runs and played from there.
- SD card cache (SD:/wiiflash/cache/): at most 512 MB (setting media_cache_mib in SD:/wiiflash/config/browser.txt, 0 to 512; 0 = no cache) and never less than 256 MB left free on the card. When it is full, the files of the games you played least recently go first; the files of the running game are never removed. Half-written files, files of older SWFii versions and files of games that are no longer on the card are removed at the first game start after switching on. A damaged file is noticed, removed and made again. Switch m119-cachelimit-off.txt (beta 1.18 rules).
- Memory (3D games): Stage3D textures use the Wii's smaller texture formats where the picture allows it: grey pictures in a 2-byte format (exact), opaque colour pictures of 128 x 128 or more in the Wii's compressed format (1/8 of the memory, slightly less exact colours), pictures with only fully transparent or fully opaque pixels in a 2-byte format (slightly less exact colours). Textures take no memory before the game fills them. Switches m119-texcompress-off.txt and m119-texmem-off.txt (see [docs/rollback-switches.md](docs/rollback-switches.md)).
- Known: Plants vs Zombies (the complete game in its folder) now loads, plays its title music and shows its title screen; after "click to start" it still runs out of memory (it needs about 70 MB; the Wii has about 60 MB for games).
- Known: Run 3 still runs out of memory when a level starts (the level needs about 10 MB more than is free after the main menu, also with the smaller texture formats).
- An empty SD:/wiiflash/m119-off.txt turns off every change of this version (for comparisons).

## beta 1.18

- New: game folders without a swfii.txt. A folder in SD:/wiiflash/games/ is now listed by itself:
  - one .swf in it (with or without other files) = one game;
  - several .swf files plus other game files = one game; the first time you start it, SWFii asks which file starts the game and remembers the answer (change it later with "Change start file" in the controller list);
  - only .swf files = a category: each .swf is listed as its own game;
  - a folder that only holds one other folder is looked through.

  A swfii.txt still decides when it is there. An empty SD:/wiiflash/m118-autofolders-off.txt = beta 1.17 rules.
- Package: an empty wiiflash/fonts/ folder for the optional Chinese/Japanese/Korean font (no font is included).
- Memory: large sounds and pictures inside a game file stay on the SD card (SD:/wiiflash/cache/, made at the first start of the game, checked each time) and are read when the game uses them; pictures that a game copies but never changes are no longer kept twice. Switches m118-media-ondemand-off.txt and m118-bitmapdata-off.txt.
- Memory: some games create thousands of unused functions every frame (obfuscated code); SWFii skips those. Switch m118-deadfunc-off.txt.
- New: Stage3D (3D) games are drawn by the Wii's graphics chip instead of the main processor. Switch m118-stage3d-gx-off.txt (the beta 1.17 way). Some effects are approximated (listed in [docs/rollback-switches.md](docs/rollback-switches.md)).
- Fixed (Wii only): regular expressions in ActionScript 3 could report matches up to 3 characters off; 3D models uploaded with uploadFromVector were read in the wrong byte order; long start-up scripts were stopped after 15 seconds (now 120 seconds, because the Wii is much slower than a computer). Switches m118-regex-off.txt, m118-script-time-off.txt.
- Changed (Wii only): the order of an object's properties in "for..in" loops is now the same as Ruffle on a computer. Switch m118-hashorder-off.txt.
- Known: Run 3 starts and its main menu works, but starting a level runs out of memory on the Wii (the level needs about 40 MB more than the menu on a computer). Plants vs Zombies (all its files) still runs out of memory while it loads its music.
- An empty SD:/wiiflash/m118-off.txt turns off every change of this version (for comparisons).

## beta 1.17

- New: multi-file games. A game folder with a swfii.txt (main = the start file) is one entry in the game list, and the game can load its other files (levels, music, pictures, text) from its folder, also when it asks for them with a web address. See "Multi-file games" in README.txt. Folders without swfii.txt and single .swf files work as before.
- Fixed: Cut the Rope (4399 version) stayed on a green screen since beta 1.16 (a game packed inside another .swf could not find its own classes). It now starts.
- New: optional font for Chinese, Japanese and Korean text that a game shows in a computer font: one .ttf/.otf/.ttc in SD:/wiiflash/fonts/ (not included; see README.txt). An empty SD:/wiiflash/m117-font-off.txt turns this off.
- New: with the USB Keyboard, the Wii Remote pointer works as the mouse (A = left button, B = right button, HOME = pause menu). An empty SD:/wiiflash/m117-kbd-pointer-off.txt turns this off. Saved keyboard settings are kept.
- Changed: SWFii starts with a black screen until the game list appears (no start-up text). Error screens (no SD card, out of memory, errors) still show their text. An empty SD:/wiiflash/m117-show-boot-text.txt brings the start-up text back.
- Known: Plants vs Zombies files that are only the small start file stay white: the game's other files are needed (see README.txt, Known limits).
- An empty SD:/wiiflash/m117-off.txt turns off every change of this version (for comparisons).

## beta 1.16.2

- Changed: "Return to Game List" now shows only a black screen until the game list appears (the start-up text no longer flashes on screen). Text is still shown when something goes wrong (out-of-memory or error screens, and the "Graphics did not start" message). An empty file SD:/wiiflash/m1162-show-restart-text.txt brings the text back.
- Fixed: the game-list scrollbar handle sat slightly left of the centre of its track; it is now centred in every theme and in both 4:3 and 16:9.
- Package: README.txt and CHANGES.txt are now in the wiiflash folder; the package holds only "apps" and "wiiflash".

## beta 1.16.1

- Fixed: after "Return to Game List" SWFii could stay on the white start-up text with the menu music playing and no button working (reported on a real Wii after Super Mario 63). SWFii now stops the graphics hardware fully before it restarts itself, resets it when it starts again, and no longer waits forever for the graphics chip or the TV signal.
- New: a safety check after every restart. If the game list does not appear within about 5 seconds, SWFii restarts once more by itself; if that does not help either, it shows "Graphics did not start. Press HOME to return to the Homebrew Channel." instead of hanging.
- New: SWFii writes each step of a restart to SD:/wiiflash/restart-log.txt (useful for bug reports).
- Fixed: the start-up screen showed an old version ("SWFii v1.00 (Mission 100)"); every version text now comes from one place and shows "SWFii beta 1.16.1".
- Package: README.txt (install, controls, where games and music go, how to report a bug), this file, and an empty SD:/wiiflash/music/ folder for menu music.

## beta 1.16

- Switching games ("Return to Game List") restarts SWFii cleanly, so every game starts with the memory of a fresh start; saves are kept.
- Fixed: the Super Mario 63 title demo ran out of memory after a few minutes.
- Less memory use in large ActionScript 3 games.

## Earlier development

SWFii (internally "WiiFlash") was developed in numbered missions before the first public beta (1.16). Their history is
not part of this changelog.
