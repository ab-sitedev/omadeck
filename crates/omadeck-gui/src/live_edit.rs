//! The key editor's Live section: the source, how it's drawn, and the faces of its states
//! (`docs/design/live-editor.md`). Built on `omadeck_core::live::form`, which checks every
//! change with the daemon's parser before it's written.

use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use omadeck_core::live::form::{self, Current, Field, Kind, StateField, Value};
use omadeck_core::live::{self, state};
use omadeck_core::{KeyConfig, paths};

use crate::app::App;
use crate::{media, presets};

/// Add the live groups for key `i` to the editor's page.
pub fn add(app: &Rc<App>, i: u8, key: &KeyConfig, page: &adw::PreferencesPage) {
    let current = form::current(key);
    page.add(&source_group(app, i, key, &current));
    if current == Current::None {
        return;
    }
    page.add(&look_group(app, i, key, &current));
    page.add(&states_group(app, i, key));
    for name in form::state_names(key) {
        page.add(&state_group(app, i, key, &name));
    }
}

// --- applying edits --------------------------------------------------------------------------

/// Change key `i` with `f`; if `f` refuses (an invalid value), nothing is written.
fn change(app: &Rc<App>, i: u8, f: impl FnOnce(&mut KeyConfig) -> anyhow::Result<()>) -> Result<(), String> {
    let mut k = app.key(i).unwrap_or_else(|| KeyConfig::new(i));
    f(&mut k).map_err(|e| format!("{e:#}"))?;
    app.edit(i, |key| *key = k);
    Ok(())
}

/// A row under a field that says why its value wasn't saved. Hidden while there's nothing to say.
fn error_row() -> adw::ActionRow {
    let row = adw::ActionRow::builder().visible(false).use_markup(false).title_lines(0).css_classes(["error"]).build();
    row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
    row
}

fn report(row: &adw::ActionRow, res: Result<(), String>) {
    match res {
        Ok(()) => row.set_visible(false),
        Err(e) => {
            row.set_title(&format!("Not saved: {e}"));
            row.set_visible(true);
        }
    }
}

/// A text row that applies on Enter or when it loses focus, not on every keystroke. `apply`
/// gets the text; an error is shown under the row.
fn applied_entry(
    group: &adw::PreferencesGroup,
    title: &str,
    text: &str,
    apply: impl Fn(&str) -> Result<(), String> + 'static,
) -> adw::EntryRow {
    let row = adw::EntryRow::builder().title(title).text(text).show_apply_button(true).build();
    let error = error_row();
    let last = Rc::new(std::cell::RefCell::new(text.to_string()));
    let apply = Rc::new(move |row: &adw::EntryRow, error: &adw::ActionRow| {
        let now = row.text().to_string();
        if *last.borrow() == now {
            return;
        }
        let res = apply(&now);
        if res.is_ok() {
            *last.borrow_mut() = now;
            row.remove_css_class("error");
        } else {
            row.add_css_class("error");
        }
        report(error, res);
    });
    let (a, e) = (apply.clone(), error.clone());
    row.connect_apply(move |row| a(row, &e));
    let focus = gtk::EventControllerFocus::new();
    let (a, e, r) = (apply, error.clone(), row.clone());
    focus.connect_leave(move |_| a(&r, &e));
    row.add_controller(focus);
    group.add(&row);
    group.add(&error);
    row
}

/// A choice row over `(word, title)` pairs; `current` is the word selected.
fn choice_row(title: &str, options: &[(&'static str, &'static str)], current: &str) -> adw::ComboRow {
    let titles: Vec<&str> = options.iter().map(|(_, t)| *t).collect();
    let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&titles)).build();
    row.set_selected(options.iter().position(|(w, _)| *w == current).unwrap_or(0) as u32);
    row
}

fn int(key: &KeyConfig, field: Field) -> Option<i64> {
    form::get(key, field).and_then(Value::as_integer)
}

fn float(key: &KeyConfig, field: Field) -> Option<f64> {
    form::get(key, field).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
}

