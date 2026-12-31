//! Mission 141 (H): Developer Settings, one versioned file instead of dozens of empty marker files.
//!
//! File: SD:/wiiflash/config/developer-settings.txt (FORMAT 1), written by SWFii (Settings > 2: Developer Settings) and
//! readable/editable by hand:
//!
//!   # SWFii Developer Settings ...
//!   format = 1
//!   return_mode = auto
//!   ...
//!   # end
//!
//! - Safe defaults: a missing file = every setting at its default (= the normal tester behaviour).
//! - Validation: an unknown value keeps the default and is reported; an unknown key is kept (written back unchanged) and
//!   reported; a file without the `# end` line (cut off while writing) is not trusted: the previous copy
//!   (developer-settings.bak) is used, else the defaults.
//! - Atomic save: the new text goes to developer-settings.tmp first, is read back and checked, then the old file becomes
//!   .bak and the .tmp takes its name (FAT rename). Whatever step a power cut interrupts, one complete copy remains.
//! - Each setting value stands for the legacy marker files it replaces ("virtual markers"): `marker(name)` answers for
//!   both. Legacy marker files on the card keep working (regression isolation) unless the owner chooses
//!   legacy_files = ignore; either way they are listed in Developer Settings and in every diagnostic export, so a
//!   forgotten file can never silently override a visible setting.
//! Platform independent (PC unit tests); the Wii calls `load_wii()` once at start-up, before the switches are read.
use std::collections::BTreeSet;
use std::sync::Mutex;

pub const FORMAT: u32 = 1;
pub const FILE: &str = "config/developer-settings.txt";
pub const TMP: &str = "config/developer-settings.tmp";
pub const BAK: &str = "config/developer-settings.bak";

/// When a changed value takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    /// at once (the next game list action or game)
    Now,
    /// at the next game load
    NextGame,
    /// after SWFii restarts (Exit to the Homebrew Channel and start SWFii again)
    Restart,
}

impl Applies {
    pub fn text(self) -> &'static str {
        match self {
            Applies::Now => "applies at once",
            Applies::NextGame => "applies at the next game",
            Applies::Restart => "applies after restarting SWFii",
        }
    }
}

/// One choice of a setting: stored value, label shown, the virtual marker files it stands for.
pub struct Choice {
    pub value: &'static str,
    pub label: &'static str,
    pub markers: &'static [&'static str],
}

pub struct Def {
    pub key: &'static str,
    pub group: usize,
    pub label: &'static str,
    pub help: &'static str,
    pub choices: &'static [Choice],
    /// index into `choices`
    pub default: usize,
    pub applies: Applies,
}

pub const GROUPS: [&str; 5] = ["Game Switching", "Graphics", "Performance", "Diagnostics", "Legacy Marker Files"];
pub const G_SWITCH: usize = 0;
pub const G_GRAPHICS: usize = 1;
pub const G_PERF: usize = 2;
pub const G_DIAG: usize = 3;
pub const G_LEGACY: usize = 4;

const fn c(value: &'static str, label: &'static str, markers: &'static [&'static str]) -> Choice {
    Choice { value, label, markers }
}

