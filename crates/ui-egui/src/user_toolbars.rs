//! KV fork: the My Toolbars palette. It shows the toolbars of the loaded customization packages
//! (CUILOAD) as rows of image buttons; a click runs the button's macro as typed input.
//!
//! Packages, and which toolbars are shown, are the engine's (`cmd::cui`); this module only draws
//! them and changes them through the CUILOAD/CUIUNLOAD/CUITOOLBAR commands.

use std::collections::HashMap;
use std::sync::Arc;

use cadcraft_engine::cmd::cui::{self, LoadedCui};
use cadcraft_engine::cuix::{CuiPackage, Toolbar, ToolbarItem};
use serde_json::{Value, json};

use crate::CadApp;
use crate::docking::Panel;

const BUTTON: f32 = 24.0;

/// Window ▸ My Toolbars, and typed CUITOOLBAR with no parameters, open the palette.
pub fn route(app: &mut CadApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "ui.dialog.usertoolbars" || (id == "cuitoolbar" && params.is_null()) {
        return Some(crate::docking::command(app, false, &json!({ "operation": "open", "panel": Panel::UserToolbars.id() })));
    }
    None
}

/// Decoded button images by package path and image name; `None` when the bytes don't decode.
#[derive(Clone, Default)]
struct Icons(HashMap<(String, String), Option<egui::TextureHandle>>);

#[derive(Clone, Default)]
struct State {
    new_path: String,
}

