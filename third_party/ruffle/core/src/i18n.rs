// WiiFlash Mission 102: the core texts are looked up in a fixed en-US table instead of a fluent-templates
// `static_loader!`. The loader pulled ~1 MB of code into the Wii program (fluent-templates -> ignore -> globset ->
// regex-automata/regex-syntax/aho-corasick, plus fluent-bundle) for twelve context-menu captions. SWFii's UiBackend
// always reports en-US (src/ui.rs), so every caption is the same string the loader returned: the en-US messages are
// plain text (no placeables, no selectors), which Fluent returns unchanged. The test below checks the table against
// assets/texts/en-US/context_menu.ftl line by line. Unknown ids behave as before (error log + the id itself).
use crate::backend::ui::LanguageIdentifier;

const EN_US: &[(&str, &str)] = &[
    ("context-menu-play", "Play"),
    ("context-menu-rewind", "Rewind"),
    ("context-menu-forward", "Forward"),
    ("context-menu-back", "Back"),
    ("context-menu-quality-low", "Quality: Low"),
    ("context-menu-quality-medium", "Quality: Medium"),
    ("context-menu-quality-high", "Quality: High"),
    ("context-menu-cut", "Cut"),
    ("context-menu-copy", "Copy"),
    ("context-menu-paste", "Paste"),
    ("context-menu-delete", "Delete"),
    ("context-menu-select-all", "Select All"),
];

pub fn core_text(_language: &LanguageIdentifier, id: &str) -> String {
    match EN_US.iter().find(|(k, _)| *k == id) {
        Some((_, v)) => (*v).to_string(),
        None => {
            tracing::error!("Unknown core text id '{id}'");
            id.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn m102_table_equals_the_en_us_ftl() {
        let ftl = include_str!("../assets/texts/en-US/context_menu.ftl");
        let mut from_ftl: Vec<(String, String)> = Vec::new();
        for line in ftl.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let (k, v) = l.split_once(" = ").expect("plain `id = text` message");
            assert!(!v.contains('{') && !line.starts_with(' '), "no placeables or multi-line values");
            from_ftl.push((k.to_string(), v.to_string()));
        }
        let table: Vec<(String, String)> = super::EN_US.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(table, from_ftl);
        let us = crate::backend::ui::US_ENGLISH.clone();
        assert_eq!(super::core_text(&us, "context-menu-select-all"), "Select All");
        assert_eq!(super::core_text(&us, "no-such-id"), "no-such-id");
    }
}
