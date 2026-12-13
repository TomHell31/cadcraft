//! KV fork: the Text Library palette. It lists the stock phrases of a text library file
//! (`note_*.json`: named groups of entries, each a text with its height and width factor) and
//! places one as a single-line text on layer TEXT, sized by the drawing scale in USERI4 as the
//! KV-CAD note tools do (height × USERI4 / 1000), then lets the user turn it.
//!
//! Toolbar buttons that run `note_xxx` open the library `note_xxx.json` beside their package.

use std::path::Path;

use serde_json::{Value, json};

use crate::CadApp;
use crate::docking::Panel;

const MAX_LIBRARY_BYTES: u64 = 8 << 20;

/// One phrase of a library.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    pub text: String,
    pub height: f64,
    pub width_factor: f64,
}

/// One group of a library.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// What the palette shows, kept between frames.
#[derive(Clone, Debug, Default)]
struct State {
    file: String,
    group: usize,
    filter: String,
    new_file: String,
}

fn state_id() -> egui::Id {
    egui::Id::unique("kv-text-library-state")
}

/// Read a library: `{ "groups": [ { "name", "entries": [ { "text", "height", "widthFactor" } ] } ] }`.
pub(crate) fn read(file: &str) -> Result<Vec<Group>, String> {
    let len = std::fs::metadata(file).map_err(|e| format!("{file}: {e}"))?.len();
    if len > MAX_LIBRARY_BYTES {
        return Err(format!("{file}: the library is too large"));
    }
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{file}: {e}"))
}

