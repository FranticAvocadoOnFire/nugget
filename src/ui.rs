//! Nugget Software UI: a GNOME-Software-style GTK4/libadwaita frontend.
//!
//! Layout: header bar with search, sidebar (Explore / Installed /
//! Updates / Terminal), boxed package rows, and a bottom app-info
//! panel. Operations stream into the full-page Terminal tab (see
//! `terminal.rs`), which the UI switches to automatically; no
//! operation opens a new terminal window.

use crate::backend::{self, Pkg};
use crate::github::{self, GhRepo};
use crate::terminal::TerminalPanel;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::rc::Rc;

enum TaskMsg {
    Line(String),
    Done(i32),
}

struct Ui {
    window: adw::ApplicationWindow,
    sidebar: gtk4::ListBox,
    stack: gtk4::Stack,
    search: gtk4::SearchEntry,
    update_count_label: gtk4::Label,
    explore_list: gtk4::ListBox,
    installed_list: gtk4::ListBox,
    updates_list: gtk4::ListBox,
    github_list: gtk4::ListBox,
    github_repos: RefCell<Vec<GhRepo>>,
    github_query: RefCell<String>,
    detail_icon: gtk4::Image,
    detail_title: gtk4::Label,
    detail_summary: gtk4::Label,
    detail_meta: gtk4::Label,
    detail_btn: gtk4::Button,
    detail_pkg: RefCell<Option<Pkg>>,
    /// Bottom app-info panel, revealed when a package is selected.
    info_panel: gtk4::Revealer,
    current_page: RefCell<String>,
    explore_pkgs: RefCell<Vec<Pkg>>,
    cat_buttons: RefCell<Vec<gtk4::ToggleButton>>,
    last_notified: RefCell<Option<usize>>,
    search_token: RefCell<u64>,
    busy: RefCell<bool>,
    terminal: TerminalPanel,
}

pub fn run() {
    let app = adw::Application::new(
        Some("org.greennugget.Software"),
        gtk4::gio::ApplicationFlags::empty(),
    );
    app.connect_activate(|app| build(app));
    app.run();
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Run blocking backend work off the main thread, then apply on the UI thread.
fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::MainContext::default().spawn_local(async move {
        if let Ok(v) = rx.recv().await {
            done(v);
        }
    });
}

fn sidebar_row(icon: &str, label: &str) -> gtk4::ListBoxRow {
    let img = gtk4::Image::builder().icon_name(icon).pixel_size(18).build();
    let lab = gtk4::Label::new(Some(label));
    lab.set_hexpand(true);
    lab.set_xalign(0.0);
    let bx = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    bx.set_margin_start(12);
    bx.set_margin_end(12);
    bx.set_margin_top(10);
    bx.set_margin_bottom(10);
    bx.append(&img);
    bx.append(&lab);
    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&bx));
    row
}

fn page_header(title: &str, subtitle: &str) -> gtk4::Box {
    let t = gtk4::Label::new(Some(title));
    t.add_css_class("title-3");
    t.set_xalign(0.0);
    let s = gtk4::Label::new(Some(subtitle));
    s.add_css_class("dim-label");
    s.set_xalign(0.0);
    let bx = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    bx.set_margin_start(18);
    bx.set_margin_end(18);
    bx.set_margin_top(16);
    bx.set_margin_bottom(10);
    bx.append(&t);
    bx.append(&s);
    bx
}

fn make_list_page(header: gtk4::Box) -> (gtk4::Box, gtk4::ListBox) {
    let list = gtk4::ListBox::new();
    list.set_selection_mode(gtk4::SelectionMode::None);
    list.add_css_class("boxed-list");
    list.set_margin_start(18);
    list.set_margin_end(18);
    list.set_margin_top(6);
    list.set_margin_bottom(18);
    let scrolled = gtk4::ScrolledWindow::builder()
        .child(&list)
        .hexpand(true)
        .vexpand(true)
        .build();
    let bx = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    bx.set_hexpand(true);
    bx.set_vexpand(true);
    bx.append(&header);
    bx.append(&scrolled);
    (bx, list)
}

