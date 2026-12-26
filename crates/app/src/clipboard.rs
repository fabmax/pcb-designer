//! The system clipboard. egui writes it (`ctx.copy_text`) and hands keyboard pastes over
//! as `Event::Paste` or `Event::PasteImage`; menu picks read it here.

/// The clipboard's text, if it has any.
#[cfg(not(target_arch = "wasm32"))]
pub fn read() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// A browser only hands the clipboard over in a paste event (see the module docs).
#[cfg(target_arch = "wasm32")]
pub fn read() -> Option<String> {
    None
}

/// The event egui makes of a paste: the text, else an image, else no text.
pub fn paste() -> egui::Event {
    if let Some(text) = read().filter(|t| !t.is_empty()) {
        return egui::Event::Paste(text);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(i) = arboard::Clipboard::new().ok().and_then(|mut c| c.get_image().ok()) {
        let image = egui::ColorImage::from_rgba_unmultiplied([i.width, i.height], &i.bytes);
        return egui::Event::PasteImage(std::sync::Arc::new(image));
    }
    egui::Event::Paste(String::new())
}