enum Act {
    /// A button's macro, and the package it is in.
    Run(String, String),
    Load(String),
    Pick,
    Unload(String),
    Show(String, String, bool),
    /// Put a toolbar on a side ("top", "left", "right") or back in the palette.
    Place(String, String, &'static str),
    /// Dock a dragged toolbar on a side, at an index among that side's toolbars.
    Dock(String, String, &'static str, usize),
    /// Leave a dragged toolbar floating with its corner at a window point.
    Float(String, String, egui::Pos2),
}

/// Run what a click asked for (all but Load, which the palette's own form handles).
fn apply(app: &mut CadApp, ctx: &egui::Context, act: Act) {
    match act {
        Act::Run(m, path) => run_macro(app, ctx, &path, &m),
        Act::Pick => {
            if let Some(path) = app.services.pick_open.as_ref().and_then(|f| f()) {
                let _ = app.run("cuiload", json!({ "path": path }));
            }
        }
        Act::Load(path) => {
            let _ = app.run("cuiload", json!({ "path": path }));
        }
        Act::Unload(path) => {
            let _ = app.run("cuiunload", json!({ "path": path }));
        }
        Act::Show(path, name, show) => {
            let _ = app.run("cuitoolbar", json!({ "op": if show { "show" } else { "hide" }, "path": path, "name": name }));
        }
        Act::Place(path, name, side) => {
            let _ = app.run("cuitoolbar", json!({ "op": "place", "path": path, "name": name, "side": side }));
        }
        Act::Dock(path, name, side, index) => {
            let _ = app.run("cuitoolbar", json!({ "op": "place", "path": path, "name": name, "side": side, "index": index }));
        }
        Act::Float(path, name, at) => {
            let _ = app.run("cuitoolbar", json!({ "op": "place", "path": path, "name": name, "side": "float", "x": at.x, "y": at.y }));
        }
    }
}

/// The right-click menu of a toolbar: where it sits, or hide it.
fn place_menu(ui: &mut egui::Ui, path: &str, name: &str, current: &str, act: &mut Option<Act>) {
    ui.label(egui::RichText::new(name).strong());
    ui.separator();
    for (side, label) in [("top", crate::tl!("Dock at the top")), ("left", crate::tl!("Dock on the left")), ("right", crate::tl!("Dock on the right")), ("palette", crate::tl!("Show in the palette"))] {
        if ui.radio(current == side, label).clicked() {
            *act = Some(Act::Place(path.to_string(), name.to_string(), side));
            ui.close();
        }
    }
    ui.separator();
    if ui.button(crate::tl!("Hide")).clicked() {
        *act = Some(Act::Show(path.to_string(), name.to_string(), false));
        ui.close();
    }
}

/// A toolbar being dragged by its handle.
#[derive(Clone, Debug)]
struct Dragging {
    path: String,
    name: String,
    /// The pointer's offset from the toolbar's corner when the drag began.
    grab: egui::Vec2,
}

/// Where docked toolbars' handles were last frame, by side: (package, toolbar, handle rect).
#[derive(Clone, Default)]
struct Handles(Vec<(String, String, String, egui::Rect)>);

/// Where a drop at `p` puts a toolbar: side, index among that side's toolbars, or a floating corner.
enum Drop {
    Side(&'static str, usize),
    Float(egui::Pos2),
}

fn drag_id() -> egui::Id {
    egui::Id::unique("kv-toolbar-drag")
}

fn handles_id() -> egui::Id {
    egui::Id::unique("kv-toolbar-handles")
}

/// The drop target of the pointer at `p`, given last frame's handles and bar areas.
fn drop_at(ctx: &egui::Context, p: egui::Pos2, grab: egui::Vec2, handles: &Handles, bars: &HashMap<&'static str, egui::Rect>, dragged: &str) -> Drop {
    let screen = ctx.content_rect();
    let near = |side: &str, edge: bool| bars.get(side).is_some_and(|r| r.expand(12.0).contains(p)) || edge;
    let index = |side: &str, by_x: bool| {
        handles.0.iter().filter(|(s, _, n, _)| s == side && n != dragged).filter(|(_, _, _, r)| if by_x { r.center().x < p.x && (side != "top" || r.center().y < p.y + 14.0) } else { r.center().y < p.y }).count()
    };
    if near("top", p.y < screen.top() + 110.0) {
        // Rows wrap: a handle on an earlier row, or earlier on this row, comes before.
        let before = handles.0.iter().filter(|(s, _, n, _)| s == "top" && n != dragged).filter(|(_, _, _, r)| r.bottom() < p.y - 4.0 || ((r.center().y - p.y).abs() <= 14.0 && r.center().x < p.x)).count();
        return Drop::Side("top", before);
    }
    if near("left", p.x < screen.left() + 70.0) {
        return Drop::Side("left", index("left", true));
    }
    if near("right", p.x > screen.right() - 70.0) {
        return Drop::Side("right", index("right", true));
    }
    Drop::Float(p - grab)
}

/// The toolbars docked on the window's sides, drawn as bars around the drawing, and the floating
/// ones over it. Called once a frame by the window layout, before the central area.
pub fn docked_bars(app: &mut CadApp, ui: &mut egui::Ui) {
    let loaded = cui::loaded();
    let ctx = ui.ctx().clone();
    let visuals = ui.visuals().clone();
    let mut act: Option<Act> = None;
    let on = |side: &str| -> Vec<(String, Arc<CuiPackage>, Toolbar, (usize, usize, usize))> {
        let mut out = Vec::new();
        for (li, l) in loaded.iter().enumerate() {
            let Ok(pkg) = &l.package else { continue };
            for (ti, t) in pkg.toolbars.iter().enumerate().filter(|(_, t)| l.entry.shown.contains(&t.name) && l.entry.place(&t.name) == side) {
                let (a, b) = l.entry.rank(&t.name, ti);
                out.push((l.entry.path.clone(), pkg.clone(), t.clone(), (li, a, b)));
            }
        }
        out.sort_by_key(|(_, _, _, k)| *k);
        out
    };
    let (top, left, right) = (on("top"), on("left"), on("right"));
    let floating: Vec<(String, Arc<CuiPackage>, Toolbar, (f32, f32))> = loaded
        .iter()
        .filter_map(|l| l.package.as_ref().ok().map(|p| (l, p)))
        .flat_map(|(l, pkg)| {
            pkg.toolbars.iter().filter(|t| l.entry.shown.contains(&t.name)).filter_map(|t| l.entry.float_at(&t.name).filter(|_| l.entry.place(&t.name) == "float").map(|at| (l.entry.path.clone(), pkg.clone(), t.clone(), at))).collect::<Vec<_>>()
        })
        .collect();
    let dragging: Option<Dragging> = ctx.data(|d| d.get_temp(drag_id()));
    let old_handles: Handles = ctx.data(|d| d.get_temp(handles_id())).unwrap_or_default();
    let mut handles = Handles::default();
    let mut bar_rects: HashMap<&'static str, egui::Rect> = HashMap::new();
    let fill = crate::theme::Tokens::get().chrome;
    let bar_frame = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(4, 2));
    if !top.is_empty() {
        let r = egui::Panel::top("kv_user_bars_top").frame(bar_frame).resizable(false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for (i, (path, pkg, t, _)) in top.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(6.0);
                    }
                    let g = grip(ui, path, &t.name, "top", &mut act);
                    handles.0.push(("top".into(), path.clone(), t.name.clone(), g));
                    toolbar_row(ui, path, pkg, t, &mut act, 0);
                }
            });
        });
        bar_rects.insert("top", r.response.rect);
    }
    for (id, bars, side) in [("kv_user_bars_left", &left, "left"), ("kv_user_bars_right", &right, "right")] {
        if bars.is_empty() {
            continue;
        }
        let w = bars.len() as f32 * (BUTTON + 6.0) + 8.0;
        let panel = if side == "left" { egui::Panel::left(id) } else { egui::Panel::right(id) };
        let r = panel.frame(bar_frame).exact_size(w).resizable(false).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt((id, "scroll")).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                    for (path, pkg, t, _) in bars.iter() {
                        ui.vertical(|ui| {
                            ui.set_width(BUTTON + 2.0);
                            let g = grip(ui, path, &t.name, side, &mut act);
                            handles.0.push((side.into(), path.clone(), t.name.clone(), g));
                            toolbar_row(ui, path, pkg, t, &mut act, 0);
                        });
                    }
                });
            });
        });
        bar_rects.insert(side, r.response.rect);
    }
    for (path, pkg, t, (x, y)) in &floating {
        let screen = ctx.content_rect();
        let at = egui::pos2(x.clamp(screen.left(), (screen.right() - 40.0).max(screen.left())), y.clamp(screen.top(), (screen.bottom() - 30.0).max(screen.top())));
        egui::Area::new(egui::Id::unique("kv-floating-toolbar").with((path, &t.name))).fixed_pos(at).order(egui::Order::Middle).show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                    grip(ui, path, &t.name, "float", &mut act);
                    toolbar_row(ui, path, pkg, t, &mut act, 0);
                });
            });
        });
    }
    ctx.data_mut(|d| d.insert_temp(handles_id(), handles));

    // A drag in progress: a ghost at the pointer, and the drop on release.
    if let Some(drag) = dragging {
        let pointer = ctx.pointer_latest_pos();
        let released = ctx.input(|i| i.pointer.any_released() || !i.pointer.any_down());
        if let Some(p) = pointer {
            let target = drop_at(&ctx, p, drag.grab, &old_handles, &bar_rects, &drag.name);
            let hint = match &target {
                Drop::Side("top", _) => crate::tl!("dock at the top"),
                Drop::Side("left", _) => crate::tl!("dock on the left"),
                Drop::Side(_, _) => crate::tl!("dock on the right"),
                Drop::Float(_) => crate::tl!("floating"),
            };
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("kv-toolbar-ghost")));
            let corner = p - drag.grab;
            let galley = painter.layout_no_wrap(format!("{}  ({hint})", drag.name), egui::FontId::proportional(12.0), visuals.strong_text_color());
            let rect = egui::Rect::from_min_size(corner, galley.size() + egui::vec2(12.0, 8.0));
            painter.rect_filled(rect, 4.0, visuals.selection.bg_fill.gamma_multiply(0.85));
            painter.galley(corner + egui::vec2(6.0, 4.0), galley, visuals.strong_text_color());
            if released {
                act = Some(match target {
                    Drop::Side(side, index) => Act::Dock(drag.path.clone(), drag.name.clone(), side, index),
                    Drop::Float(at) => Act::Float(drag.path.clone(), drag.name.clone(), at),
                });
            } else {
                ctx.request_repaint();
            }
        }
        if released {
            ctx.data_mut(|d| d.remove::<Dragging>(drag_id()));
        }
    }
    if let Some(a) = act {
        apply(app, &ctx, a);
    }
}

