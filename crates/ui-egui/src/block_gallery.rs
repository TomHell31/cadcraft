//! KV fork: the Block Gallery palette. It lists one group of a gallery catalogue (`arx_lib.json`,
//! read by the engine's BLKGAL) with each drawing's description; a click places the drawing as a
//! block, as INSERT does. Toolbar buttons `BLKGAL_NET;arx_lib.json;GROUP;` open it on that group.

use cadcraft_engine::Input;
use cadcraft_engine::cmd::blkgal;
use serde_json::{Value, json};

use crate::CadApp;
use crate::docking::Panel;

/// What the palette shows, kept between frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    /// The catalogue file (absolute).
    pub file: String,
    /// The group code shown.
    pub group: String,
    filter: String,
    new_file: String,
}

fn state_id() -> egui::Id {
    egui::Id::unique("kv-block-gallery-state")
}

/// Typed BLKGAL with no parameters opens the palette.
pub fn route(app: &mut CadApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "ui.dialog.blockgallery" || (id == "blkgal" && params.is_null()) {
        return Some(open_panel(app));
    }
    None
}

fn open_panel(app: &mut CadApp) -> Result<Value, String> {
    crate::docking::command(app, false, &json!({ "operation": "open", "panel": Panel::BlockGallery.id() }))
}

/// Show `group` of the catalogue `file` (relative to `base`): what a gallery toolbar button does.
pub(crate) fn show(app: &mut CadApp, ctx: &egui::Context, file: &str, base: Option<&str>, group: &str) {
    let params = json!({ "file": file, "base": base, "group": group });
    match app.run("blkgal", params) {
        Ok(v) => {
            let st = State {
                file: v.get("file").and_then(Value::as_str).unwrap_or(file).to_string(),
                group: v.get("group").and_then(Value::as_str).unwrap_or(group).to_string(),
                ..State::default()
            };
            ctx.data_mut(|d| d.insert_temp(state_id(), st));
            if let Err(e) = open_panel(app) {
                app.set_status(e);
            }
        }
        Err(e) => app.session.echo(e),
    }
}

pub fn section(app: &mut CadApp, ui: &mut egui::Ui) {
    let mut st: State = ui.data(|d| d.get_temp(state_id())).unwrap_or_default();
    let mut place: Option<blkgal::GalleryItem> = None;
    ui.add_space(6.0);

    if st.file.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let label = ui.label(crate::tl!("Catalogue"));
            let w = (ui.available_width() - 70.0).max(60.0);
            let edit = ui.add(egui::TextEdit::singleline(&mut st.new_file).hint_text("C:\\...\\arx_lib.json").desired_width(w)).labelled_by(label.id);
            let typed = !st.new_file.trim().is_empty();
            if ui.add_enabled(typed, egui::Button::new(crate::tl!("Open"))).clicked() || (typed && edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                st.file = st.new_file.trim().trim_matches('"').to_string();
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.weak(crate::tl!("Open a gallery catalogue, or click a gallery button of My Toolbars."));
        });
        ui.data_mut(|d| d.insert_temp(state_id(), st));
        return;
    }

    let gallery = match blkgal::gallery(&st.file) {
        Ok(g) => g,
        Err(why) => {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.colored_label(ui.visuals().warn_fg_color, why);
            });
            if ui.button(crate::tl!("Choose another catalogue")).clicked() {
                st = State::default();
            }
            ui.data_mut(|d| d.insert_temp(state_id(), st));
            return;
        }
    };

    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let label = ui.label(crate::tl!("Group"));
        let shown = gallery.group(&st.group).map(|g| g.name.clone()).unwrap_or_else(|| crate::tl!("(choose a group)").to_string());
        egui::ComboBox::from_id_salt("kv-gallery-group")
            .selected_text(shown)
            .height(400.0)
            .show_ui(ui, |ui| {
                for g in &gallery.groups {
                    if ui.selectable_label(g.code == st.group, format!("{} ({})", g.name, g.items.len())).clicked() {
                        st.group = g.code.clone();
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
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text(crate::tl!("Filter")).desired_width(w));
    });
    ui.add_space(4.0);

    if let Some(group) = gallery.group(&st.group) {
        let wanted = st.filter.trim().to_lowercase();
        let items: Vec<&blkgal::GalleryItem> = group
            .items
            .iter()
            .filter(|i| wanted.is_empty() || i.name.to_lowercase().contains(&wanted) || i.description.to_lowercase().contains(&wanted))
            .collect();
        let missing = group.items.iter().filter(|i| i.path.is_none()).count();
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let mut line = crate::tf!("{n} drawings", n = items.len());
            if missing > 0 {
                line = format!("{line} · {}", crate::tf!("{n} not found", n = missing));
            }
            ui.weak(line);
        });
        egui::ScrollArea::vertical().id_salt("kv-gallery-items").auto_shrink([false, false]).show(ui, |ui| {
            for item in items {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let text = if item.description.is_empty() { item.name.clone() } else { format!("{} — {}", item.name, item.description) };
                    let w = (ui.available_width() - 8.0).max(60.0);
                    let found = item.path.is_some();
                    let r = ui.add_enabled_ui(found, |ui| ui.add_sized([w, 20.0], egui::Button::new(text).frame_when_inactive(false).truncate())).inner;
                    let r = match &item.path {
                        Some(p) => r.on_hover_text(p.as_str()),
                        None => r.on_disabled_hover_text(crate::tl!("No drawing with this name was found beside the catalogue")),
                    };
                    if r.clicked() {
                        place = Some(item.clone());
                    }
                });
            }
        });
    } else {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.weak(crate::tl!("Choose a group."));
        });
    }

    ui.data_mut(|d| d.insert_temp(state_id(), st));
    if let Some(item) = place {
        insert(app, &item);
    }
}

/// Define the drawing as a block (unless the drawing has one by that name) and start INSERT on it.
fn insert(app: &mut CadApp, item: &blkgal::GalleryItem) {
    let Some(path) = &item.path else { return };
    if app.session.current_prompt().is_some() {
        app.session.cancel();
    }
    let here = app.session.doc().ok().is_some_and(|d| d.block(&item.name).is_some());
    let name = if here {
        item.name.clone()
    } else {
        match app.run("blocklibimport", json!({ "path": path, "name": item.name })) {
            Ok(v) => v.get("name").and_then(Value::as_str).unwrap_or(&item.name).to_string(),
            Err(e) => {
                app.set_status(e);
                return;
            }
        }
    };
    if let Err(e) = app.session.start("insert") {
        app.set_status(e.to_string());
        return;
    }
    if let Err(e) = app.session.input(Input::Text(name)) {
        app.set_status(e.to_string());
    }
}
