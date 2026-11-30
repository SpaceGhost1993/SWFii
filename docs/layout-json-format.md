# Layout JSON format

SWFii's screens (the game list in 4:3 and 16:9, and every button-mapping screen) are positioned by layout files in the
`swfii-layout` JSON format. The layouts SWFii uses are in `assets/browser/` and `assets/mapping/`; they are compiled
into `boot.dol`, and a copy on the SD card (`SD:/apps/SWFii/browser/`, `SD:/apps/SWFii/mapping/`) overrides the built-in
one when it is valid (a damaged or missing file falls back to the built-in copy). The files were made with the SWFii
Coordinate Editor (a separate design tool, not part of this repository) via "File > Export Layout".

This file explains the JSON files made by "File > Export Layout" in the
SWFii Coordinate Editor. It is written for whoever implements or changes the SWFii
interface.

Complete real examples are the layouts SWFii uses: `assets/browser/*.json` and `assets/mapping/*_layout.json`.

## 1. COORDINATE SYSTEM (read this first)

* All positions are in CANVAS PIXELS.
* The origin (0, 0) is the TOP-LEFT corner of the canvas.
* X grows to the RIGHT. Y grows DOWNWARD.
* Values may have decimals (stored to 0.01 px). Whole numbers are written
  without ".0" (35 instead of 35.0).
* Coordinates are canvas coordinates, NOT background-image coordinates.
  If the artwork was scaled to fit the canvas, "background_image" tells you
  where it was placed, but every element is still measured on the canvas.

Normalized values are included next to the pixel values (never instead):
    normalized x      = x      / canvas.width
    normalized y      = y      / canvas.height
    normalized width  = width  / canvas.width
    normalized height = height / canvas.height
They are rounded to 6 decimals. Example: x = 427 on an 854-wide canvas
gives normalized x = 0.5.

Note: normalized values do not magically make one layout fit both 16:9 and
4:3 screens. Make one project per aspect ratio (for example
game_browser_16x9.swfiiui and game_browser_4x3.swfiiui) and export each.

## 2. TOP-LEVEL FIELDS

```text
  schema_version     Always 1 for this version of the format.
  format             Always "swfii-layout".
  generator          Program name and version that wrote the file.
  exported_at        Date/time of export (ISO 8601).
  project            The project name.
  canvas             { width, height, aspect_ratio ("16:9", "4:3" or e.g.
                       "5:2"), aspect_ratio_value (width/height),
                       layout_variant ("widescreen_16x9", "standard_4x3"
                       or "custom") }
  coordinate_system  A short machine-readable reminder of section 1.
  background_image   null, or { file_name, x, y, width, height, scale,
                       source_width, source_height, visible }.
                       x/y/width/height = where the artwork is drawn on the
                       canvas. scale is the same for width and height (the
                       image is never stretched). source_* = original
                       image size in its own pixels.
  summary            { element_count, counts_by_type }
  elements           List of all elements (see section 3), in drawing
                     order (later elements were drawn on top in the editor).
  relationships      List of links between elements (see section 4).
```

## 3. ELEMENTS

