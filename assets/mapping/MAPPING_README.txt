SWFii button-mapping screens (Mission 80, widened in Mission 82)
================================================================

This folder belongs inside the SWFii app folder: SD:/apps/SWFii-avm1-m99/mapping/

Horizontal Wii Remote (held sideways), "Wiimote (Horizontal)":
  SWFii 4x3 Button mapping BASE.png                        640 x 480 artwork (4:3 TVs; 16:9 fallback)
  SWFii_4x3_Button_mapping_BASE_layout.json                its 57 regions
  SWFii 16x9 Button mapping Horizontal.png                 854 x 480 artwork (16:9 TVs)
  SWFii_16x9_Button_mapping_Horizontal_layout.json         its 57 regions

Upright Wii Remote + Nunchuk, "Wiimote (Vertical)" and "Wiimote & Nunchuck" (each keeps its own profile):
  SWFii 4x3 Button mapping Vertical+Nun_Chuck.png          640 x 480 artwork
  SWFii_4x3_Button_mapping_Vertical_Nunchuk_layout.json    64 regions (57 + 6 Nunchuk callouts + Nunchuk Mapping)
  SWFii 16x9 Button mapping Vertical+Nun_Chuck.png         854 x 480 artwork
  SWFii_16x9_Button_mapping_Vertical_Nunchuk_layout.json   64 regions

Nunchuk Mapping pop-up (same for 4:3 and 16:9):
  Nunchuk_Mapping_Transparent.png                          1024 x 690 picture with transparency
  SWFii_Nunchuk_Mapping_Popup_layout.json                  25 regions (6 values, 12 arrows, 6 centres, Done)

Buttons drawn by SWFii (Mission 83):
  SWFii Silver Capsule Button 48px.png                     160 x 48 silver capsule (transparent outside)
  SWFii Silver Capsule Button 28px.png                     96 x 28, the same design for small buttons
  SWFii cuts each picture into its two round ends and one middle column and resizes it once to the button's own
  rectangle (round ends never stretched); the label is drawn on top. Missing or damaged: the copy in boot.dol.

The screens open before playing (Configure Controls) and from HOME > Controller Settings > Customize Button
Mappings. Other controllers use the text list.

  - On a 16:9 Wii the 854 x 480 design fills the screen. If its files are missing or damaged, the 4:3 design
    is shown centred with black bars (never stretched). On a 4:3 Wii the 4:3 design is used.
  - The "Nunchuk Mapping" and "Done" buttons are drawn by SWFii; they are not part of the pictures.
  - Pointer and D-pad: the red highlight is the control under the pointer, or (after a D-pad press) the D-pad
    focus. Pointing at empty space highlights nothing and A does nothing there.
  - The small callouts beside the controllers show short names that fit the white boxes; the right-hand fields
    and the lists always show the full names. The mappings are not changed. Mission 84: on the Vertical screen
    each value has one label everywhere (e.g. UP, DN, LT, RT, ESC, SPC, LMB, PTR, -- for none).
  - Mission 84: on the Vertical screen, pointing at the white controller picture shows a 2x magnifying glass
    with the labels redrawn larger. It only looks (A does nothing there); never over the buttons, the mapping
    rows, the pop-up or lists. No extra files: it is drawn from the picture above.
  - Nunchuk Mapping opens the pop-up (also without a Nunchuk connected). Done, B or HOME closes it and keeps
    the changes; Save on the main screen stores them (Back asks about unsaved changes).
  - The analog stick directions are digital: a direction is pressed past the dead zone. Diagonals press two.
  - The layouts are also built into boot.dol. A damaged or missing JSON here falls back to that copy.
  - If a main picture is missing or damaged or memory is short, SWFii opens the text list of Controller
    Settings instead and says why in the log. Without the pop-up picture, the pop-up is a plain panel.
  - HOME is reserved for the SWFii menu and cannot be mapped.
  - Saved mappings: SD:/wiiflash/config/controls/<game sha256>.<controller>.txt (game controls only;
    SWFii menus always use the normal buttons).

