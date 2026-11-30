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
    // Buttons rather than list rows: each can be clicked from the keyboard and by assistive
    // technology (a GTK list row has no accessible action).
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let popover = gtk::Popover::builder().child(&list).build();
    for p in &PRESETS {
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        text.append(&gtk::Label::builder().label(p.title).xalign(0.0).css_classes(["heading"]).build());
        text.append(&gtk::Label::builder().label(p.subtitle).xalign(0.0).css_classes(["dim-label", "caption"]).build());
        let button = gtk::Button::builder().child(&text).css_classes(["flat"]).build();
        button.update_property(&[gtk::accessible::Property::Label(p.title)]);
        let (a, pop) = (app.clone(), popover.clone());
        button.connect_clicked(move |_| {
            pop.popdown();
            apply(&a, i, p);
        });
        list.append(&button);
    }
    gtk::MenuButton::builder()
        .label("Add live key…")
        .tooltip_text("Fill this key from a preset")
        .valign(gtk::Align::Center)
        .popover(&popover)
        .css_classes(["flat"])
        .build()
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
    let mut msg = format!("Key {}: {}", i + 1, p.title);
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