fn build(app: &adw::Application) {
    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some("Nugget Software"));
    window.set_icon_name(Some("org.greennugget.Software"));
    window.set_default_size(1120, 760);

    // --- Header bar: search (title widget) + terminal toggle ----------
    let search = gtk4::SearchEntry::builder()
        .placeholder_text("Search packages…")
        .hexpand(true)
        .build();
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&search));

    // --- Sidebar ---------------------------------------------------------
    let sidebar = gtk4::ListBox::new();
    sidebar.set_selection_mode(gtk4::SelectionMode::Single);
    sidebar.append(&sidebar_row("system-search-symbolic", "Explore"));
    sidebar.append(&sidebar_row("emblem-ok-symbolic", "Installed"));
    let updates_row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    updates_row_box.set_margin_start(12);
    updates_row_box.set_margin_end(12);
    updates_row_box.set_margin_top(10);
    updates_row_box.set_margin_bottom(10);
    let up_img = gtk4::Image::builder()
        .icon_name("software-update-available-symbolic")
        .pixel_size(18)
        .build();
    let up_lab = gtk4::Label::new(Some("Updates"));
    up_lab.set_hexpand(true);
    up_lab.set_xalign(0.0);
    let update_count_label = gtk4::Label::new(None);
    update_count_label.add_css_class("dim-label");
    updates_row_box.append(&up_img);
    updates_row_box.append(&up_lab);
    updates_row_box.append(&update_count_label);
    let updates_row = gtk4::ListBoxRow::new();
    updates_row.set_child(Some(&updates_row_box));
    sidebar.append(&updates_row);
    sidebar.append(&sidebar_row("utilities-terminal-symbolic", "Terminal"));
    sidebar.append(&sidebar_row("web-browser-symbolic", "GitHub"));
    sidebar.set_size_request(190, -1);
    if let Some(first) = sidebar.row_at_index(0) {
        sidebar.select_row(Some(&first));
    }

    // --- Pages -----------------------------------------------------------
    // Terminal created early: its full-page view goes into the stack.
    let mut terminal = TerminalPanel::new();
    let term_view = terminal.full_view();
    let clear_terminal_btn = gtk4::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text("Clear terminal")
        .build();
    let term_title = gtk4::Label::new(Some("Terminal"));
    term_title.add_css_class("title-3");
    term_title.set_xalign(0.0);
    term_title.set_hexpand(true);
    let term_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    term_header.set_margin_start(18);
    term_header.set_margin_end(18);
    term_header.set_margin_top(16);
    term_header.set_margin_bottom(10);
    term_header.append(&term_title);
    term_header.append(&clear_terminal_btn);
    let terminal_page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    terminal_page.set_hexpand(true);
    terminal_page.set_vexpand(true);
    terminal_page.append(&term_header);
    terminal_page.append(&term_view);
    let (explore_page, explore_list) = make_list_page(page_header(
        "Explore",
        "Arch official repositories + Chaotic-AUR",
    ));
    // Category chips between the page header and the list.
    let cats = gtk4::FlowBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .min_children_per_line(3)
        .max_children_per_line(10)
        .column_spacing(6)
        .row_spacing(6)
        .build();
    cats.set_margin_start(18);
    cats.set_margin_end(18);
    cats.set_margin_top(4);
    cats.set_margin_bottom(10);
    let all_cat_btn = gtk4::ToggleButton::with_label("All");
    all_cat_btn.set_active(true);
    let mut cat_buttons: Vec<gtk4::ToggleButton> = vec![all_cat_btn.clone()];
    cats.append(&all_cat_btn);
    for (label, _) in backend::CATEGORIES {
        let b = gtk4::ToggleButton::with_label(*label);
        b.set_group(Some(&all_cat_btn));
        cats.append(&b);
        cat_buttons.push(b);
    }
    if let Some(header_child) = explore_page.first_child() {
        explore_page.insert_child_after(&cats, Some(&header_child));
    }
    let (installed_page, installed_list) = make_list_page(page_header(
        "Installed",
        "Explicitly installed packages (pacman -Qe)",
    ));
    let (updates_page, updates_list) = make_list_page(page_header(
        "Updates",
        "Full system upgrade only — no partial upgrades (blueprint §6.3)",
    ));
    let (github_page, github_list) = make_list_page(page_header(
        "GitHub",
        "Search GitHub above, then clone → build → install. Nothing runs without your confirmation.",
    ));
    // "Update All" button in the updates page header area.
    let update_all_btn = gtk4::Button::with_label("Update All");
    update_all_btn.add_css_class("suggested-action");
    update_all_btn.set_halign(gtk4::Align::Start);
    update_all_btn.set_margin_start(18);
    update_all_btn.set_margin_bottom(6);
    updates_page.append(&update_all_btn);

    // Bottom app-info panel: populated when a package is selected,
    // docked under the list (full width) instead of a separate page.
    let detail_title = gtk4::Label::new(None);
    detail_title.add_css_class("title-3");
    detail_title.set_xalign(0.0);
    let detail_summary = gtk4::Label::new(None);
    detail_summary.add_css_class("dim-label");
    detail_summary.set_xalign(0.0);
    detail_summary.set_wrap(true);
    detail_summary.set_hexpand(true);
    let close_info_btn = gtk4::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Hide details")
        .build();
    close_info_btn.add_css_class("flat");
    close_info_btn.set_valign(gtk4::Align::Start);
    let detail_btn = gtk4::Button::with_label("Install");
    detail_btn.add_css_class("suggested-action");
    detail_btn.set_valign(gtk4::Align::Start);
    let detail_meta = gtk4::Label::new(None);
    detail_meta.set_xalign(0.0);
    detail_meta.set_wrap(true);
    detail_meta.set_hexpand(true);
    detail_meta.set_valign(gtk4::Align::Start);
    let info_icon = gtk4::Image::builder()
        .icon_name("package-x-generic-symbolic")
        .pixel_size(36)
        .build();
    info_icon.set_valign(gtk4::Align::Start);
    let info_titles = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    info_titles.set_hexpand(true);
    info_titles.append(&detail_title);
    info_titles.append(&detail_summary);
    let info_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    info_header.set_margin_start(14);
    info_header.set_margin_end(10);
    info_header.set_margin_top(10);
    info_header.append(&info_icon);
    info_header.append(&info_titles);
    info_header.append(&close_info_btn);
    let info_body = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
    info_body.set_margin_start(62);
    info_body.set_margin_end(18);
    info_body.set_margin_bottom(12);
    info_body.append(&detail_meta);
    info_body.append(&detail_btn);
    let info_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    info_box.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    info_box.append(&info_header);
    info_box.append(&info_body);
    let info_panel = gtk4::Revealer::builder()
        .transition_type(gtk4::RevealerTransitionType::SlideUp)
        .child(&info_box)
        .reveal_child(false)
        .build();

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.add_titled(&explore_page, Some("explore"), "Explore");
    stack.add_titled(&installed_page, Some("installed"), "Installed");
    stack.add_titled(&updates_page, Some("updates"), "Updates");
    stack.add_titled(&terminal_page, Some("terminal"), "Terminal");
    stack.add_titled(&github_page, Some("github"), "GitHub");

    // Draggable paned split: sidebar keeps a sensible minimum, the
    // stack always fills whatever width remains (no blank right side).
    let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
    paned.set_position(216);
    paned.set_wide_handle(true);
    paned.set_hexpand(true);
    paned.set_vexpand(true);
    paned.set_start_child(Some(&sidebar));
    paned.set_end_child(Some(&stack));

    let main_h = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    main_h.set_vexpand(true);
    main_h.append(&paned);

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_size_request(660, 520);
    root.append(&header);
    root.append(&main_h);
    root.append(&info_panel);
    window.set_content(Some(&root));

    // Dark terminal colours (applied to the whole window, scoped to textview).
    let css = gtk4::CssProvider::new();
    css.load_from_data("textview { background: #201f26; color: #e8e6e3; }");
    gtk4::style_context_add_provider_for_display(
        &gtk4::prelude::WidgetExt::display(&window),
        &css,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let ui = Rc::new(Ui {
        window: window.clone(),
        sidebar: sidebar.clone(),
        stack: stack.clone(),
        search: search.clone(),
        update_count_label,
        explore_list: explore_list.clone(),
        installed_list: installed_list.clone(),
        updates_list: updates_list.clone(),
        github_list: github_list.clone(),
        github_repos: RefCell::new(Vec::new()),
        github_query: RefCell::new(String::new()),
        detail_icon: info_icon,
        detail_title,
        detail_summary,
        detail_meta,
        detail_btn: detail_btn.clone(),
        detail_pkg: RefCell::new(None),
        info_panel: info_panel.clone(),
        current_page: RefCell::new("explore".into()),
        explore_pkgs: RefCell::new(Vec::new()),
        cat_buttons: RefCell::new(cat_buttons),
        last_notified: RefCell::new(None),
        search_token: RefCell::new(0),
        busy: RefCell::new(false),
        terminal,
    });

    // --- Signals ---------------------------------------------------------
    {
        let ui_c = ui.clone();
        sidebar.connect_row_selected(move |_, row| {
            let name = match row {
                Some(r) if r.index() == 1 => "installed",
                Some(r) if r.index() == 2 => "updates",
                Some(r) if r.index() == 3 => "terminal",
                Some(r) if r.index() == 4 => "github",
                _ => "explore",
            };
            *ui_c.current_page.borrow_mut() = name.into();
            ui_c.stack.set_visible_child_name(name);
        });
    }
    {
        let ui_c = ui.clone();
        search.connect_search_changed(move |entry| {
            let text = entry.text().to_string();
            // On the GitHub page the header search searches GitHub.
            if *ui_c.current_page.borrow() == "github" {
                load_github(&ui_c, text);
                return;
            }
            ui_c.stack.set_visible_child_name("explore");
            *ui_c.current_page.borrow_mut() = "explore".into();
            // Typing a search leaves category mode.
            for b in ui_c.cat_buttons.borrow().iter() {
                if b.is_active() {
                    b.set_active(false);
                }
            }
            load_explore(&ui_c, text);
        });
    }
    {
        let ui_c = ui.clone();
        clear_terminal_btn.connect_clicked(move |_| ui_c.terminal.clear());
    }
    // Category chips: All -> featured/search, others -> curated lists.
    for (idx, btn) in ui.cat_buttons.borrow().iter().enumerate() {
        let ui_c = ui.clone();
        let label = if idx == 0 {
            "All".to_string()
        } else {
            backend::CATEGORIES[idx - 1].0.to_string()
        };
        btn.connect_toggled(move |b| {
            if !b.is_active() {
                return;
            }
            if label == "All" {
                let text = ui_c.search.text().to_string();
                load_explore(&ui_c, text);
            } else {
                load_category(&ui_c, label.clone());
            }
        });
    }
    {
        let ui_c = ui.clone();
        close_info_btn.connect_clicked(move |_| {
            ui_c.info_panel.set_reveal_child(false);
        });
    }
    {
        let ui_c = ui.clone();
        detail_btn.connect_clicked(move |_| {
            if let Some(pkg) = ui_c.detail_pkg.borrow().clone() {
                if pkg.installed {
                    let (p, a) = backend::remove_command(&pkg.name);
                    run_operation(&ui_c, p, a, None, Some(pkg.name));
                } else {
                    let (p, a) = backend::install_command(&pkg.name);
                    run_operation(&ui_c, p, a, None, Some(pkg.name));
                }
            }
        });
    }
    {
        let ui_c = ui.clone();
        update_all_btn.connect_clicked(move |_| {
            let (p, a) = backend::update_all_command();
            run_operation(&ui_c, p, a, None, None);
        });
    }

    window.present();
    load_explore(&ui, String::new());
    load_installed(&ui);
    load_updates(&ui);
}