USB keyboard screen (Mission 85):
  SWFii_4x3_Button_mapping_USB_Keyboard_layout.png          640 x 480 artwork (frame, logo, heading, panel, Back /
                                                            Reset / Save)
  SWFii_4x3_Button_mapping_USB_Keyboard_layout.json         its six regions (tabs, keys, assignment, 3 buttons);
                                                            names the artwork by its earlier name "example 5.png"
  SWFii_16x9_Button_mapping_USB_Keyboard_layout.png         854 x 480: the same artwork centred with black bars
  SWFii_16x9_Button_mapping_USB_Keyboard_layout.json        the same regions moved right by 107
  Every key, legend, tab, arrow and field is drawn by SWFii inside those regions; the pictures contain none.
  The screen opens for the USB Keyboard controller choice. Missing picture or too little memory: the screen is
  not shown and Controller Settings says why. Saved keys: u<code>= lines in <game sha256>.usb_keyboard.txt.

Classic Controller Pro screen (Mission 86; controller choice "Wii Pro Controller"):
  SWFii_4x3_Button_mapping_WiiProController.png             640 x 480 artwork (11 rows, 17 callouts, picture)
  SWFii_4x3_Button_mapping_WiiProController_layout.json     its 66 elements (Coordinate Editor export)
  SWFii_16x9_Button_mapping_WiiProController_layout.png     854 x 480: the same artwork centred with black bars
  SWFii_16x9_Button_mapping_WiiProController_layout.json    the same 66 elements moved right by 107
  analog mapping.png / analog_mapping_layout.json           Analog Mapping pop-up, 400 x 330, 33 elements
  shoulder mapping.png / shoulder_mapping_layout.json       Shoulder Mapping pop-up, 400 x 330, 17 elements
  - Main screen: D-Pad Up / Down / Left / Right, Plus, Minus, A, B, X, Y; HOME is reserved (callout RSV).
  - Analog Mapping: each direction of the left and the right stick separately (any key or mouse button, None,
    or Pointer = that stick moves the pointer). Shoulder Mapping: L, R, ZL, ZR.
  - The callouts show every mapping (UP, DN, LT, RT, ENT, ESC, SPC, LMB, RMB, NONE ...) and one summary per
    stick: PTR (pointer), DIR (arrow keys), WASD, NONE, or MIX (any other combination).
  - The Analog Mapping and Shoulder Mapping buttons are drawn by SWFii (not part of the picture). The pop-ups'
    Done buttons are part of their pictures. Done / B / HOME closes a pop-up and keeps the changes until Save.
  - The pop-ups are shown 1:1 with their visible part centred (the transparent margin is ignored).
  - Saved in <game sha256>.pro_controller.txt; a custom right stick adds a4..a7 lines (older files unchanged).

GameCube Controller screen (Mission 87; controller choice "GameCube Controller", any of ports 1-4):
  SWFii_4x3_Button_mapping_GC_Controller.png                640 x 480 artwork (9 rows, controller picture)
  SWFii_4x3_Button_mapping_GC_Controller_layout.json        its 41 elements (Coordinate Editor export)
  analog mapping.png / analog_mapping_layout.json           Analog Mapping pop-up (shared with the Classic screen):
                                                            Left Stick = Control Stick, Right Stick = C-Stick
  Shoulder_Mapping_GC_400x330.png / ..._layout.json         GameCube Shoulder Mapping pop-up, 400 x 330, 13 elements
  - Main screen: D-Pad Up / Down / Left / Right, Start/Pause, A, B, X, Y. Start + Z together still opens the
    SWFii menu (each button alone is a normal game button).
  - Shoulder Mapping: L trigger, R trigger, Z. A trigger counts as pressed when clicked or pushed most of the way.
  - One 4:3 design: on a 16:9 TV it is shown centred between black bars at the same size (no separate 16:9 file).
  - Saved in <game sha256>.gamecube.txt; a custom C-Stick adds a4..a7 lines (older files unchanged).
