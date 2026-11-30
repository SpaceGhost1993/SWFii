//! Mission14 focus notification adapter; all other behavior preserves NullUiBackend.
use ruffle_core::backend::ui::*;
use ruffle_core::font::FontQuery;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use url::Url;
#[derive(Default)]
pub struct KeyboardFocus { pub focused:AtomicBool, pub request:AtomicBool }
impl KeyboardFocus { pub fn take_request(&self)->bool {self.request.swap(false,Ordering::Relaxed)} }
pub struct WiiUi { pub state:Arc<KeyboardFocus> }
impl UiBackend for WiiUi {
    fn mouse_visible(&self) -> bool {
        true
    }

    fn set_mouse_visible(&mut self, _visible: bool) {}

    fn set_mouse_cursor(&mut self, _cursor: MouseCursor) {}

    fn clipboard_content(&mut self) -> String {
        "".into()
    }

    fn set_clipboard_content(&mut self, _content: String) {}

    fn set_fullscreen(&mut self, _is_full: bool) -> Result<(), FullscreenError> {
        Ok(())
    }

    fn display_root_movie_download_failed_message(&self, _invalid_swf: bool, _fetch_error: String) {
    }

    fn message(&self, _message: &str) {}

    fn display_unsupported_video(&self, _url: Url) {}

    /// Mission 117 (C4): the optional extra fallback font (src/m117.rs extra_font_file); no other device fonts.
    fn load_device_font(&self, query: &FontQuery, register: &mut dyn FnMut(FontDefinition)) {
        if query.name != ruffle_core::font::WIIFLASH_M117_EXTRA_FONT_NAME {
            return;
        }
        if let Some(data) = crate::m117::extra_font_file() {
            register(FontDefinition::FontFile {
                name: query.name.clone(),
                is_bold: false,
                is_italic: false,
                data: ruffle_core::font::FontFileData::new(data),
                index: 0,
            });
        }
    }

    fn sort_device_fonts(
        &self,
        _query: &FontQuery,
        _register: &mut dyn FnMut(FontDefinition),
    ) -> Vec<FontQuery> {
        Vec::new()
    }

    fn open_virtual_keyboard(&self) { if !self.state.focused.swap(true, Ordering::Relaxed) { self.state.request.store(true, Ordering::Relaxed); } }

    fn close_virtual_keyboard(&self) { self.state.focused.store(false, Ordering::Relaxed); self.state.request.store(false, Ordering::Relaxed); }

    fn language(&self) -> LanguageIdentifier {
        US_ENGLISH.clone()
    }

    fn display_file_open_dialog(
        &mut self,
        _filters: Vec<FileFilter>,
    ) -> Option<DialogResultFuture> {
        Some(Box::pin(async move { Ok(FileDialogResult::Canceled) }))
    }

    fn display_file_open_dialog_multiple(
        &mut self,
        _filters: Vec<FileFilter>,
    ) -> Option<MultiDialogResultFuture> {
        Some(Box::pin(async move { Ok(MultiFileDialogResult::Canceled) }))
    }

    fn close_file_dialog(&mut self) {}

    fn display_file_save_dialog(
        &mut self,
        _file_name: String,
        _domain: String,
    ) -> Option<DialogResultFuture> {
        None
    }
}

#[cfg(test)] mod tests {
 use super::*;
 #[test] fn focus_requests_once_until_closed() {
  let state=Arc::new(KeyboardFocus::default());let ui=WiiUi{state:state.clone()};
  ui.open_virtual_keyboard();assert!(state.take_request());
  ui.open_virtual_keyboard();assert!(!state.take_request());
  ui.close_virtual_keyboard();assert!(!state.focused.load(Ordering::Relaxed));
  ui.open_virtual_keyboard();assert!(state.take_request());
 }
}