/// The handle at a toolbar's start: drag it to move the toolbar, right-click it for the place
/// menu. Returns its rect.
fn grip(ui: &mut egui::Ui, path: &str, name: &str, side: &str, act: &mut Option<Act>) -> egui::Rect {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(8.0, BUTTON), egui::Sense::click_and_drag());
    let color = if r.hovered() || r.dragged() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
    for i in 0..4 {
        let y = rect.top() + 5.0 + i as f32 * 4.5;
        ui.painter().circle_filled(egui::pos2(rect.center().x - 1.5, y), 1.1, color);
        ui.painter().circle_filled(egui::pos2(rect.center().x + 1.5, y), 1.1, color);
    }
    let r = r.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(format!("{name}\n{}", crate::tl!("Drag to move this toolbar; right-click for more")));
    let label = name.to_string();
    r.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if r.drag_started() {
        let grab = r.interact_pointer_pos().map_or(egui::Vec2::ZERO, |p| p - rect.min);
        ui.ctx().data_mut(|d| d.insert_temp(drag_id(), Dragging { path: path.to_string(), name: name.to_string(), grab }));
    }
    r.context_menu(|ui| place_menu(ui, path, name, side, act));
    rect
}

pub fn section(app: &mut CadApp, ui: &mut egui::Ui) {
    let state_id = egui::Id::unique("kv-user-toolbars-state");
    let mut st: State = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
    let mut act: Option<Act> = None;
    let loaded = cui::loaded();

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        if ui.button(crate::tl!("Load Package...")).on_hover_text(crate::tl!("Add a .cuix toolbar package")).clicked() {
            act = Some(Act::Pick);
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let label = ui.label(crate::tl!("File"));
        let w = (ui.available_width() - 70.0).max(60.0);
        let edit = ui.add(egui::TextEdit::singleline(&mut st.new_path).hint_text("C:\\...\\file.cuix").desired_width(w)).labelled_by(label.id);
        let typed = !st.new_path.trim().is_empty();
        if ui.add_enabled(typed, egui::Button::new(crate::tl!("Load"))).clicked() || (typed && edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            act = Some(Act::Load(st.new_path.trim().to_string()));
        }
    });
    ui.add_space(4.0);

    if loaded.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.weak(crate::tl!("No toolbar package is loaded. Load a .cuix file, or type CUILOAD."));
        });
    }

    for l in &loaded {
        package_section(ui, l, &mut act);
    }

    ui.data_mut(|d| d.insert_temp(state_id, st));
    match act {
        Some(Act::Load(path)) => {
            if app.run("cuiload", json!({ "path": path })).is_ok() {
                ui.data_mut(|d| d.insert_temp(state_id, State::default()));
            }
        }
        Some(a) => apply(app, ui.ctx(), a),
        None => {}
    }
}