fn text(key: &KeyConfig, field: Field) -> Option<&str> {
    form::get(key, field).and_then(Value::as_str)
}

// --- source ----------------------------------------------------------------------------------

fn source_group(app: &Rc<App>, i: u8, key: &KeyConfig, current: &Current) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Live")
        .description("Show a value that updates: CPU, memory, the GPU, the time, or a command's output")
        .build();
    group.set_header_suffix(Some(&presets::menu_button(app, i)));

    if let Some(problem) = form::problem(key) {
        let row = adw::ActionRow::builder()
            .title("These live settings have a mistake")
            .subtitle(format!("{problem}. The deck draws the key as configured until it's fixed."))
            .subtitle_lines(0)
            .use_markup(false)
            .css_classes(["error"])
            .build();
        row.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        group.add(&row);
    }

    // None, the form's types, and a newer omadeck's type last if the key has one.
    let mut titles: Vec<String> =
        std::iter::once("None".to_string()).chain(Kind::ALL.iter().map(|k| k.title().to_string())).collect();
    let shown = match current {
        Current::None => 0,
        Current::Kind(k) => 1 + Kind::ALL.iter().position(|x| x == k).unwrap_or(0),
        Current::Other(word) => {
            titles.push(if word.is_empty() { "No type".into() } else { format!("“{word}”") });
            titles.len() - 1
        }
    };
    let refs: Vec<&str> = titles.iter().map(String::as_str).collect();
    let row = adw::ComboRow::builder().title("Source").model(&gtk::StringList::new(&refs)).build();
    row.set_selected(shown as u32);
    let a = app.clone();
    let was_other = matches!(current, Current::Other(_));
    row.connect_selected_notify(move |row| {
        let sel = row.selected() as usize;
        if sel == shown || sel > Kind::ALL.len() {
            return;
        }
        let before = a.key(i).unwrap_or_else(|| KeyConfig::new(i));
        if sel == 0 {
            let mut k = before.clone();
            let removed = form::remove(&mut k);
            a.edit(i, |key| *key = k);
            offer_restore(&a, i, removed, &format!("Removed key {}'s live settings", i + 1));
        } else {
            let kind = Kind::ALL[sel - 1];
            if let Err(e) = change(&a, i, |k| form::set_kind(k, kind)) {
                a.toast(&format!("Couldn't make it a {} key: {e}", kind.title()));
            } else if was_other {
                let mut old = before.clone();
                let removed = form::remove(&mut old);
                offer_restore(&a, i, removed, "Replaced a live source from a newer omadeck");
            }
        }
        a.rebuild_editor();
    });
    group.add(&row);

    match current {
        Current::None => {}
        Current::Other(word) => {
            let row = adw::ActionRow::builder()
                .title("From a newer omadeck")
                .subtitle(format!(
                    "This key's live source, “{word}”, comes from a newer version of omadeck. It's kept as is; \
                     choose another source above to replace it."
                ))
                .subtitle_lines(0)
                .use_markup(false)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name("software-update-available-symbolic"));
            group.add(&row);
        }
        Current::Kind(kind) => kind_rows(app, i, key, *kind, &group),
    }
    group
}

/// Undo for taking a key's live settings away: put them back.
fn offer_restore(app: &Rc<App>, i: u8, removed: form::Removed, msg: &str) {
    if removed.is_empty() {
        return;
    }
    let at = app.key_ref(i);
    app.toast_undo(msg, move |app| {
        let removed = removed.clone();
        if app.edit_ref(&at, |k| {
            form::remove(k);
            removed.restore(k);
        }) {
            app.rebuild_editor();
        }
    });
}

const SHOW_TITLES: [(&str, &str); 5] = [
    ("percent", "Percent used"),
    ("used", "Amount used (GiB)"),
    ("util", "Utilisation"),
    ("mem", "VRAM used"),
    ("temp", "Temperature"),
];

