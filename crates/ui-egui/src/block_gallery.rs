//! KV fork: the Block Gallery palette. It lists one group of a gallery catalogue (`arx_lib.json`,
//! read by the engine's BLKGAL) with each drawing's description; a click places the drawing as a
//! block, as INSERT does. Toolbar buttons `BLKGAL_NET;arx_lib.json;GROUP;` open it on that group.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cadcraft_engine::Input;
use cadcraft_engine::cmd::blkgal;
use cadcraft_engine::doc::Block;
use serde_json::{Value, json};

use crate::blocks_palette::{Shape, outline, paint_preview};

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
    /// A list of names instead of picture tiles.
    list: bool,
}

/// How long the worker may spend on one drawing's picture.
const WORKER_DEADLINE: Duration = Duration::from_millis(600);
/// Most pictures kept; past this the oldest group's are dropped.
const MAX_PICTURES: usize = 6000;
const TILE: f32 = 84.0;

/// Pictures by drawing path (`None`: the drawing has none), built on a worker thread.
#[derive(Default)]
struct Previews {
    shapes: HashMap<String, Option<Arc<Shape>>>,
    /// The group the worker builds, and how to stop it.
    working: Option<(String, Arc<AtomicBool>)>,
}

static PREVIEWS: Mutex<Option<Previews>> = Mutex::new(None);

/// The picture of `path` if built: `Some(None)` when it has none, `None` while it waits.
fn preview(path: &str) -> Option<Option<Arc<Shape>>> {
    PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|p| p.shapes.get(path).cloned())
}

/// Start building the pictures of `paths` (group `key`) unless that is under way; a worker on
/// another group is stopped.
fn build_previews(ctx: &egui::Context, key: &str, paths: Vec<String>) {
    let mut guard = PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner);
    let p = guard.get_or_insert_with(Previews::default);
    if p.working.as_ref().is_some_and(|(k, _)| k == key) {
        return;
    }
    if let Some((_, stop)) = p.working.take() {
        stop.store(true, Ordering::Relaxed);
    }
    let todo: Vec<String> = paths.into_iter().filter(|x| !p.shapes.contains_key(x)).collect();
    if todo.is_empty() {
        return;
    }
    if p.shapes.len() + todo.len() > MAX_PICTURES {
        p.shapes.clear();
    }
    let stop = Arc::new(AtomicBool::new(false));
    p.working = Some((key.to_string(), stop.clone()));
    drop(guard);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let key = key.to_string();
        let _ = std::thread::Builder::new().name("block-gallery-previews".into()).spawn(move || {
            for path in todo {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let shape = std::panic::catch_unwind(|| picture_of(&path, &stop)).ok().flatten();
                if let Some(p) = PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                    p.shapes.insert(path, shape.map(Arc::new));
                }
                ctx.request_repaint();
            }
            if let Some(p) = PREVIEWS.lock().unwrap_or_else(PoisonError::into_inner).as_mut()
                && p.working.as_ref().is_some_and(|(k, _)| *k == key)
            {
                p.working = None;
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (ctx, todo, stop);
}

/// A drawing's model space drawn as a block picture.
fn picture_of(path: &str, stop: &Arc<AtomicBool>) -> Option<Shape> {
    let d = cadcraft_engine::cmd::read_library_file(path).ok()?;
    let mut b = Block::new("*preview");
    b.entities = d.model.clone();
    outline(&d, &b, stop, Some(WORKER_DEADLINE))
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
        let w = (ui.available_width() - 70.0).max(60.0);
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text(crate::tl!("Filter")).desired_width(w));
        ui.toggle_value(&mut st.list, crate::tl!("List")).on_hover_text(crate::tl!("Show names in a list instead of pictures"));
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
        let key = format!("{}|{}", st.file, group.code);
        build_previews(ui.ctx(), &key, group.items.iter().filter_map(|i| i.path.clone()).collect());
        let color = ui.visuals().text_color();
        egui::ScrollArea::vertical().id_salt("kv-gallery-items").auto_shrink([false, false]).show(ui, |ui| {
            if st.list {
                for item in &items {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let text = if item.description.is_empty() { item.name.clone() } else { format!("{} — {}", item.name, item.description) };
                        let w = (ui.available_width() - 8.0).max(60.0);
                        let r = ui
                            .add_enabled_ui(item.path.is_some(), |ui| {
                                ui.add_sized([w, 20.0], egui::Button::new(text).frame_when_inactive(false).truncate().wrap_mode(egui::TextWrapMode::Truncate)).on_hover_text(item.path.clone().unwrap_or_default())
                            })
                            .inner;
                        if r.clicked() {
                            place = Some((*item).clone());
                        }
                    });
                }
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for item in &items {
                    let found = item.path.is_some();
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(TILE, TILE + 16.0), if found { egui::Sense::click() } else { egui::Sense::hover() });
                    let name = item.name.clone();
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, found, &name));
                    if r.hovered() && found {
                        ui.painter().rect_filled(rect, 4.0, ui.visuals().widgets.hovered.bg_fill);
                    }
                    let pic = egui::Rect::from_min_size(rect.min, egui::vec2(TILE, TILE));
                    let shape = item.path.as_deref().and_then(preview);
                    if shape.is_none() && found {
                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                    }
                    let shape = shape.flatten();
                    paint_preview(ui, pic.shrink(6.0), shape.as_deref(), if found { color } else { ui.visuals().weak_text_color() });
                    let galley = ui.painter().layout(item.name.clone(), egui::FontId::proportional(11.0), color, TILE);
                    let at = egui::pos2(rect.center().x - galley.size().x.min(TILE) / 2.0, pic.bottom());
                    ui.painter().with_clip_rect(rect).galley(at, galley, color);
                    let tip = match (&item.path, item.description.is_empty()) {
                        (None, _) => format!("{}\n{}", item.name, crate::tl!("No drawing with this name was found beside the catalogue")),
                        (Some(_), true) => item.name.clone(),
                        (Some(_), false) => format!("{}\n{}", item.name, item.description),
                    };
                    if r.on_hover_text(tip).clicked() && found {
                        place = Some((*item).clone());
                    }
                }
            });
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

