//! Terminal output for package operations.
//!
//! There is no bottom dock any more (removed by user request): output
//! streams into the full-page **Terminal** sidebar tab, which replaces
//! the main section. Starting an install/update switches to that page
//! automatically. The view shares one `TextBuffer`, so all views stay
//! in sync if more are added later.

use gtk4::prelude::*;
use gtk4::{TextBuffer, TextView};

pub struct TerminalPanel {
    buffer: TextBuffer,
    /// All views on the shared buffer; `append` auto-scrolls each one.
    views: Vec<TextView>,
}

impl TerminalPanel {
    pub fn new() -> Self {
        TerminalPanel { buffer: TextBuffer::new(None), views: Vec::new() }
    }

    /// The full-size terminal page (replaces the main section).
    pub fn full_view(&mut self) -> gtk4::ScrolledWindow {
        let view = TextView::builder()
            .buffer(&self.buffer)
            .editable(false)
            .cursor_visible(false)
            .wrap_mode(gtk4::WrapMode::Char)
            .hexpand(true)
            .vexpand(true)
            .build();
        view.add_css_class("monospace");
        self.views.push(view.clone());
        gtk4::ScrolledWindow::builder()
            .child(&view)
            .hexpand(true)
            .vexpand(true)
            .build()
    }

    pub fn clear(&self) {
        self.buffer.set_text("");
    }

    pub fn append(&self, text: &str) {
        let mut iter = self.buffer.end_iter();
        self.buffer.insert(&mut iter, text);
        // Scroll every view to the bottom after layout settles.
        for view in &self.views {
            let view = view.clone();
            gtk4::glib::timeout_add_local_once(std::time::Duration::from_millis(10), move || {
                if let Some(adj) = view.vadjustment() {
                    adj.set_value(adj.upper());
                }
            });
        }
    }
}