fn rebuild_list(list: &gtk4::ListBox, row: Option<gtk4::ListBoxRow>) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    if let Some(r) = row {
        list.append(&r);
    }
}

fn load_explore(ui: &Rc<Ui>, term: String) {
    let token = {
        let mut t = ui.search_token.borrow_mut();
        *t += 1;
        *t
    };
    let ui_c = ui.clone();
    blocking(
        move || {
            if term.trim().is_empty() {
                backend::featured()
            } else {
                backend::search_repos(&term)
            }
        },
        move |result| {
            if *ui_c.search_token.borrow() != token {
                return; // stale search
            }
            match result {
                Ok(pkgs) => apply_explore(&ui_c, pkgs),
                Err(e) => ui_c.terminal.append(&format!("search failed: {e}\n")),
            }
        },
    );
}

fn apply_explore(ui: &Rc<Ui>, mut pkgs: Vec<Pkg>) {
    let total = pkgs.len();
    pkgs.truncate(120);
    *ui.explore_pkgs.borrow_mut() = pkgs.clone();
    rebuild_list(&ui.explore_list, None);
    for pkg in &pkgs {
        ui.explore_list.append(&pkg_row(ui, pkg, "explore"));
    }
    if total > 120 {
        ui.terminal
            .append(&format!("…showing 120 of {total} matches; refine your search\n"));
    }
}

