//! The Live section's "Add live key…" menu (`docs/design/live-editor.md`): fills the key from
//! a preset in `omadeck_core::live::preset`, copies the scripts it needs, and for the GPU
//! temperature gauge asks `nvidia-smi` for the GPU's limits, off the UI thread.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use omadeck_core::live::preset::{FALLBACK_THRESHOLDS, PRESETS, Preset, TempLimits};
use omadeck_core::{KeyConfig, paths};

use crate::app::App;

pub fn menu_button(app: &Rc<App>, i: u8) -> gtk::MenuButton {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    for p in &PRESETS {
        let row = adw::ActionRow::builder().title(p.title).subtitle(p.subtitle).activatable(true).build();
        list.append(&row);
    }
    let popover = gtk::Popover::builder().child(&list).build();
    let button = gtk::MenuButton::builder()
        .label("Add live key…")
        .tooltip_text("Fill this key from a preset")
        .valign(gtk::Align::Center)
        .popover(&popover)
        .css_classes(["flat"])
        .build();
    let a = app.clone();
    list.connect_row_activated(move |_, row| {
        popover.popdown();
        if let Some(p) = PRESETS.get(row.index() as usize) {
            apply(&a, i, p);
        }
    });
    button
}

fn apply(app: &Rc<App>, i: u8, p: &'static Preset) {
    if !p.gpu_temp {
        finish(app, i, p, FALLBACK_THRESHOLDS, None);
        return;
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let out = gio::spawn_blocking(|| {
            std::process::Command::new("nvidia-smi").args(["-q", "-d", "TEMPERATURE", "-i", "0"]).output()
        })
        .await;
        let limits = match out {
            Ok(Ok(o)) if o.status.success() => TempLimits::parse(&String::from_utf8_lossy(&o.stdout)).thresholds(),
            _ => None,
        };
        let note = limits.is_none().then_some(
            "nvidia-smi didn't give the GPU's temperature limits, so it turns yellow at 80 °C and red at 92 °C",
        );
        finish(&app, i, p, limits.unwrap_or(FALLBACK_THRESHOLDS), note);
    });
}

fn finish(app: &Rc<App>, i: u8, p: &'static Preset, thresholds: (f64, f64), note: Option<&str>) {
    let at = app.key_ref(i);
    let old: Option<KeyConfig> = app.key(i).filter(|k| !k.is_blank());
    if !app.edit_ref(&at, |k| p.apply(k, thresholds)) {
        return;
    }
    let mut msg = format!("Key {} is now a {}", i + 1, p.title.to_lowercase());
    let dir = paths::config_dir().join("live");
    match p.install_scripts(&dir) {
        Ok(copied) if !copied.is_empty() => {
            msg.push_str(&format!("; copied {} to {}", copied.join(" and "), tilde(&dir)));
        }
        Ok(_) => {}
        Err(e) => msg.push_str(&format!("; couldn't copy its script: {e:#}")),
    }
    if let Some(n) = note {
        msg.push_str(&format!(". {n}"));
    }
    match old {
        Some(old) => app.toast_undo(&msg, move |app| {
            let old = old.clone();
            if app.edit_ref(&at, |k| *k = old) {
                app.rebuild_editor();
            }
        }),
        None => app.toast(&msg),
    }
    app.rebuild_editor();
}

/// `/home/me/.config/omadeck/live` → `~/.config/omadeck/live`.
fn tilde(p: &std::path::Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if p.starts_with(&home) => {
            format!("~/{}", p.strip_prefix(&home).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}