```text
Every element has:
  id             Unique name, e.g. "GAME_LIST". IDs are unique ignoring
                 upper/lower case. Allowed characters: A-Z a-z 0-9 _ - .
  type           "point", "rectangle", "line", "text", "list" or "scrollbar"
  normalized     The normalized versions of this element's coordinates.
  description    Free text note (may be "").
  visible        false if the element was hidden in the editor.
  locked         true if the element was locked in the editor (editor-only
                 protection; SWFii can ignore it).

Region types (rectangle, text, list, scrollbar) also have:
  x, y           Top-left corner.
  width, height  Size (always at least 1).
  right, bottom  x + width, y + height (for convenience).
  center_x, center_y

--- point ---
  x, y           The exact location.
  Typical IDs: A_BUTTON_ANCHOR (the button on the controller artwork) and
  A_BUTTON_BUBBLE (the centre of the mapping bubble). These are two
  different points on purpose.

--- line ---
  x1, y1         Start.
  x2, y2         End.
  length         Distance between start and end, in pixels.
  start_point    ID of the point the start is attached to, or null.
  end_point      ID of the point the end is attached to, or null.
  When a line is attached to points, x1/y1/x2/y2 are already equal to those
  points' coordinates, so you can use either.

--- rectangle ---
  Only the region fields. Used for buttons, preview windows, panels,
  clickable areas, controller image regions, etc.

--- text ---  (a place where dynamic text is drawn)
  placeholder            Example text shown in the editor.
  font_size              Font size in canvas pixels.
  font_size_normalized   font_size / canvas.height
  align                  "left", "center" or "right"
  vertical_align         "top", "middle" or "bottom"
  color                  "#RRGGBB"
  The editor does not reproduce the Wii's exact font rendering.

--- list ---  (a scrollable list such as the game list)
  visible_rows     How many rows are visible at once.
  row_height       Height of one row in pixels (the value actually used).
  row_height_mode  "auto" = height / visible_rows,
                   "fixed" = a row height chosen by the designer.
  scrollbars       IDs of scrollbars linked to this list.
  The editor only shows sample rows; it does not read real game files.

--- scrollbar ---
  orientation      "vertical" or "horizontal"
  linked_to        ID of the list this scrollbar scrolls, or null.
  min_handle_size  Smallest allowed handle length in pixels.
  preview          { total_items, visible_items } - the numbers used for
                   the editor's preview only.

  Suggested handle maths (the editor's preview uses exactly this):
     track   = height (vertical) or width (horizontal)
     visible = linked list's visible_rows
     if total_items <= visible: no scrolling, handle fills the track
     else:
        handle = max(track * visible / total_items, min_handle_size)
        handle = min(handle, track)
        handle_offset = (track - handle) * scroll_position   (0.0 .. 1.0)
        first_visible_item = round(scroll_position * (total_items - visible))
```

## 4. RELATIONSHIPS

```text
Each entry describes one link:
  { "type": "scrollbar_controls_list", "scrollbar": "GAME_SCROLLBAR", "list": "GAME_LIST" }
  { "type": "line_start_at_point", "line": "A_BUTTON_LINE", "point": "A_BUTTON_ANCHOR" }
  { "type": "line_end_at_point",   "line": "A_BUTTON_LINE", "point": "A_BUTTON_BUBBLE" }
The same information is also inside each element (linked_to, start_point,
end_point); this list is just easier to loop over.
```

## 5. GUARANTEES

```text
Before writing the file the editor checks that:
  * every ID is valid and unique,
  * every number is a real finite number (no NaN / Infinity),
  * every width and height is at least 1,
  * every link points to an existing element of the right type.
If anything is wrong, the editor refuses to export and lists the problems.
Elements outside the canvas are allowed (only a warning), because a
designer may intentionally place something partly off-screen.
```

## 6. SIMPLIFIED EXAMPLE
{
  "schema_version": 1,
  "format": "swfii-layout",
  "project": "SWFii Game Browser",
  "canvas": { "width": 854, "height": 480, "aspect_ratio": "16:9", ... },
  "elements": [
    { "id": "GAME_LIST", "type": "list", "x": 35, "y": 95, "width": 450,
      "height": 310, "visible_rows": 10, "row_height": 31,
      "normalized": { "x": 0.040984, "y": 0.197917, ... }, ... },
    { "id": "GAME_SCROLLBAR", "type": "scrollbar", "x": 495, "y": 95,
      "width": 20, "height": 310, "orientation": "vertical",
      "linked_to": "GAME_LIST", ... },
    { "id": "A_BUTTON_BUBBLE", "type": "point", "x": 420, "y": 180,
      "normalized": { "x": 0.491803, "y": 0.375 }, ... }
  ],
  "relationships": [
    { "type": "scrollbar_controls_list", "scrollbar": "GAME_SCROLLBAR", "list": "GAME_LIST" }
  ]
}
```