fn package_section(ui: &mut egui::Ui, l: &LoadedCui, act: &mut Option<Act>) {
    let path = l.entry.path.clone();
    let pkg = match &l.package {
        Ok(p) => p.clone(),
        Err(why) => {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.colored_label(ui.visuals().warn_fg_color, why);
                if ui.small_button(crate::tl!("Unload")).clicked() {
                    *act = Some(Act::Unload(path.clone()));
                }
            });
            return;
        }
    };
    let title = if pkg.group.is_empty() { path.clone() } else { pkg.group.clone() };
    egui::CollapsingHeader::new(title).id_salt(("kv-cui", &path)).default_open(true).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.menu_button(crate::tl!("Toolbars"), |ui| {
                for t in &pkg.toolbars {
                    let mut on = l.entry.shown.contains(&t.name);
                    let place = l.entry.place(&t.name);
                    let text = match place {
                        "top" => format!("{} — {}", t.name, crate::tl!("top")),
                        "left" => format!("{} — {}", t.name, crate::tl!("left")),
                        "right" => format!("{} — {}", t.name, crate::tl!("right")),
                        _ => t.name.clone(),
                    };
                    let r = ui.checkbox(&mut on, text);
                    if r.changed() {
                        *act = Some(Act::Show(path.clone(), t.name.clone(), on));
                    }
                    r.context_menu(|ui| place_menu(ui, &path, &t.name, place, act));
                }
            });
            if ui.small_button(crate::tl!("Unload")).on_hover_text(path.as_str()).clicked() {
                *act = Some(Act::Unload(path.clone()));
            }
        });
        for t in pkg.toolbars.iter().filter(|t| l.entry.shown.contains(&t.name) && l.entry.place(&t.name) == "palette") {
            ui.add_space(2.0);
            let title = ui
                .add(egui::Label::new(egui::RichText::new(&t.name).weak()).sense(egui::Sense::click_and_drag()))
                .on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(crate::tl!("Drag onto the drawing's edges to dock this toolbar; right-click for more"));
            if title.drag_started() {
                ui.ctx().data_mut(|d| d.insert_temp(drag_id(), Dragging { path: path.clone(), name: t.name.clone(), grab: egui::vec2(4.0, 4.0) }));
            }
            title.context_menu(|ui| place_menu(ui, &path, &t.name, "palette", act));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                toolbar_row(ui, &path, &pkg, t, act, 0);
            });
        }
    });
}