fn load_category(ui: &Rc<Ui>, label: String) {
    let token = {
        let mut t = ui.search_token.borrow_mut();
        *t += 1;
        *t
    };
    let ui_c = ui.clone();
    blocking(
        move || backend::search_category(&label),
        move |result| {
            if *ui_c.search_token.borrow() != token {
                return; // stale
            }
            match result {
                Ok(pkgs) => apply_explore(&ui_c, pkgs),
                Err(e) => ui_c.terminal.append(&format!("category load failed: {e}\n")),
            }
        },
    );
}

fn load_installed(ui: &Rc<Ui>) {
    let ui_c = ui.clone();
    blocking(
        backend::list_installed,
        move |result| match result {
            Ok(pkgs) => {
                rebuild_list(&ui_c.installed_list, None);
                for pkg in &pkgs {
                    ui_c.installed_list.append(&pkg_row(&ui_c, pkg, "installed"));
                }
            }
            Err(e) => ui_c.terminal.append(&format!("installed list failed: {e}\n")),
        },
    );
}

fn load_updates(ui: &Rc<Ui>) {
    let ui_c = ui.clone();
    blocking(
        backend::list_updates,
        move |result| match result {
            Ok(pkgs) => {
                let n = pkgs.len();
                let count_text = if n > 0 { format!("({n})") } else { String::new() };
                ui_c.update_count_label.set_text(&count_text);
                // Desktop notification when the pending count changes
                // to a new non-zero value (not on every refresh).
                if n > 0 {
                    if *ui_c.last_notified.borrow() != Some(n) {
                        *ui_c.last_notified.borrow_mut() = Some(n);
                        let _ = std::process::Command::new("notify-send")
                            .args([
                                "-a",
                                "Nugget Software",
                                "-i",
                                "org.greennugget.Software",
                                "Nugget Software",
                                &format!("{n} updates available — open Nugget Software to upgrade"),
                            ])
                            .spawn();
                    }
                } else {
                    *ui_c.last_notified.borrow_mut() = None;
                }
                rebuild_list(&ui_c.updates_list, None);
                for pkg in &pkgs {
                    ui_c.updates_list.append(&pkg_row(&ui_c, pkg, "updates"));
                }
            }
            Err(e) => ui_c.terminal.append(&format!("updates check failed: {e}\n")),
        },
    );
}