fn kind_rows(app: &Rc<App>, i: u8, key: &KeyConfig, kind: Kind, group: &adw::PreferencesGroup) {
    for field in kind.fields() {
        match field {
            Field::Show => {
                let options: Vec<(&'static str, &'static str)> = kind
                    .show_words()
                    .into_iter()
                    .filter_map(|w| SHOW_TITLES.iter().find(|(s, _)| *s == w).copied())
                    .collect();
                let current = text(key, Field::Show).unwrap_or(options[0].0);
                let row = choice_row("Show", &options, current);
                let error = error_row();
                let (a, e) = (app.clone(), error.clone());
                row.connect_selected_notify(move |row| {
                    let word = options[row.selected() as usize].0;
                    report(&e, change(&a, i, |k| form::set(k, Field::Show, Some(Value::String(word.into())))));
                    // A temperature's thresholds are in °C, the rest in %.
                    a.rebuild_editor();
                });
                group.add(&row);
                group.add(&error);
            }
            Field::Gpu => {
                let row = adw::SpinRow::with_range(0.0, 15.0, 1.0);
                row.set_title("GPU");
                row.set_subtitle("Counting from 0, as nvidia-smi lists them");
                row.set_value(int(key, Field::Gpu).unwrap_or(0) as f64);
                let a = app.clone();
                row.connect_value_notify(move |r| {
                    let n = r.value() as i64;
                    let _ = change(&a, i, |k| form::set(k, Field::Gpu, Some(Value::Integer(n))));
                });
                group.add(&row);
            }
            Field::Format => {
                let a = app.clone();
                let row = applied_entry(
                    group,
                    "Format",
                    text(key, Field::Format).unwrap_or(live::clock::DEFAULT_FORMAT),
                    move |t| change(&a, i, |k| form::set(k, Field::Format, Some(Value::String(t.into())))),
                );
                row.set_tooltip_text(Some(
                    "%H %I %M %S %p %a %A %b %B %d %e %m %y %Y %j %R %T, and %-I to drop padding: \"%-I:%M %p\" is 9:05 PM",
                ));
            }
            Field::Command => {
                let a = app.clone();
                applied_entry(group, "Command", text(key, Field::Command).unwrap_or(""), move |t| {
                    change(&a, i, |k| form::set(k, Field::Command, Some(Value::String(t.into()))))
                })
                .set_tooltip_text(Some(
                    "Run with sh -c in ~/.config/omadeck. Each line it prints is the key's text, or JSON like \
                     {\"text\": \"23°\", \"progress\": 0.4, \"state\": \"on\"}",
                ));
            }
            Field::IntervalMs => interval_rows(app, i, key, kind, group),
            _ => {}
        }
    }
}

fn interval_rows(app: &Rc<App>, i: u8, key: &KeyConfig, kind: Kind, group: &adw::PreferencesGroup) {
    let spin = adw::SpinRow::with_range(live::MIN_INTERVAL_MS as f64, 86_400_000.0, 100.0);
    spin.set_title(if kind == Kind::Command { "Every (ms)" } else { "Sample every (ms)" });
    let set = int(key, Field::IntervalMs);
    spin.set_value(set.or(kind.default_interval_ms()).unwrap_or(form::COMMAND_INTERVAL_MS) as f64);
    if kind == Kind::Command {
        let on = adw::SwitchRow::builder()
            .title("Run again on a schedule")
            .subtitle("Off: the command keeps running and prints a line whenever it has something new")
            .active(set.is_some())
            .build();
        spin.set_sensitive(set.is_some());
        let (a, s) = (app.clone(), spin.clone());
        on.connect_active_notify(move |r| {
            let v = r.is_active().then(|| Value::Integer(s.value() as i64));
            if change(&a, i, |k| form::set(k, Field::IntervalMs, v)).is_ok() {
                s.set_sensitive(r.is_active());
            }
        });
        group.add(&on);
    }
    let a = app.clone();
    spin.connect_value_notify(move |r| {
        let ms = r.value() as i64;
        let _ = change(&a, i, |k| form::set(k, Field::IntervalMs, Some(Value::Integer(ms))));
    });
    group.add(&spin);
}

// --- look ------------------------------------------------------------------------------------