fn toolbar_row(ui: &mut egui::Ui, path: &str, pkg: &Arc<CuiPackage>, t: &Toolbar, act: &mut Option<Act>, depth: usize) {
    for (i, item) in t.items.iter().enumerate() {
        match item {
            ToolbarItem::Separator => {
                ui.separator();
            }
            ToolbarItem::Button { name, command, small_image, large_image } => {
                let r = image_button(ui, path, pkg, name, small_image.as_deref().or(large_image.as_deref()));
                let r = match command {
                    Some(c) => r.on_hover_text(format!("{name}\n{c}")),
                    None => r.on_hover_text(format!("{name}\n{}", crate::tl!("(this button has no command in the package)"))),
                };
                if r.clicked()
                    && let Some(c) = command
                {
                    *act = Some(Act::Run(c.clone(), path.to_string()));
                }
            }
            ToolbarItem::Flyout { name, target, small_image, large_image } => {
                let Some(sub) = pkg.toolbar(target) else { continue };
                if depth > 3 {
                    continue;
                }
                let icon = small_image.as_deref().or(large_image.as_deref()).or_else(|| first_image(sub));
                let id = ui.make_persistent_id(("kv-flyout", path, &t.name, i));
                let r = image_button(ui, path, pkg, name, icon).on_hover_text(format!("{name} ▸"));
                egui::Popup::from_toggle_button_response(&r).id(id).close_behavior(egui::PopupCloseBehavior::CloseOnClick).show(|ui| {
                    ui.set_min_width(BUTTON * 4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        toolbar_row(ui, path, pkg, sub, act, depth + 1);
                    });
                });
            }
        }
    }
}

fn first_image(t: &Toolbar) -> Option<&str> {
    t.items.iter().find_map(|i| match i {
        ToolbarItem::Button { small_image, large_image, .. } | ToolbarItem::Flyout { small_image, large_image, .. } => small_image.as_deref().or(large_image.as_deref()),
        ToolbarItem::Separator => None,
    })
}