pub(crate) fn parse(text: &str) -> Result<Vec<Group>, String> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("not a text library ({e})"))?;
    let groups = v.get("groups").and_then(Value::as_array).ok_or("not a text library (it has no groups)")?;
    Ok(groups
        .iter()
        .map(|g| Group {
            name: g.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
            entries: g
                .get("entries")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|e| {
                            let text = e.get("text").and_then(Value::as_str)?.to_string();
                            let num = |k: &str, d: f64| e.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(d);
                            (!text.trim().is_empty()).then(|| Entry { text, height: num("height", 2.0), width_factor: num("widthFactor", 1.0) })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect())
}

/// Typed TEXTLIB, or Window ▸ Text Library, opens the palette.
pub fn route(app: &mut CadApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    if id == "ui.dialog.textlibrary" || id == "textlib" {
        return Some(open_panel(app));
    }
    None
}

fn open_panel(app: &mut CadApp) -> Result<Value, String> {
    crate::docking::command(app, false, &json!({ "operation": "open", "panel": Panel::TextLibrary.id() }))
}

/// The library a toolbar word like `note_hlek` names, beside the package at `package`.
pub(crate) fn library_for(word: &str, package: &str) -> Option<String> {
    let w = word.trim_start_matches(['_', '.']);
    if !w.to_ascii_lowercase().starts_with("note_") || w.contains(['/', '\\', ':']) {
        return None;
    }
    let dir = Path::new(package).parent()?;
    let p = dir.join(format!("{}.json", w.to_ascii_lowercase()));
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// Show the library `file` in the palette.
pub(crate) fn show(app: &mut CadApp, ctx: &egui::Context, file: &str) {
    match read(file) {
        Ok(_) => {
            ctx.data_mut(|d| d.insert_temp(state_id(), State { file: file.to_string(), ..State::default() }));
            if let Err(e) = open_panel(app) {
                app.set_status(e);
            }
        }
        Err(e) => app.session.echo(e),
    }
}

pub fn section(app: &mut CadApp, ui: &mut egui::Ui) {
    let mut st: State = ui.data(|d| d.get_temp(state_id())).unwrap_or_default();
    let mut place: Option<Entry> = None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let label = ui.label(crate::tl!("Library"));
        let w = (ui.available_width() - 70.0).max(60.0);
        let hint = if st.file.is_empty() { "C:\\...\\note_hlek.json".to_string() } else { st.file.clone() };
        let edit = ui.add(egui::TextEdit::singleline(&mut st.new_file).hint_text(hint).desired_width(w)).labelled_by(label.id);
        let typed = !st.new_file.trim().is_empty();
        if ui.add_enabled(typed, egui::Button::new(crate::tl!("Open"))).clicked() || (typed && edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            st = State { file: st.new_file.trim().trim_matches('"').to_string(), ..State::default() };
        }
    });
    if st.file.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.weak(crate::tl!("Open a text library, or click a text library button of My Toolbars."));
        });
        ui.data_mut(|d| d.insert_temp(state_id(), st));
        return;
    }
    let groups = match read(&st.file) {
        Ok(g) => g,
        Err(why) => {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.colored_label(ui.visuals().warn_fg_color, why);
            });
            ui.data_mut(|d| d.insert_temp(state_id(), st));
            return;
        }
    };
    let name = Path::new(&st.file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.strong(name);
    });
    st.group = st.group.min(groups.len().saturating_sub(1));
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let label = ui.label(crate::tl!("Group"));
        let shown = groups.get(st.group).map(|g| g.name.clone()).unwrap_or_default();
        egui::ComboBox::from_id_salt("kv-textlib-group")
            .selected_text(shown)
            .height(400.0)
            .show_ui(ui, |ui| {
                for (i, g) in groups.iter().enumerate() {
                    if ui.selectable_label(i == st.group, format!("{} ({})", g.name, g.entries.len())).clicked() {
                        st.group = i;
                        st.filter.clear();
                    }
                }
            })
            .response
            .labelled_by(label.id);
    });
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let w = (ui.available_width() - 16.0).max(60.0);
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text(crate::tl!("Filter (all groups)")).desired_width(w));
    });
    ui.add_space(4.0);
    let wanted = st.filter.trim().to_lowercase();
    let entries: Vec<(&str, &Entry)> = if wanted.is_empty() {
        groups.get(st.group).map(|g| g.entries.iter().map(|e| (g.name.as_str(), e)).collect()).unwrap_or_default()
    } else {
        groups.iter().flat_map(|g| g.entries.iter().map(move |e| (g.name.as_str(), e))).filter(|(_, e)| e.text.to_lowercase().contains(&wanted)).collect()
    };
    egui::ScrollArea::vertical().id_salt("kv-textlib-items").auto_shrink([false, false]).show(ui, |ui| {
        for (group, e) in entries {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                let w = (ui.available_width() - 8.0).max(60.0);
                let r = ui.add_sized([w, 20.0], egui::Button::new(e.text.trim()).frame_when_inactive(false).truncate());
                let r = r.on_hover_text(crate::tf!("{group} · height {h} · width {w} — click, then pick where it goes", group = group, h = e.height, w = e.width_factor));
                if r.clicked() {
                    place = Some(e.clone());
                }
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(state_id(), st));
    if let Some(e) = place {
        if app.session.current_prompt().is_some() {
            app.session.cancel();
        }
        // A bare expression typed at the command line cannot ask for a point; a LISP command can,
        // so the placement is defined as one and then run by name.
        if let Some(err) = app.cmdline(&place_lisp(&e)) {
            app.set_status(err);
        } else if let Some(err) = app.cmdline(PLACE_COMMAND) {
            app.set_status(err);
        }
    }
}

/// A LISP string literal of `s`.
fn lisp_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The LISP command that places the phrase `place_lisp` defined.
const PLACE_COMMAND: &str = "KV_TEXTLIB_PLACE";

/// The LISP that defines KV_TEXTLIB_PLACE for `e`, placing it as the KV-CAD note tools did: a
/// point, then a TEXT on layer TEXT (made if missing, colour 60) at height × USERI4 / 1000, then
/// ROTATE about the point.
pub(crate) fn place_lisp(e: &Entry) -> String {
    format!(
        concat!(
            "(defun c:KV_TEXTLIB_PLACE ( / kv:p kv:s) (setq kv:p (getpoint \"\\nInsert point: \")) (if kv:p (progn ",
            "(if (null (tblsearch \"LAYER\" \"TEXT\")) (command \"_.LAYER\" \"_N\" \"TEXT\" \"_C\" \"60\" \"TEXT\" \"\")) ",
            "(setq kv:s (getvar \"USERI4\")) (if (or (null kv:s) (<= kv:s 0)) (setq kv:s 50)) ",
            "(entmake (list '(0 . \"TEXT\") '(8 . \"TEXT\") (cons 10 kv:p) (cons 40 (/ (* kv:s {h}) 1000.0)) (cons 41 {w}) (cons 1 {t}) '(50 . 0.0) (cons 7 (getvar \"TEXTSTYLE\")))) ",
            "(princ \"\\nRotation angle\") (command \"_.ROTATE\" (entlast) \"\" kv:p pause))) (princ))"
        ),
        h = e.height,
        w = e.width_factor,
        t = lisp_string(e.text.trim()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_keeps_its_groups_and_fills_missing_sizes() {
        let g = parse("\u{feff}{\"groups\":[{\"name\":\"ΟΝΟΜΑΣΙΕΣ\",\"entries\":[{\"text\":\"Α.Π.Χ.\",\"height\":2.5},{\"text\":\"Λεβητοστασίου\",\"widthFactor\":0.8},{\"text\":\"  \"}]}]}").unwrap();
        assert_eq!(g[0].name, "ΟΝΟΜΑΣΙΕΣ");
        assert_eq!(g[0].entries.len(), 2, "a blank entry is left out");
        assert!(g[0].entries[0].height > g[0].entries[1].height);
        assert!(g[0].entries[1].width_factor < 1.0);
    }

    #[test]
    fn quotes_and_backslashes_in_a_phrase_stay_inside_the_lisp_string() {
        let lisp = place_lisp(&Entry { text: "Πίνακας \"Α\" \\ 1".into(), height: 2.0, width_factor: 1.0 });
        assert!(lisp.contains(r#""Πίνακας \"Α\" \\ 1""#));
        assert_eq!(lisp.matches('(').count(), lisp.matches(')').count(), "balanced");
    }
}