const DISPLAY_TITLES: [(&str, &str); 4] =
    [("number", "Number"), ("bar", "Number and bar"), ("spark", "Sparkline"), ("gauge", "Gauge")];

fn look_group(app: &Rc<App>, i: u8, key: &KeyConfig, current: &Current) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Live look")
        .description("How the value is drawn. Changing these doesn't restart the source")
        .build();

    let default_display = live::DISPLAYS[0].0;
    let row = choice_row("Display", &DISPLAY_TITLES, text(key, Field::Display).unwrap_or(default_display));
    let a = app.clone();
    row.connect_selected_notify(move |row| {
        let word = DISPLAY_TITLES[row.selected() as usize].0;
        let _ = change(&a, i, |k| form::set(k, Field::Display, Some(Value::String(word.into()))));
    });
    group.add(&row);

    let caption = adw::EntryRow::builder().title("Caption").text(text(key, Field::Caption).unwrap_or("")).build();
    let a = app.clone();
    caption.connect_changed(move |e| {
        let t = e.text().to_string();
        let v = (!t.is_empty()).then_some(Value::String(t));
        let _ = change(&a, i, |k| form::set(k, Field::Caption, v));
    });
    group.add(&caption);

    let celsius = *current == Current::Kind(Kind::Gpu) && text(key, Field::Show) == Some("temp");
    let unit = if celsius { "°C" } else { "%" };
    let error = error_row();
    group.add(&threshold_row(app, i, key, Field::Warn, &format!("Warning colour from ({unit})"), &error));
    group.add(&threshold_row(app, i, key, Field::Crit, &format!("Error colour from ({unit})"), &error));
    group.add(&error);

    let tint = adw::SwitchRow::builder()
        .title("Colour the value too")
        .subtitle("The number takes the warning and error colours as well")
        .active(form::get(key, Field::TintValue).and_then(Value::as_bool).unwrap_or(false))
        .build();
    let a = app.clone();
    tint.connect_active_notify(move |r| {
        let v = r.is_active().then_some(Value::Boolean(true));
        let _ = change(&a, i, |k| form::set(k, Field::TintValue, v));
    });
    group.add(&tint);

    let (lo, hi) = live::MAX_FPS_LIMITS;
    let fps = adw::SpinRow::with_range(lo as f64, hi as f64, 1.0);
    fps.set_title("Repaints per second (at most)");
    fps.set_digits(1);
    fps.set_value(float(key, Field::MaxFps).unwrap_or(live::DEFAULT_MAX_FPS as f64));
    let a = app.clone();
    fps.connect_value_notify(move |r| {
        let v = (r.value() * 10.0).round() / 10.0;
        let _ = change(&a, i, |k| form::set(k, Field::MaxFps, Some(form::number(v))));
    });
    group.add(&fps);
    group
}

/// `warn` or `crit`: a whole number (percent, or °C for a GPU temperature) and a switch.
fn threshold_row(
    app: &Rc<App>,
    i: u8,
    key: &KeyConfig,
    field: Field,
    title: &str,
    error: &adw::ActionRow,
) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(0.0, 100.0, 1.0);
    row.set_title(title);
    let set = float(key, field);
    let default = if field == Field::Warn { 75.0 } else { 90.0 };
    row.set_value(set.map(|f| (f * 100.0).round()).unwrap_or(default));
    let on = gtk::Switch::builder().active(set.is_some()).valign(gtk::Align::Center).build();
    row.add_suffix(&on);
    let apply = {
        let (a, e, row, on) = (app.clone(), error.clone(), row.clone(), on.clone());
        Rc::new(move || {
            let v = on.is_active().then(|| form::fraction(row.value()));
            report(&e, change(&a, i, |k| form::set(k, field, v)));
        })
    };
    let ap = apply.clone();
    on.connect_active_notify(move |_| ap());
    let on2 = on.clone();
    row.connect_value_notify(move |_| {
        if on2.is_active() {
            apply();
        }
    });
    row
}

// --- states ----------------------------------------------------------------------------------