/// A square button with the package image, or the name's first letters when there is none.
fn image_button(ui: &mut egui::Ui, path: &str, pkg: &CuiPackage, name: &str, image: Option<&str>) -> egui::Response {
    let texture = image.and_then(|img| icon(ui.ctx(), path, pkg, img));
    let size = egui::vec2(BUTTON, BUTTON);
    let r = match texture {
        Some(tex) => ui.add(egui::Button::image(egui::Image::new((tex.id(), egui::vec2(16.0, 16.0)))).min_size(size)),
        None => {
            let short: String = name.chars().filter(|c| !c.is_whitespace()).take(3).collect();
            ui.add(egui::Button::new(egui::RichText::new(short).small()).min_size(size))
        }
    };
    let label = name.to_string();
    r.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    r
}

fn icon(ctx: &egui::Context, path: &str, pkg: &CuiPackage, name: &str) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("kv-user-toolbar-icons");
    let key = (path.to_string(), name.to_lowercase());
    if let Some(hit) = ctx.data(|d| d.get_temp::<Icons>(id)).and_then(|c| c.0.get(&key).cloned()) {
        return hit;
    }
    let tex = pkg.image(name).and_then(|bytes| image::load_from_memory(bytes).ok()).map(|img| {
        let rgba = img.to_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        ctx.load_texture(format!("kv-cui:{}:{}", key.0, key.1), egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), egui::TextureOptions::LINEAR)
    });
    ctx.data_mut(|d| {
        let mut c: Icons = d.get_temp(id).unwrap_or_default();
        c.0.insert(key, tex.clone());
        d.insert_temp(id, c);
    });
    tex
}

/// One step of a button macro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MacroStep {
    /// `^C`: cancel what is running.
    Cancel,
    /// A line of input: a word, a LISP expression, or empty (Enter).
    Line(String),
    /// Something CADCraft cannot run; the rest of the macro is dropped.
    Unsupported(String),
}