fn pkg_row(ui: &Rc<Ui>, pkg: &Pkg, mode: &str) -> gtk4::ListBoxRow {
    // Real app icon from the package's .desktop file when we found one
    // (name or absolute path — GtkImage resolves both via the theme);
    // generic package glyph otherwise.
    let icon = match &pkg.icon {
        // Absolute paths are extracted icon files: load from file.
        // (GtkImage icon-name does not resolve absolute paths.)
        Some(name) if name.starts_with('/') => gtk4::Image::builder()
            .file(name.as_str())
            .pixel_size(36)
            .build(),
        Some(name) => gtk4::Image::builder()
            .icon_name(name.as_str())
            .pixel_size(36)
            .build(),
        None => gtk4::Image::builder()
            .icon_name("package-x-generic-symbolic")
            .pixel_size(36)
            .build(),
    };

    let name_lab = gtk4::Label::new(None);
    name_lab.set_markup(&format!("<b>{}</b>", esc(&pkg.name)));
    name_lab.set_xalign(0.0);
    name_lab.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    name_lab.set_width_chars(1);
    let text_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    text_box.append(&name_lab);
    if !pkg.summary.is_empty() {
        let sum = gtk4::Label::new(Some(&pkg.summary));
        sum.add_css_class("dim-label");
        sum.set_xalign(0.0);
        sum.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        // width_chars(1)+max_width_chars: prefer up to 70 chars but allow
        // shrinking to the allocation, so buttons never get pushed out.
        sum.set_width_chars(1);
        sum.set_max_width_chars(70);
        text_box.append(&sum);
    }

    let meta_text = if pkg.repo.is_empty() {
        pkg.version.clone()
    } else {
        format!("{} · {}", pkg.repo, pkg.version)
    };
    let meta = gtk4::Label::new(Some(&meta_text));
    meta.add_css_class("dim-label");
    meta.add_css_class("caption-heading");
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    meta.set_width_chars(1);

    let bx = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    bx.set_hexpand(true);
    bx.set_margin_start(14);
    bx.set_margin_end(10);
    bx.set_margin_top(10);
    bx.set_margin_bottom(10);
    bx.append(&icon);
    text_box.set_hexpand(true);
    bx.append(&text_box);
    bx.append(&meta);

    // Action button (updates page intentionally has none: full -Syu only).
    if mode != "updates" {
        let (label, class) = if pkg.installed {
            ("Remove", "destructive-action")
        } else {
            ("Install", "suggested-action")
        };
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class(class);
        let ui_c = ui.clone();
        let name = pkg.name.clone();
        let installed = pkg.installed;
        btn.connect_clicked(move |_| {
            let (p, a) = if installed {
                backend::remove_command(&name)
            } else {
                backend::install_command(&name)
            };
            run_operation(&ui_c, p, a, None, Some(name.clone()));
        });
        bx.append(&btn);
    }

    let details_btn = gtk4::Button::builder()
        .icon_name("go-next-symbolic")
        .tooltip_text("Details")
        .build();
    details_btn.add_css_class("flat");
    let ui_c = ui.clone();
    let pkg_c = pkg.clone();
    details_btn.connect_clicked(move |_| show_detail(&ui_c, &pkg_c));
    bx.append(&details_btn);

    let row = gtk4::ListBoxRow::new();
    row.set_activatable(false);
    row.set_child(Some(&bx));
    row
}

fn show_detail(ui: &Rc<Ui>, pkg: &Pkg) {
    // Info docks at the bottom; the current list page stays visible.
    *ui.detail_pkg.borrow_mut() = Some(pkg.clone());
    match pkg.icon.as_deref() {
        Some(p) if p.starts_with('/') => ui.detail_icon.set_from_file(Some(p)),
        Some(n) => ui.detail_icon.set_icon_name(Some(n)),
        None => ui
            .detail_icon
            .set_icon_name(Some("package-x-generic-symbolic")),
    }
    ui.detail_title.set_text(&pkg.name);
    ui.detail_summary.set_text(if pkg.summary.is_empty() {
        "Loading details…"
    } else {
        &pkg.summary
    });
    ui.detail_meta.set_text("Loading details from pacman -Si…");
    set_detail_btn(ui, pkg.installed);
    ui.info_panel.set_reveal_child(true);

    let ui_c = ui.clone();
    let name = pkg.name.clone();
    let name_for_work = name.clone();
    blocking(
        move || backend::detail(&name_for_work),
        move |result| {
            // Ignore if the user navigated to a different package meanwhile.
            let still = ui_c
                .detail_pkg
                .borrow()
                .as_ref()
                .map(|p| p.name == name)
                .unwrap_or(false);
            if !still {
                return;
            }
            match result {
                Ok(d) => {
                    if !d.description.is_empty() {
                        ui_c.detail_summary.set_text(&d.description);
                    }
                    let mut lines = vec![
                        format!("Version:       {}", d.version),
                        format!(
                            "Repository:    {}",
                            if d.repo.is_empty() { "installed locally" } else { &d.repo }
                        ),
                        format!("Download size: {}", d.download_size),
                        format!("Installed size:{}", d.installed_size),
                        format!("Licenses:      {}", d.licenses.join(" ")),
                    ];
                    if !d.groups.is_empty() {
                        lines.push(format!("Groups:        {}", d.groups.join(" ")));
                    }
                    if !d.depends.is_empty() {
                        let mut deps = d.depends.clone();
                        deps.truncate(24);
                        lines.push(format!("Depends on:    {}", deps.join(", ")));
                    }
                    if !d.optional_deps.is_empty() {
                        let mut deps = d.optional_deps.clone();
                        deps.truncate(16);
                        lines.push(format!("Optional:      {}", deps.join(", ")));
                    }
                    if !d.conflicts.is_empty() {
                        lines.push(format!("Conflicts:     {}", d.conflicts.join(", ")));
                    }
                    if !d.provides.is_empty() {
                        lines.push(format!("Provides:      {}", d.provides.join(", ")));
                    }
                    if let Some(n) = d.files {
                        lines.push(format!("Files:         {n} (installed)"));
                    }
                    ui_c.detail_meta.set_text(&lines.join("\n"));
                }
                Err(e) => ui_c.detail_meta.set_text(&format!("Details failed: {e}")),
            }
        },
    );
}