fn states_group(app: &Rc<App>, i: u8, key: &KeyConfig) -> adw::PreferencesGroup {
    let none = form::state_names(key).is_empty();
    let group = adw::PreferencesGroup::builder()
        .title("States")
        .description(if none {
            "A source that prints {\"state\": \"on\"} can give the key a face per state, like a red \
             crossed-out speaker while muted"
        } else {
            "A state's face is drawn over the key's own; what a state leaves out, the key keeps"
        })
        .build();
    let add = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Add a state")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let a = app.clone();
    add.connect_clicked(move |_| {
        if let Err(e) = change(&a, i, |k| form::add_state(k).map(|_| ())) {
            a.toast(&format!("Couldn't add a state: {e}"));
        }
        a.rebuild_editor();
    });
    group.set_header_suffix(Some(&add));
    group
}

/// Theme colour names a state can use, with "the key's own" first.
fn colour_options() -> Vec<(Option<&'static str>, String)> {
    std::iter::once((None, "Key's own".to_string()))
        .chain(state::ROLES.iter().map(|(w, _)| {
            let mut t = w.to_string();
            t[..1].make_ascii_uppercase();
            (Some(*w), t)
        }))
        .collect()
}

fn colour_row(
    app: &Rc<App>,
    i: u8,
    key: &KeyConfig,
    name: &str,
    field: StateField,
    title: &str,
    redraw: Rc<dyn Fn()>,
) -> adw::ComboRow {
    let current = form::state_get(key, name, field);
    let mut options: Vec<(Option<String>, String)> =
        colour_options().into_iter().map(|(w, t)| (w.map(str::to_string), t)).collect();
    let selected = match current {
        None => 0,
        Some(c) => match options.iter().position(|(w, _)| w.as_deref() == Some(c)) {
            Some(p) => p,
            None => {
                // A hex colour written by hand: listed so it's kept.
                options.push((Some(c.to_string()), format!("Custom ({c})")));
                options.len() - 1
            }
        },
    };
    let titles: Vec<&str> = options.iter().map(|(_, t)| t.as_str()).collect();
    let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&titles)).build();
    row.set_selected(selected as u32);
    let (a, name) = (app.clone(), name.to_string());
    row.connect_selected_notify(move |r| {
        let v = options.get(r.selected() as usize).and_then(|(w, _)| w.clone());
        if let Err(e) = change(&a, i, |k| form::set_state(k, &name, field, v.as_deref())) {
            a.toast(&format!("Not saved: {e}"));
        }
        redraw();
    });
    row
}

fn state_group(app: &Rc<App>, i: u8, key: &KeyConfig, name: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(format!("State “{name}”")).build();
    // The key as it looks in this state, redrawn after each change to it.
    let thumb = gtk::Image::builder().pixel_size(48).css_classes(["icon-preview"]).build();
    let redraw: Rc<dyn Fn()> = {
        let (a, n, t) = (app.clone(), name.to_string(), thumb.clone());
        Rc::new(move || t.set_paintable(crate::live_preview::state_thumbnail(&a, i, &n).as_ref()))
    };
    redraw();
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Remove this state")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let (a, n) = (app.clone(), name.to_string());
    remove.connect_clicked(move |_| {
        let mut k = a.key(i).unwrap_or_else(|| KeyConfig::new(i));
        let Some((pos, face)) = form::remove_state(&mut k, &n) else { return };
        a.edit(i, |key| *key = k);
        a.rebuild_editor();
        let (at, n) = (a.key_ref(i), n.clone());
        a.toast_undo(&format!("Removed the “{n}” state"), move |app| {
            let face = face.clone();
            let mut ok = true;
            app.edit_ref(&at, |k| ok = form::insert_state(k, &n, pos, face).is_ok());
            if !ok {
                app.toast(&format!("There's a “{n}” state again, so it wasn't restored"));
            }
            app.rebuild_editor();
        });
    });
    let header = gtk::Box::builder().spacing(12).valign(gtk::Align::Center).build();
    header.append(&thumb);
    header.append(&remove);
    group.set_header_suffix(Some(&header));

    let (a, n) = (app.clone(), name.to_string());
    applied_entry(&group, "Name", name, move |t| {
        let res = change(&a, i, |k| form::rename_state(k, &n, t));
        if res.is_ok() {
            a.rebuild_editor();
        }
        res
    })
    .set_tooltip_text(Some("What the source prints to pick this face: {\"state\": \"NAME\"}"));

    let glyph = adw::EntryRow::builder()
        .title("Symbol (Nerd Font glyph or its code, like f075f)")
        .text(form::state_get(key, name, StateField::Glyph).unwrap_or(""))
        .build();
    let (a, n, r) = (app.clone(), name.to_string(), redraw.clone());
    glyph.connect_changed(move |e| {
        let t = e.text().to_string();
        let _ = change(&a, i, |k| form::set_state(k, &n, StateField::Glyph, Some(&t)));
        r();
    });
    group.add(&glyph);

    group.add(&state_icon_row(app, i, key, name));

    let label = adw::EntryRow::builder()
        .title("Label")
        .text(form::state_get(key, name, StateField::Label).unwrap_or(""))
        .build();
    let (a, n, r) = (app.clone(), name.to_string(), redraw.clone());
    label.connect_changed(move |e| {
        let t = e.text().to_string();
        let _ = change(&a, i, |k| form::set_state(k, &n, StateField::Label, Some(&t)));
        r();
    });
    group.add(&label);

    group.add(&colour_row(app, i, key, name, StateField::Background, "Background", redraw.clone()));
    group.add(&colour_row(app, i, key, name, StateField::LabelColor, "Label colour", redraw));
    group
}