/// Split a menu macro into steps. `^C` cancels; a parenthesised expression is one line of LISP;
/// a word ends at a space or `;`, and a `;` with no word before it is Enter. `$I=`/`$S=` menu
/// swaps, `^P` and a leading `*` repeat are dropped; a `\` pause stops the macro there (the user
/// carries on by hand).
pub(crate) fn macro_steps(text: &str) -> Vec<MacroStep> {
    let mut out = Vec::new();
    let s: Vec<char> = text.trim_start_matches('*').chars().collect();
    let mut i = 0;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut Vec<MacroStep>| {
        if !word.is_empty() {
            let w = std::mem::take(word);
            if !w.starts_with('$') {
                out.push(MacroStep::Line(w));
            }
            true
        } else {
            false
        }
    };
    while i < s.len() {
        let c = s[i];
        if c == '^' && i + 1 < s.len() {
            flush(&mut word, &mut out);
            match s[i + 1].to_ascii_uppercase() {
                'C' => out.push(MacroStep::Cancel),
                'M' => out.push(MacroStep::Line(String::new())),
                _ => {}
            }
            i += 2;
            continue;
        }
        if c == '(' && word.is_empty() {
            let start = i;
            let (mut depth, mut in_str) = (0i32, false);
            while i < s.len() {
                match s[i] {
                    '\\' if in_str => i += 1,
                    '"' => in_str = !in_str,
                    '(' if !in_str => depth += 1,
                    ')' if !in_str => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            let end = (i + 1).min(s.len());
            let expr: String = s[start..end].iter().collect();
            if expr.to_ascii_lowercase().contains("(netload") {
                out.push(MacroStep::Unsupported(expr));
                return out;
            }
            out.push(MacroStep::Line(expr));
            i = end;
            continue;
        }
        match c {
            ';' => {
                if !flush(&mut word, &mut out) {
                    out.push(MacroStep::Line(String::new()));
                }
            }
            ' ' | '\t' | '\r' | '\n' => {
                flush(&mut word, &mut out);
            }
            '\\' => {
                flush(&mut word, &mut out);
                return out;
            }
            _ => word.push(c),
        }
        i += 1;
    }
    flush(&mut word, &mut out);
    out
}

/// Words that name another program's add-ins, which CADCraft cannot load.
fn unsupported_word(w: &str) -> bool {
    let l = w.trim_start_matches(['_', '.']).to_ascii_lowercase();
    l == "netload" || l.ends_with("_net")
}

/// The gallery word of a button (`BLKGAL_NET;catalogue;group;`), which the Block Gallery serves.
fn gallery_word(w: &str) -> bool {
    let l = w.trim_start_matches(['_', '.']).to_ascii_lowercase();
    l == "blkgal_net" || l == "blkgal"
}

/// Run a button macro of the package at `package` as typed input.
fn run_macro(app: &mut CadApp, ctx: &egui::Context, package: &str, text: &str) {
    // A text library button (`… _note_xxx` with note_xxx.json beside the package) opens the Text
    // Library; the LISP it would load first is the old tool, which the palette replaces.
    let all = macro_steps(text);
    if let Some(file) = all.iter().find_map(|s| match s {
        MacroStep::Line(l) if !l.starts_with('(') => crate::text_library::library_for(l, package),
        _ => None,
    }) {
        crate::text_library::show(app, ctx, &file);
        return;
    }
    let mut steps = all.into_iter();
    while let Some(step) = steps.next() {
        match step {
            MacroStep::Line(l) if gallery_word(&l) => {
                let mut arg = || match steps.next() {
                    Some(MacroStep::Line(a)) => a,
                    _ => String::new(),
                };
                let (file, group) = (arg(), arg());
                let base = std::path::Path::new(package).parent().map(|p| p.to_string_lossy().into_owned());
                crate::block_gallery::show(app, ctx, &file, base.as_deref(), &group);
                return;
            }
            MacroStep::Cancel => app.session.cancel(),
            MacroStep::Line(l) if unsupported_word(&l) => {
                app.session.echo(crate::tf!("This button runs {name}, a .NET add-in that CADCraft cannot load.", name = l));
                return;
            }
            MacroStep::Line(l) => {
                let l = if l.starts_with('(') { l } else { l.trim_start_matches(['_', '.']).to_string() };
                if app.cmdline(&l).is_some() {
                    return;
                }
            }
            MacroStep::Unsupported(what) => {
                app.session.echo(crate::tf!("This button loads a .NET add-in ({what}), which CADCraft cannot run.", what = what));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MacroStep::{Cancel, Line, Unsupported};
    use super::*;

    #[test]
    fn a_load_then_run_macro_is_a_lisp_line_then_the_command() {
        let steps = macro_steps(r#"^C^C(if (NULL c:EDATACIRC)(load "SVLHNES_AGVGOI")) _EDATACIRC"#);
        assert_eq!(steps, vec![Cancel, Cancel, Line(r#"(if (NULL c:EDATACIRC)(load "SVLHNES_AGVGOI"))"#.into()), Line("_EDATACIRC".into())]);
    }

    #[test]
    fn semicolons_end_words_and_alone_are_enter() {
        assert_eq!(macro_steps("^C^CBLKGAL_NET;lib.json;ΒΕΛΑΚΙΑ;;"), vec![Cancel, Cancel, Line("BLKGAL_NET".into()), Line("lib.json".into()), Line("ΒΕΛΑΚΙΑ".into()), Line(String::new())]);
    }

    #[test]
    fn menu_swaps_are_dropped_and_parentheses_inside_strings_do_not_close() {
        let steps = macro_steps(r#"^C^C^C$S=Plus (princ ")(") _X"#);
        assert_eq!(steps, vec![Cancel, Cancel, Cancel, Line(r#"(princ ")(")"#.into()), Line("_X".into())]);
    }

    #[test]
    fn a_netload_stops_the_macro() {
        let steps = macro_steps(r#"^C^C(if (NULL C:rackdim)(netload "c:\\kv\\R.dll")) _rackdim"#);
        assert!(matches!(steps.last(), Some(Unsupported(_))));
        assert!(!steps.contains(&Line("_rackdim".into())));
    }
}