/// Every setting shown in Developer Settings. Only features that exist in this build; fault injection and developer
/// input are never here.
pub const DEFS: &[Def] = &[
    Def { key: "return_mode", group: G_SWITCH, label: "Return to Game List",
        help: "Automatic: back to the list without restarting; restarts SWFii only when memory could not be recovered.",
        choices: &[c("auto", "Automatic", &[]), c("direct", "Always direct", &["m116-relaunch-off.txt"]),
                   c("restart", "Always restart", &["m141-return-restart.txt"])],
        default: 0, applies: Applies::Now },
    Def { key: "restart_trace", group: G_SWITCH, label: "Restart tracing",
        help: "Writes every step of a restart to SD:/wiiflash/restart-log.txt (slower restarts).",
        choices: &[c("off", "Off", &[]), c("on", "On", &["m138-restart-trace.txt"])],
        default: 0, applies: Applies::Now },
    Def { key: "sd_media_cache", group: G_SWITCH, label: "SD media cache",
        help: "On: large sounds and pictures of big games wait on the SD card (SD:/wiiflash/cache, at most media_cache_mib in browser.txt, default 512 MiB) and are read when used: more free memory, card writes at a game's first start. Off: everything stays in memory.",
        choices: &[c("on", "On", &[]), c("off", "Off (media in memory)", &["m118-media-ondemand-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "oversized_bitmaps", group: G_GRAPHICS, label: "Bitmaps larger than 1024",
        help: "Automatic: full resolution in tiles while memory allows, else scaled. Full: tiles always tried. Scaled: M139.",
        choices: &[c("auto", "Automatic", &[]), c("full", "Full resolution", &["m140-tiles-on.txt"]),
                   c("scaled", "Memory saving (scaled)", &["m141-tiles-auto-off.txt"])],
        default: 0, applies: Applies::NextGame },
    Def { key: "tile_size", group: G_GRAPHICS, label: "Tile size",
        help: "Texture tile size for full-resolution bitmaps. Automatic: 256 within the tile memory budget (1.44), else 512.",
        // Mission 144 (L5): the default's saved value stays "512" (settings files written by 1.41-1.43 keep their
        // meaning: no marker = the build's default size); its label now says what it does since the C12 budget.
        choices: &[c("512", "Automatic", &[]), c("256", "256", &["m140-tile-256.txt"]), c("512f", "512", &["m140-tile-512.txt"]),
                   c("1024", "1024", &["m140-tile-1024.txt"])],
        default: 0, applies: Applies::NextGame },
    Def { key: "avm1_fast_set", group: G_PERF, label: "AVM1 fast property set",
        help: "Mission 140 one-lookup SetMember/SetVariable. Off = the general path (rollback).",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m140-avm1-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "banded_scaled_draw", group: G_PERF, label: "Banded oversized draws",
        help: "Mission 141: BitmapData.draw into scaled big bitmaps in 256 KiB bands. Off = one big buffer (rollback).",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m141-bands-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m142_changes", group: G_PERF, label: "Mission 142 changes",
        help: "Boot-made locks, pool order, fallible shapes, PNG rows, tile codes, JPEG streaming, box crops. Off = 1.41.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m142-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m143_changes", group: G_PERF, label: "Mission 143 changes",
        help: "Predecoded AVM1 blocks, fused actions, texture codes, exact tile seams, Invert blend. Off = 1.42.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m143-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m144_changes", group: G_PERF, label: "Mission 144 changes",
        help: "Memory and graphics fixes of 1.44 (large-bitmap tiles within a budget, retried loads, Difference blend, filters on large bitmaps, restart fixes). Off = 1.43.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m144-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_changes", group: G_PERF, label: "Mission 146 changes",
        help: "Every speed change of 1.46 at once (ActionScript lookup hints and invalidation, shape display lists, button handler cache, pictures kept across loads, glow tables, large bitmap draws and read-backs, clock). Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m146-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m147_changes", group: G_PERF, label: "Mission 147 changes",
        help: "Engine stabilization of 1.47 (large shapes built in small memory blocks, retries of unfinished shapes only after memory came free). Off = 1.46.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m147-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m148_changes", group: G_PERF, label: "Mission 148 changes",
        help: "Memory changes of 1.48 (large BitmapData images in small row blocks, loaded SWFs read from their file, idle shape memory freed when memory runs out, safer SD cache clean-up). Off = 1.47.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m148-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m149_changes", group: G_PERF, label: "Mission 149 changes",
        help: "Memory changes of 1.49 (SWF files kept in many small memory blocks instead of one large block; ActionScript and sprite data read from those blocks). Off = 1.48.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m149-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m150_changes", group: G_PERF, label: "Mission 150 changes",
        help: "Changes of 1.50 (BitmapData.draw copies whole-pixel moves directly, faster one-colour shapes in large bitmaps, sound tables made at start-up so memory recovers between games, bounded warning texts). Off = 1.49.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m150-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m151_changes", group: G_PERF, label: "Mission 151 changes",
        help: "Changes of 1.51 (after a refused BitmapData texture the memory step may collect garbage after 4 loops instead of 30, so a replaced large bitmap's memory comes back sooner). Off = 1.50.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m151-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m152_changes", group: G_PERF, label: "Mission 152 changes",
        help: "Changes of 1.52 (faster drawing into large level bitmaps with the same pixels, a restart that cannot wait for ever on the console). Off = 1.51.1.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m152-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m153_changes", group: G_PERF, label: "Mission 153 changes",
        help: "Memory rules of 1.53 (free graphics memory is lent to small requests when the normal heap is full or in pieces, up to 12 MB and always given back). Off = the 1.52 limit of 2 MB; the corrected crash points stay corrected.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m153-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m154_changes", group: G_PERF, label: "Mission 154 changes",
        help: "Loading changes of 1.54 (vector art of any size is drawn into large level bitmaps piece by piece without going through all of its triangles for every piece, and one-colour triangles are drawn faster; same pixels). Off = 1.53.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m154-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m156_changes", group: G_PERF, label: "Mission 156 changes",
        help: "Faster calls of small ActionScript 3 functions. Same results. Off = as beta 1.55.2.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m156-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m1552_changes", group: G_PERF, label: "Mission 155.2 changes",
        help: "Sorting and pictures that still work when memory is in small pieces. Off = as beta 1.55.1.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m1552-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m1551_changes", group: G_PERF, label: "Mission 155.1 changes",
        help: "Fast walk over objects without a parent, separate memory pages for games, the new restart shutdown. Off = as beta 1.55.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m1551-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m155_changes", group: G_PERF, label: "Mission 155 changes",
        help: "Changes of 1.55: faster ActionScript 3 (small functions, calls, frame jumps), faster Stage3D vertices, fewer useless memory collections, a memory check before Restart Game. Same results. Off = 1.54.",
        choices: &[c("on", "On", &[]), c("off", "Off (rollback)", &["m155-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m155_shader_code", group: G_PERF, label: "Stage3D shader code",
        help: "Mission 155: Stage3D programs run as Wii machine code. Each program is first compared with the ordinary way on this console, bit for bit; one difference turns it off. Off = 1.54.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.54)", &["m155-shader-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m155_loop_code", group: G_PERF, label: "ActionScript 3 loop code",
        help: "Mission 155: long ActionScript 3 loops run as Wii machine code (about 110 KiB while a game runs; a self-test runs first, and if it fails this stays off). Same results. Off = 1.54.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.54)", &["m155-loops-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "reuse_aware_eviction", group: G_PERF, label: "Reuse-aware texture eviction",
        help: "Mission 136 experiment: textures that came back soon after an eviction are evicted last.",
        choices: &[c("off", "Off", &[]), c("on", "On (experimental)", &["m136-residency-on.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "native_avm1", group: G_PERF, label: "Native ActionScript 1/2 code",
        help: "Mission 145 experiment: the busiest ActionScript 1/2 blocks run as Wii machine code (same results; no gain measured in Dolphin yet).",
        choices: &[c("off", "Off", &[]), c("on", "On (experimental)", &["m145-native-on.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "lookup_cache_big", group: G_PERF, label: "Large ActionScript lookup cache",
        help: "Mission 145 experiment: 224 KiB instead of 56 KiB (fewer lookups in Dolphin; may cost CPU cache misses on a real Wii).",
        choices: &[c("off", "Off (56 KiB)", &[]), c("on", "On (experimental)", &["m145-lookup-big-on.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_localized_lookups", group: G_PERF, label: "Localized lookup invalidation",
        help: "Mission 146: a change to one clip's children only forgets that clip's cached ActionScript lookups (before: every cached clip lookup). Same results. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-loc-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_site_hints", group: G_PERF, label: "Member lookup site hints",
        help: "Mission 146: each ActionScript property read remembers where it last found its property and checks that place first (every check repeated, no stored references). Same results. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-site-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_display_lists", group: G_PERF, label: "Shape display lists",
        help: "Mission 146: shapes drawn often are sent to the graphics chip as stored command lists (up to 2 MiB) instead of index by index through the command queue. Same pictures. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-dl-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_texture_codes_across_loads", group: G_PERF, label: "Keep pictures across loads",
        help: "Mission 146: when a game loads the same SWF file again (for example a fighter or a level), pictures already prepared in the earlier load are restored instead of decoded again. Exact, within the existing texture-code memory budget. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-keyed-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_glow_tables", group: G_PERF, label: "Glow colour tables",
        help: "Mission 146: glow and drop-shadow filters take each colour from a small table made once per filter instead of computing it for every pixel. Same pixels. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-glowlut-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_tile_own_region", group: G_PERF, label: "Large bitmap draws: own region",
        help: "Mission 146: a drawing into a bitmap larger than 1024 pixels (for example a level picture) updates only the area it covers instead of the whole bitmap. Same pixels. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-tileown-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_tile_rows", group: G_PERF, label: "Large bitmap read-backs",
        help: "Mission 146: when a game reads or changes the pixels of a bitmap larger than 1024 pixels after drawing into it, the stored picture tiles are unpacked a strip at a time instead of pixel by pixel. Same pixels. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-tilerows-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "m146_button_cache", group: G_PERF, label: "Button handler cache",
        help: "Mission 146: mouse picking remembers which clips have no button handler (onPress, onRelease, ...) until a handler or prototype could have changed anywhere. Same results. Off = 1.45.",
        choices: &[c("on", "On", &[]), c("off", "Off (1.45)", &["m146-button-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "auto_diagnostics", group: G_DIAG, label: "Automatic diagnostics",
        help: "On: SWFii saves diagnostic files by itself in SD:/wiiflash (session log, crash reports, crash checkpoints, restart and load logs; about 1 MiB at most, oldest removed). Off: none (Record Performance and exports still work).",
        // Mission 145 (I): "default" = this build's default (tester: on, public release: off). Settings files from
        // 1.41-1.44 have no such line (= default), so a tester card never turns diagnostics on in a public build.
        choices: &[c("default", if crate::m145d::PUBLIC { "Default (Off)" } else { "Default (On, tester)" }, &[]),
                   c("on", "On", &["m145-diag-on.txt"]), c("off", "Off", &["m145-diag-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "session_log", group: G_DIAG, label: "Automatic session log",
        help: "Memory and settings at every game load/unload in SD:/wiiflash/diagnostics/session-log.txt (bounded).",
        choices: &[c("on", "On", &[]), c("off", "Off", &["m141-sessionlog-off.txt"])],
        default: 0, applies: Applies::Now },
    Def { key: "crash_checkpoints", group: G_DIAG, label: "Crash checkpoints",
        help: "A short status file is saved every minute of play (every 15 s while measuring), so a crash or freeze still leaves evidence",
        choices: &[c("on", "On", &[]), c("off", "Off", &["m144-checkpoints-off.txt"])],
        default: 0, applies: Applies::Restart },
    Def { key: "crash_reports", group: G_DIAG, label: "Save crash reports",
        help: "A FATAL screen's text is also saved to SD:/wiiflash/diagnostics/ (only where writing is safe).",
        choices: &[c("on", "On", &[]), c("off", "Off", &["m141-crashlog-off.txt"])],
        default: 0, applies: Applies::Now },
    Def { key: "legacy_files", group: G_LEGACY, label: "Legacy marker files",
        help: "Honor: m1xx-*.txt files on the card still work (and are listed). Ignore: only these settings count.",
        choices: &[c("honor", "Honor", &[]), c("ignore", "Ignore", &[])],
        default: 0, applies: Applies::Restart },
];

pub const LEGACY_KEY: &str = "legacy_files";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// index into DEFS[i].choices, per DEFS entry
    pub values: Vec<usize>,
    /// lines with unknown keys (kept and written back)
    pub unknown: Vec<String>,
    /// problems found while reading (shown in Developer Settings and exports)
    pub notes: Vec<String>,
    /// where the values came from: "file", "backup", "defaults"
    pub source: &'static str,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { values: DEFS.iter().map(|d| d.default).collect(), unknown: Vec::new(), notes: Vec::new(), source: "defaults" }
    }
}

pub fn def_index(key: &str) -> Option<usize> {
    DEFS.iter().position(|d| d.key == key)
}

impl Settings {
    /// Parses a file's text. None = not a complete file (no `# end` line) or an unsupported format.
    pub fn parse(text: &str) -> Option<Settings> {
        let mut s = Settings::default();
        let mut ended = false;
        let mut format = None;
        for raw in text.lines() {
            let l = raw.trim();
            if l == "# end" {
                ended = true;
                continue;
            }
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let Some((k, v)) = l.split_once('=') else {
                s.notes.push(format!("ignored line without '=': {}", clip(l)));
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            if k == "format" {
                format = v.parse::<u32>().ok();
                continue;
            }
            match def_index(k) {
                Some(i) => match DEFS[i].choices.iter().position(|c| c.value.eq_ignore_ascii_case(v)) {
                    Some(j) => s.values[i] = j,
                    None => s.notes.push(format!("{k}: unknown value '{}' (default '{}' used)", clip(v), DEFS[i].choices[DEFS[i].default].value)),
                },
                None => {
                    s.notes.push(format!("unknown setting '{}' kept", clip(k)));
                    s.unknown.push(l.to_string());
                }
            }
        }
        if !ended {
            return None;
        }
        match format {
            Some(FORMAT) => {}
            Some(f) => {
                s.notes.push(format!("format {f} is not {FORMAT}: values read where known"));
            }
            None => s.notes.push("no format line (format 1 assumed)".into()),
        }
        Some(s)
    }

    pub fn to_text(&self) -> String {
        let mut o = String::new();
        o.push_str("# SWFii Developer Settings. Change them in SWFii: game list > 1 (Settings) > 2 (Developer Settings).\n");
        o.push_str("# Hand edits are allowed: one 'key = value' per line; see the values listed in the comments.\n");
        o.push_str(&format!("format = {FORMAT}\n"));
        for (i, d) in DEFS.iter().enumerate() {
            let vals: Vec<&str> = d.choices.iter().map(|c| c.value).collect();
            o.push_str(&format!("# {} ({}; default {}): {}\n", d.label, vals.join(" | "), d.choices[d.default].value, d.applies.text()));
            o.push_str(&format!("{} = {}\n", d.key, d.choices[self.values[i]].value));
        }
        for u in &self.unknown {
            o.push_str(u);
            o.push('\n');
        }
        o.push_str("# end\n");
        o
    }

    pub fn value(&self, key: &str) -> &'static str {
        let i = def_index(key).expect("known setting");
        DEFS[i].choices[self.values[i]].value
    }

    pub fn legacy_honored(&self) -> bool {
        self.value(LEGACY_KEY) == "honor"
    }

    /// Virtual marker files of the current values.
    pub fn markers(&self) -> BTreeSet<&'static str> {
        let mut m = BTreeSet::new();
        for (i, d) in DEFS.iter().enumerate() {
            for f in d.choices[self.values[i]].markers {
                m.insert(*f);
            }
        }
        m
    }

    /// Values that differ from the defaults, "key=value" (diagnostics).
    pub fn changed(&self) -> Vec<String> {
        DEFS.iter().enumerate().filter(|(i, d)| self.values[*i] != d.default)
            .map(|(i, d)| format!("{}={}", d.key, d.choices[self.values[i]].value)).collect()
    }
}

fn clip(s: &str) -> String {
    s.chars().take(40).collect()
}

/// A legacy marker file name: m<digits>...txt (lower case), or one of the older names without the m prefix.
pub fn is_marker_name(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    if !n.ends_with(".txt") {
        return false;
    }
    let b = n.as_bytes();
    b.len() > 5 && b[0] == b'm' && b[1].is_ascii_digit() && (n.contains("-off") || n.contains("-on") || n.contains("-trace") || n.contains("-restart") || n.contains("-tile"))
}

/// Which settings a legacy file overrides (for the "overridden by" notes): the setting whose non-default choice names it.
pub fn setting_of_marker(name: &str) -> Option<(usize, usize)> {
    for (i, d) in DEFS.iter().enumerate() {
        for (j, c) in d.choices.iter().enumerate() {
            if c.markers.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                return Some((i, j));
            }
        }
    }
    None
}

/// The state used by `marker()`: settings + the legacy marker files found in the folder (lower case).
pub struct State {
    pub settings: Settings,
    pub legacy: BTreeSet<String>,
    pub dir: String,
}

pub(crate) static STATE: Mutex<Option<State>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the settings file of `dir` (the wiiflash folder): file, else a complete backup, else defaults.
pub fn read_settings(dir: &str) -> Settings {
    let rd = |p: &str| std::fs::read_to_string(format!("{dir}/{p}")).ok();
    let main = rd(FILE);
    if let Some(t) = main.as_deref() {
        if let Some(mut s) = Settings::parse(t) {
            s.source = "file";
            return s;
        }
    }
    for (p, src) in [(TMP, "unfinished save"), (BAK, "backup")] {
        if let Some(mut s) = rd(p).as_deref().and_then(Settings::parse) {
            s.source = if src == "backup" { "backup" } else { "file" };
            s.notes.push(format!("{FILE} {}: {src} used", if main.is_some() { "incomplete" } else { "missing" }));
            return s;
        }
    }
    let mut s = Settings::default();
    if main.is_some() {
        s.notes.push(format!("{FILE} incomplete and no backup: defaults used"));
    }
    s
}

/// Legacy marker files in `dir` (one directory listing).
pub fn scan_legacy(dir: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if is_marker_name(&n) {
                out.insert(n);
            }
        }
    }
    out
}

/// Start-up: settings and legacy files of `dir`. Before any switch is read.
pub fn load(dir: &str) {
    let settings = read_settings(dir);
    let legacy = scan_legacy(dir);
    *lock() = Some(State { settings, legacy, dir: dir.to_string() });
}

#[cfg(target_os = "rvl-ios")]
pub fn load_wii() {
    load("sd:/wiiflash");
}

/// Is the marker `name` (a file name in the wiiflash folder, e.g. "m116-relaunch-off.txt") in force? True when the
/// Developer Settings stand for it, or (legacy files honored) the file exists. Without `load` (PC tools, tests): the
/// file alone, as before M141.
pub fn marker_in(dir: &str, name: &str) -> bool {
    let g = lock();
    match g.as_ref() {
        Some(s) if s.dir == dir => {
            let n = name.to_ascii_lowercase();
            if !is_marker_name(&n) {
                // not a switch (plan/content files): the card decides, as before
                return std::fs::metadata(format!("{dir}/{name}")).is_ok();
            }
            s.settings.markers().iter().any(|m| m.eq_ignore_ascii_case(&n)) || (s.settings.legacy_honored() && s.legacy.contains(&n))
        }
        _ => std::fs::metadata(format!("{dir}/{name}")).is_ok(),
    }
}

/// `marker_in` for the Wii's folder.
pub fn marker(name: &str) -> bool {
    marker_in("sd:/wiiflash", name)
}

/// Current settings (a copy).
pub fn settings() -> Settings {
    lock().as_ref().map(|s| s.settings.clone()).unwrap_or_default()
}

pub fn legacy_files() -> Vec<String> {
    lock().as_ref().map(|s| s.legacy.iter().cloned().collect()).unwrap_or_default()
}

/// Saves `s` atomically (tmp, read back, old -> bak, tmp -> file) and makes it the current settings. Err = nothing
/// changed on the card except possibly a stray .tmp (ignored at the next start because the file is complete).
pub fn save_in(dir: &str, s: &Settings) -> Result<(), String> {
    let text = s.to_text();
    let p = |f: &str| format!("{dir}/{f}");
    let _ = std::fs::create_dir_all(p("config"));
    std::fs::write(p(TMP), text.as_bytes()).map_err(|e| format!("write: {e}"))?;
    match std::fs::read_to_string(p(TMP)) {
        Ok(t) if t == text => {}
        _ => return Err("read-back of the new file did not match".into()),
    }
    let _ = std::fs::remove_file(p(BAK));
    if std::fs::metadata(p(FILE)).is_ok() {
        std::fs::rename(p(FILE), p(BAK)).map_err(|e| format!("backup: {e}"))?;
    }
    std::fs::rename(p(TMP), p(FILE)).map_err(|e| format!("rename: {e}"))?;
    let mut g = lock();
    if let Some(st) = g.as_mut() {
        st.settings = s.clone();
        st.settings.source = "file";
        st.settings.notes.clear();
    }
    Ok(())
}

/// Lines for diagnostic exports and the session log.
pub fn report_lines() -> Vec<String> {
    let g = lock();
    let Some(st) = g.as_ref() else { return vec!["Developer settings: not loaded".into()] };
    let ch = st.settings.changed();
    let mut v = vec![format!("Developer settings ({}): {}", st.settings.source, if ch.is_empty() { "all defaults".to_string() } else { ch.join(", ") })];
    if !st.legacy.is_empty() {
        let l: Vec<&str> = st.legacy.iter().map(String::as_str).collect();
        v.push(format!("Legacy marker files ({}): {}", if st.settings.legacy_honored() { "HONORED" } else { "ignored" }, l.join(" ")));
    }
    for n in &st.settings.notes {
        v.push(format!("Developer settings note: {n}"));
    }
    v
}

/// Mission 144 (L1/L2): every setting with its effective value, whether it is the default, when a change takes
/// effect, and a legacy marker file that overrides it (exports and the session log; M141 listed only changed ones).
pub fn all_lines() -> Vec<String> {
    let g = lock();
    let Some(st) = g.as_ref() else { return vec!["Developer settings: not loaded".into()] };
    let short = |a: Applies| match a {
        Applies::Now => "immediate",
        Applies::NextGame => "next game",
        Applies::Restart => "restart",
    };
    let mut v = Vec::with_capacity(DEFS.len());
    for (i, d) in DEFS.iter().enumerate() {
        let k = st.settings.values[i];
        let ov = overridden_by(&st.settings, &st.legacy, i).map(|f| format!(", overridden by {f}")).unwrap_or_default();
        v.push(format!("{}={} ({}, {}{ov})", d.key, d.choices[k].value, if k == d.default { "default" } else { "CHANGED" }, short(d.applies)));
    }
    v
}

/// Developer Settings rows of a group: setting indices.
pub fn group_rows(group: usize) -> Vec<usize> {
    DEFS.iter().enumerate().filter(|(_, d)| d.group == group).map(|(i, _)| i).collect()
}

/// For a setting: the legacy file (found on the card, honored) that forces a different value, if any.
pub fn overridden_by(settings: &Settings, legacy: &BTreeSet<String>, i: usize) -> Option<String> {
    if !settings.legacy_honored() {
        return None;
    }
    legacy.iter().find(|f| matches!(setting_of_marker(f), Some((k, j)) if k == i && j != settings.values[i])).cloned()
}

pub fn legacy_set() -> BTreeSet<String> {
    lock().as_ref().map(|s| s.legacy.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let s = Settings::default();
        let t = s.to_text();
        let p = Settings::parse(&t).expect("complete");
        assert_eq!(p.values, s.values);
        assert!(p.notes.is_empty(), "{:?}", p.notes);
        assert!(s.markers().is_empty());
        assert!(s.changed().is_empty());
    }

    #[test]
    fn invalid_unknown_and_truncated() {
        let t = "format = 1\nreturn_mode = sideways\nfuture_thing = 3\ntile_size = 256\n# end\n";
        let s = Settings::parse(t).unwrap();
        assert_eq!(s.value("return_mode"), "auto");
        assert_eq!(s.value("tile_size"), "256");
        assert_eq!(s.unknown, vec!["future_thing = 3".to_string()]);
        assert_eq!(s.notes.len(), 2);
        assert!(s.to_text().contains("future_thing = 3"));
        assert!(Settings::parse("format = 1\nreturn_mode = direct\n").is_none(), "no end line = not trusted");
        assert!(s.markers().contains("m140-tile-256.txt"));
    }

    #[test]
    fn save_backup_recovery_and_markers() {
        let d = std::env::temp_dir().join(format!("swfii-devcfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let dir = d.to_string_lossy().replace('\\', "/");
        std::fs::write(format!("{dir}/m140-tiles-on.txt"), b"").unwrap();
        std::fs::write(format!("{dir}/notes.txt"), b"x").unwrap();
        load(&dir);
        assert_eq!(legacy_files(), vec!["m140-tiles-on.txt".to_string()]);
        assert!(marker_in(&dir, "m140-tiles-on.txt"), "legacy honored by default");
        assert!(!marker_in(&dir, "m116-relaunch-off.txt"));
        let mut s = settings();
        s.values[def_index("return_mode").unwrap()] = 1;
        save_in(&dir, &s).unwrap();
        assert!(marker_in(&dir, "m116-relaunch-off.txt"));
        // a second save keeps the first as the backup; a cut-off file falls back to it
        s.values[def_index("restart_trace").unwrap()] = 1;
        save_in(&dir, &s).unwrap();
        std::fs::write(format!("{dir}/{FILE}"), b"format = 1\nreturn_mode = restart\n").unwrap();
        let r = read_settings(&dir);
        assert_eq!(r.source, "backup");
        assert_eq!(r.value("return_mode"), "direct");
        assert_eq!(r.value("restart_trace"), "off");
        // ignore legacy files: only the settings count
        let li = def_index(LEGACY_KEY).unwrap();
        s.values[li] = 1;
        save_in(&dir, &s).unwrap();
        assert!(!marker_in(&dir, "m140-tiles-on.txt"));
        assert!(report_lines().iter().any(|l| l.contains("ignored")));
        let ob = overridden_by(&Settings { values: settings().values.iter().enumerate().map(|(i, v)| if i == li { 0 } else { *v }).collect(), ..Settings::default() }, &legacy_set(), def_index("oversized_bitmaps").unwrap());
        assert_eq!(ob.as_deref(), Some("m140-tiles-on.txt"));
        let _ = std::fs::remove_dir_all(&d);
        *lock() = None;
    }

    #[test]
    fn marker_names() {
        assert!(is_marker_name("m116-relaunch-off.txt"));
        assert!(is_marker_name("M140-TILES-ON.TXT"));
        assert!(is_marker_name("m138-restart-trace.txt"));
        assert!(!is_marker_name("notes.txt"));
        assert!(!is_marker_name("m130-census.txt"), "a plan file is no marker");
        assert!(!is_marker_name("swfii.txt"));
    }
}