fn state_icon_row(app: &Rc<App>, i: u8, key: &KeyConfig, name: &str) -> adw::ActionRow {
    let icon = form::state_get(key, name, StateField::Icon);
    let subtitle = icon
        .map(|p| paths::resolve(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        .unwrap_or_else(|| "None".into());
    let row = adw::ActionRow::builder().title("Icon").subtitle(subtitle).use_markup(false).build();
    if icon.is_some() {
        let clear = gtk::Button::builder()
            .icon_name("edit-clear-symbolic")
            .tooltip_text("Remove icon")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (a, n) = (app.clone(), name.to_string());
        clear.connect_clicked(move |_| {
            let _ = change(&a, i, |k| form::set_state(k, &n, StateField::Icon, None));
            a.rebuild_editor();
        });
        row.add_suffix(&clear);
    }
    let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).build();
    let (a, n) = (app.clone(), name.to_string());
    choose.connect_clicked(move |_| {
        let dialog = gtk::FileDialog::builder().title("Choose an icon").modal(true).build();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Images"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        let (a, n) = (a.clone(), n.clone());
        let at = a.key_ref(i);
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.open_future(Some(&a.window)).await else { return };
            let Some(path) = file.path() else { return };
            match media::import_icon(&path) {
                Ok(rel) => {
                    let mut res = Ok(());
                    a.edit_ref(&at, |k| res = form::set_state(k, &n, StateField::Icon, Some(&rel)));
                    if let Err(e) = res {
                        a.toast(&format!("Not saved: {e:#}"));
                    }
                    a.rebuild_editor();
                }
                Err(e) => a.toast(&format!("{e:#}")),
            }
        });
    });
    row.add_suffix(&choose);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_show_and_display_word_the_daemon_takes_has_a_title() {
        for kind in Kind::ALL {
            for w in kind.show_words() {
                assert!(SHOW_TITLES.iter().any(|(s, _)| *s == w), "{kind:?}: {w}");
            }
        }
        for (w, _) in live::DISPLAYS {
            assert!(DISPLAY_TITLES.iter().any(|(d, _)| *d == w), "{w}");
        }
        assert_eq!(DISPLAY_TITLES.len(), live::DISPLAYS.len());
    }

    #[test]
    fn the_colour_choices_are_the_keys_own_and_every_theme_name() {
        let opts = colour_options();
        assert_eq!(opts[0], (None, "Key's own".into()));
        assert_eq!(opts.len(), 1 + state::ROLES.len());
        assert!(opts.contains(&(Some("error"), "Error".into())));
    }
}