fn set_detail_btn(ui: &Ui, installed: bool) {
    if installed {
        ui.detail_btn.set_label("Remove");
        ui.detail_btn.remove_css_class("suggested-action");
        ui.detail_btn.add_css_class("destructive-action");
    } else {
        ui.detail_btn.set_label("Install");
        ui.detail_btn.remove_css_class("destructive-action");
        ui.detail_btn.add_css_class("suggested-action");
    }
}

/// Run a mutating command, streaming output into the Terminal page.
/// `detail_pkg` names the package whose detail/rows must refresh after.
fn run_operation(
    ui: &Rc<Ui>,
    prog: String,
    args: Vec<String>,
    cwd: Option<std::path::PathBuf>,
    detail_pkg: Option<String>,
) {
    if *ui.busy.borrow() {
        ui.terminal
            .append("\n[nugget] another operation is running — wait for it to finish\n");
        return;
    }
    *ui.busy.borrow_mut() = true;
    // Switch to the full Terminal page so the operation is visible
    // (there is no bottom dock any more).
    *ui.current_page.borrow_mut() = "terminal".into();
    ui.stack.set_visible_child_name("terminal");
    if let Some(row) = ui.sidebar.row_at_index(3) {
        ui.sidebar.select_row(Some(&row));
    }
    ui.terminal
        .append(&format!("\n$ {} {}\n", prog, args.join(" ")));

    let mut cmd = std::process::Command::new(&prog);
    cmd.args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(dir) = &cwd {
        cmd.current_dir(dir);
    }

    let (tx, rx) = async_channel::unbounded::<TaskMsg>();
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            ui.terminal.append(&format!("failed to start {prog}: {e}\n"));
            *ui.busy.borrow_mut() = false;
            return;
        }
    };

    let mut child = child;
    let readers = (tx.clone(), tx.clone());
    let mut handles = Vec::new();
    if let Some(out) = child.stdout.take() {
        let t = readers.0.clone();
        handles.push(std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = t.send_blocking(TaskMsg::Line(line));
            }
        }));
    }
    if let Some(err) = child.stderr.take() {
        let t = readers.1.clone();
        handles.push(std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = t.send_blocking(TaskMsg::Line(line));
            }
        }));
    }
    std::thread::spawn(move || {
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        for h in handles {
            let _ = h.join();
        }
        let _ = tx.send_blocking(TaskMsg::Done(code));
    });

    let ui_c = ui.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Ok(msg) = rx.recv().await {
            match msg {
                TaskMsg::Line(l) => ui_c.terminal.append(&format!("{l}\n")),
                TaskMsg::Done(code) => {
                    ui_c.terminal
                        .append(&format!("\n== finished with exit code {code} ==\n"));
                    *ui_c.busy.borrow_mut() = false;
                    if let Some(name) = &detail_pkg {
                        // Take the pkg out first (dropping the borrow)
                        // before re-borrowing to put it back — holding
                        // the if-let guard across `borrow_mut()` panics
                        // with "RefCell already borrowed" (hit in cargo
                        // run 2026-12-10, ui.rs detail-refresh path).
                        let mut taken = ui_c.detail_pkg.borrow_mut().take();
                        if let Some(p) = taken.as_mut() {
                            if &p.name == name {
                                p.installed = !p.installed;
                                set_detail_btn(&ui_c, p.installed);
                            }
                        }
                        if taken.is_some() {
                            *ui_c.detail_pkg.borrow_mut() = taken;
                        }
                    }
                    let text = ui_c.search.text().to_string();
                    load_explore(&ui_c, text);
                    load_installed(&ui_c);
                    load_updates(&ui_c);
                    // Re-probe GitHub clone/build/install states locally
                    // (no new API search — respects rate limits).
                    if !ui_c.github_repos.borrow().is_empty() {
                        render_github_list(&ui_c);
                    }
                    break;
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// GitHub page
// ---------------------------------------------------------------------------

fn fmt_count(n: u64) -> String {
    if n >= 1000 {
        let v = n as f64 / 1000.0;
        if v >= 100.0 {
            format!("{v:.0}k")
        } else {
            format!("{v:.1}k").trim_end_matches(".0").to_string()
        }
    } else {
        n.to_string()
    }
}

fn load_github(ui: &Rc<Ui>, query: String) {
    if query.trim().is_empty() {
        ui.github_repos.borrow_mut().clear();
        rebuild_list(&ui.github_list, None);
        return;
    }
    *ui.github_query.borrow_mut() = query.clone();
    let ui_c = ui.clone();
    blocking(
        move || github::search_repositories(&query),
        move |result| match result {
            Ok(repos) => {
                ui_c.terminal.append(&format!(
                    "GitHub: {} repositories for search\n",
                    repos.len()
                ));
                *ui_c.github_repos.borrow_mut() = repos;
                render_github_list(&ui_c);
            }
            Err(e) => ui_c.terminal.append(&format!("GitHub search failed: {e}\n")),
        },
    );
}

fn render_github_list(ui: &Rc<Ui>) {
    let repos = ui.github_repos.borrow().clone();
    rebuild_list(&ui.github_list, None);
    for repo in &repos {
        ui.github_list.append(&github_row(ui, repo));
    }
}

/// Confirmation dialog. `on_yes` runs only on the confirm button.
/// Nothing obtained from GitHub is built/installed without this.
fn confirm(
    ui: &Rc<Ui>,
    title: &str,
    detail: &str,
    confirm_label: &str,
    on_yes: impl FnOnce() + 'static,
) {
    let dialog = gtk4::AlertDialog::builder()
        .message(title)
        .detail(detail)
        .buttons(vec!["Cancel", confirm_label])
        .build();
    let window = ui.window.clone();
    glib::MainContext::default().spawn_local(async move {
        // Buttons: ["Cancel", confirm_label] — index 1 is confirm.
        let resp = dialog.choose_future(Some(&window)).await;
        if matches!(resp, Ok(1)) {
            on_yes();
        }
    });
}

#[allow(deprecated)] // gtk4::show_uri deprecated since 4.10; UriLauncher is the async replacement — portal behaviour identical for our use
fn github_row(ui: &Rc<Ui>, repo: &GhRepo) -> gtk4::ListBoxRow {
    let dir = github::clone_path(&repo.owner, &repo.name);
    let cloned = github::is_cloned(&dir);
    let plan: Option<github::BuildPlan> = if cloned {
        github::detect_build_system(&dir)
    } else {
        None
    };
    let cargo_name = plan.as_ref().and_then(|p| p.cargo_name.clone());
    let built_path = github::find_built_binary(&dir, cargo_name.as_deref());
    let built = built_path.is_some();
    let installed_local = built_path.as_ref().map_or(false, |p| {
        p.file_name()
            .map_or(false, |n| github::local_bin_path(&n.to_string_lossy()).exists())
    });

    let icon = gtk4::Image::builder()
        .icon_name("web-browser-symbolic")
        .pixel_size(36)
        .build();

    let name_lab = gtk4::Label::new(None);
    let archived_suffix = if repo.archived {
        " <span alpha=\"60%\">(archived)</span>"
    } else {
        ""
    };
    name_lab.set_markup(&format!(
        "<b>{}</b>{}",
        esc(&repo.full_name),
        archived_suffix
    ));
    name_lab.set_xalign(0.0);
    name_lab.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    name_lab.set_width_chars(1);

    let text_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    text_box.append(&name_lab);
    if !repo.description.is_empty() {
        let mut desc = repo.description.clone();
        if desc.chars().count() > 160 {
            desc = desc.chars().take(160).collect::<String>() + "…";
        }
        let dl = gtk4::Label::new(Some(&desc));
        dl.add_css_class("dim-label");
        dl.set_xalign(0.0);
        dl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        dl.set_width_chars(1);
        dl.set_max_width_chars(80);
        text_box.append(&dl);
    }

    let mut meta_parts: Vec<String> = vec![
        format!("★ {}", fmt_count(repo.stars)),
        format!("forks {}", fmt_count(repo.forks)),
    ];
    if !repo.language.is_empty() {
        meta_parts.push(repo.language.clone());
    }
    if repo.updated_at.len() >= 10 {
        meta_parts.push(repo.updated_at[..10].to_string());
    }
    if !repo.license.is_empty() {
        meta_parts.push(repo.license.clone());
    }
    let meta = gtk4::Label::new(Some(&meta_parts.join(" · ")));
    meta.add_css_class("dim-label");
    meta.add_css_class("caption-heading");
    meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    meta.set_width_chars(1);

    let bx = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    bx.set_hexpand(true);
    bx.set_margin_start(14);
    bx.set_margin_end(10);
    bx.set_margin_top(10);
    bx.set_margin_bottom(10);
    bx.append(&icon);
    text_box.set_hexpand(true);
    bx.append(&text_box);
    bx.append(&meta);

    let btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    if !cloned {
        let btn = gtk4::Button::with_label("Clone");
        btn.add_css_class("suggested-action");
        let ui_c = ui.clone();
        let repo_c = repo.clone();
        let dir_c = dir.clone();
        btn.connect_clicked(move |_| {
            let branch_line = if repo_c.default_branch.is_empty() {
                String::new()
            } else {
                format!("\nBranch: {}", repo_c.default_branch)
            };
            let detail = format!(
                "Clone:\n{}{}\n\nDestination:\n{}\n\nCloning only downloads code — nothing is executed.",
                repo_c.clone_url,
                branch_line,
                dir_c.display()
            );
            let ui2 = ui_c.clone();
            let ui3 = ui_c.clone();
            let dir3 = dir_c.clone();
            let url3 = repo_c.clone_url.clone();
            confirm(&ui2, "Clone this repository?", &detail, "Clone", move || {
                if let Some(parent) = dir3.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                run_operation(
                    &ui3,
                    "git".into(),
                    vec![
                        "clone".into(),
                        "--depth".into(),
                        "1".into(),
                        url3,
                        dir3.to_string_lossy().into_owned(),
                    ],
                    None,
                    None,
                );
            });
        });
        btns.append(&btn);
    } else if let Some(plan_c) = &plan {
        let build_btn = gtk4::Button::with_label(if built { "Rebuild" } else { "Build" });
        build_btn.add_css_class("suggested-action");
        let ui_c = ui.clone();
        let repo_c = repo.clone();
        let dir_c = dir.clone();
        let plan_cc = plan_c.clone();
        build_btn.connect_clicked(move |_| {
            let detail = format!(
                "Repository: {}\nCommand: {}\n\nBuilding runs this repository's build scripts (Cargo build.rs, Makefile shell commands, …). Only build code you trust.\n\nLocation: {}",
                repo_c.full_name,
                plan_cc.description,
                dir_c.display()
            );
            let ui2 = ui_c.clone();
            let ui3 = ui_c.clone();
            let dir3 = dir_c.clone();
            let plan3 = plan_cc.clone();
            confirm(&ui2, "Build this repository?", &detail, "Build", move || {
                let (p, a) = github::build_command(&plan3);
                run_operation(&ui3, p, a, Some(dir3), None);
            });
        });
        btns.append(&build_btn);

        if plan_c.kind == "cargo" {
            if let Some(nm) = &cargo_name {
                if installed_local {
                    let ib = gtk4::Button::with_label("Installed ✓");
                    ib.set_sensitive(false);
                    btns.append(&ib);
                } else if built {
                    let ib = gtk4::Button::with_label("Install");
                    ib.add_css_class("suggested-action");
                    let ui_c = ui.clone();
                    let src = built_path
                        .clone()
                        .unwrap_or_else(|| github::cargo_binary_path(&dir, nm));
                    let dest = github::local_bin_path(nm);
                    let nm_c = nm.clone();
                    ib.connect_clicked(move |_| {
                        let detail = format!(
                            "Install the built binary user-locally:\n{}\n→ {}\n\nNo root, no system paths are touched.",
                            src.display(),
                            dest.display()
                        );
                        let ui2 = ui_c.clone();
                        let ui3 = ui_c.clone();
                        let src3 = src.clone();
                        let dest3 = dest.clone();
                        confirm(&ui2, "Install this binary?", &detail, "Install", move || {
                            run_operation(
                                &ui3,
                                "install".into(),
                                vec![
                                    "-Dm755".into(),
                                    src3.to_string_lossy().into_owned(),
                                    dest3.to_string_lossy().into_owned(),
                                ],
                                None,
                                None,
                            );
                        });
                    });
                    let _ = nm_c;
                    btns.append(&ib);
                }
            }
        } else if let Some((prog, args)) = github::install_command(plan_c) {
            // Meson/CMake/Make: system-wide install via pkexec. This
            // runs the repo's install rules as root — strong warning.
            let ib = gtk4::Button::with_label("Install");
            ib.add_css_class("suggested-action");
            let ui_c = ui.clone();
            let dir_c = dir.clone();
            let prog_c = prog.clone();
            let args_c = args.clone();
            let repo_c = repo.clone();
            ib.connect_clicked(move |_| {
                let detail = format!(
                    "Install {} system-wide?\n\nCommand: {} {}\n\nWARNING: this runs the repository's own install rules AS ROOT (via pkexec). Only install code you trust.\n\nRun Build first if you have not built yet.\n\nLocation: {}",
                    repo_c.full_name,
                    prog_c,
                    args_c.join(" "),
                    dir_c.display()
                );
                let ui2 = ui_c.clone();
                let ui3 = ui_c.clone();
                let dir3 = dir_c.clone();
                let prog3 = prog_c.clone();
                let args3 = args_c.clone();
                confirm(&ui2, "Install system-wide?", &detail, "Install", move || {
                    run_operation(&ui3, prog3, args3, Some(dir3), None);
                });
            });
            btns.append(&ib);
        }
    } else {
        let l = gtk4::Label::new(Some("no build system detected"));
        l.add_css_class("dim-label");
        btns.append(&l);
    }

    if cloned {
        let fb = gtk4::Button::builder()
            .icon_name("folder-symbolic")
            .tooltip_text("Open clone folder")
            .build();
        fb.add_css_class("flat");
        let ui_c = ui.clone();
        let dir_c = dir.clone();
        fb.connect_clicked(move |_| {
            let uri = format!("file://{}", dir_c.display());
            gtk4::show_uri(Some(&ui_c.window), &uri, 0);
        });
        btns.append(&fb);
    }

    let open_btn = gtk4::Button::builder()
        .icon_name("web-browser-symbolic")
        .tooltip_text("Open on GitHub")
        .build();
    open_btn.add_css_class("flat");
    let ui_c = ui.clone();
    let url = repo.html_url.clone();
    open_btn.connect_clicked(move |_| {
        // gtk show_uri goes through the portal/default browser; the
        // xdg-open script fails on hosts without x-www-browser.
        gtk4::show_uri(Some(&ui_c.window), &url, 0);
    });
    btns.append(&open_btn);
    bx.append(&btns);

    let row = gtk4::ListBoxRow::new();
    row.set_activatable(false);
    row.set_child(Some(&bx));
    row
}
