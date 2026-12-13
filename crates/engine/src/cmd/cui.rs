//! KV fork: CUILOAD, CUIUNLOAD and CUITOOLBAR keep a list of customization packages (`.cuix`)
//! whose toolbars the UI shows as clickable tool rows.
//!
//! The list (`cui-toolbars.json` in the settings folder) holds each package's path and which of
//! its toolbars are shown. Packages are read on demand through [`loaded`] and cached until their
//! file changes, so the UI can ask every frame.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandSpec, always, bad, str_param};
use crate::cuix::{CuiPackage, ToolbarItem};
use crate::{Accept, Input, Interactive, Prompt, Result, Session, Step};

const LIST_FILE: &str = "cui-toolbars.json";
const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: usize = 64 << 20;
const MAX_LIST_BYTES: usize = 1 << 20;

/// One package in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuiEntry {
    pub path: String,
    /// Names of the toolbars shown, in the package's order of toolbars.
    #[serde(default)]
    pub shown: Vec<String>,
    /// Where a shown toolbar sits when not in the palette: toolbar name → "top", "left", "right"
    /// or "float:X,Y" (floating, its top-left corner at window point X,Y).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub placement: std::collections::BTreeMap<String, String>,
    /// The order of docked toolbars on their side; a toolbar not listed comes after, in the
    /// package's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
}

/// The sides a toolbar can sit on besides the palette.
pub const SIDES: [&str; 3] = ["top", "left", "right"];

impl CuiEntry {
    /// Where toolbar `name` sits: "palette", "top", "left", "right" or "float".
    pub fn place(&self, name: &str) -> &str {
        match self.placement.get(name).map(String::as_str) {
            Some(p) if SIDES.contains(&p) => p,
            Some(p) if self.float_at(name).is_some() && p.starts_with("float:") => "float",
            _ => "palette",
        }
    }

    /// Where floating toolbar `name` sits.
    pub fn float_at(&self, name: &str) -> Option<(f32, f32)> {
        let (x, y) = self.placement.get(name)?.strip_prefix("float:")?.split_once(',')?;
        let (x, y) = (x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?);
        (x.is_finite() && y.is_finite()).then_some((x, y))
    }

    /// Where `name` comes among docked toolbars (smaller first).
    pub fn rank(&self, name: &str, package_index: usize) -> (usize, usize) {
        match self.order.iter().position(|n| n == name) {
            Some(i) => (0, i),
            None => (1, package_index),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CuiList {
    #[serde(default)]
    files: Vec<CuiEntry>,
}

/// A package of the list, as the UI draws it.
#[derive(Clone, Debug)]
pub struct LoadedCui {
    pub entry: CuiEntry,
    /// The read package, or why it could not be read.
    pub package: std::result::Result<Arc<CuiPackage>, String>,
}

struct Cached {
    path: String,
    stamp: Option<SystemTime>,
    package: std::result::Result<Arc<CuiPackage>, String>,
}

static LIST: Mutex<Option<CuiList>> = Mutex::new(None);
static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("cuiload", "Load Toolbar Package", run_load)
            .params("{path: a .cuix customization package} → {path, group, toolbars: [{name, shown, buttons}]}")
            .enabled(always)
            .noundo()
            .interactive(|_| Ok(Box::new(LoadM))),
        CommandSpec::new("cuiunload", "Unload Toolbar Package", run_unload)
            .params("{path: a loaded package} → {files: [path]}")
            .enabled(always)
            .noundo(),
        CommandSpec::new("cuitoolbar", "Package Toolbars", run_toolbar)
            .params("{op?: \"list\" (default)|\"show\"|\"hide\"|\"place\", name? (show, hide, place: a toolbar name, or \"*\" for all), side? (place: \"palette\"|\"top\"|\"left\"|\"right\"|\"float\"), x?, y? (float: window point of its corner), index? (top, left, right: its place among that side's toolbars, 0 first; default last), path? (the package; default: every package)} → {files: [{path, group, toolbars: [{name, shown, place, buttons}]}]}")
            .enabled(always)
            .noundo(),
    ]
}

/// Every package of the list, read (or from cache), for the UI.
pub fn loaded() -> Vec<LoadedCui> {
    list_files().into_iter().map(|entry| LoadedCui { package: package(&entry.path), entry }).collect()
}

/// Show or hide one toolbar of one package (the UI's checkbox). Unknown paths are ignored.
pub fn set_shown(path: &str, name: &str, show: bool) {
    let mut files = list_files();
    if let Some(e) = files.iter_mut().find(|e| e.path == path) {
        e.shown.retain(|n| n != name);
        if show {
            e.shown.push(name.to_string());
        }
        save_files(files);
    }
}

fn settings_path() -> Option<PathBuf> {
    crate::settings_dir::current().map(|d| d.join(LIST_FILE))
}

fn list_files() -> Vec<CuiEntry> {
    let Ok(mut guard) = LIST.lock() else { return Vec::new() };
    if guard.is_none() {
        *guard = Some(read_list());
    }
    guard.as_ref().map(|l| l.files.clone()).unwrap_or_default()
}

fn read_list() -> CuiList {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(p) = settings_path()
        && p.exists()
        && let Ok(bytes) = crate::capped_read::read_capped(&p, MAX_LIST_BYTES)
        && let Ok(mut list) = serde_json::from_slice::<CuiList>(&bytes)
    {
        list.files.truncate(MAX_FILES);
        return list;
    }
    CuiList::default()
}

fn save_files(files: Vec<CuiEntry>) {
    let list = CuiList { files };
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(p) = settings_path()
        && let Ok(bytes) = serde_json::to_vec_pretty(&list)
    {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = crate::atomic_write::write_atomic(&p, &bytes);
    }
    if let Ok(mut guard) = LIST.lock() {
        *guard = Some(list);
    }
}

fn stamp(path: &str) -> Option<SystemTime> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        None
    }
}

fn read_file(path: &str) -> std::result::Result<Arc<CuiPackage>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let bytes = crate::capped_read::read_capped(Path::new(path), MAX_FILE_BYTES).map_err(|e| format!("{path}: {e}"))?;
        crate::cuix::read(&bytes).map(Arc::new).map_err(|e| format!("{path}: {e}"))
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(format!("{path}: the web version cannot read files from disk"))
    }
}

/// The package at `path`, read again only when the file changed.
fn package(path: &str) -> std::result::Result<Arc<CuiPackage>, String> {
    let now = stamp(path);
    if let Ok(cache) = CACHE.lock()
        && let Some(c) = cache.iter().find(|c| c.path == path && c.stamp == now)
    {
        return c.package.clone();
    }
    let read = read_file(path);
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|c| c.path != path);
        cache.push(Cached { path: path.to_string(), stamp: now, package: read.clone() });
    }
    read
}

/// Toolbars no flyout opens: the ones a package means to be shown on their own.
fn top_level(p: &CuiPackage) -> Vec<String> {
    let targets: Vec<String> = p
        .toolbars
        .iter()
        .flat_map(|t| t.items.iter())
        .filter_map(|i| match i {
            ToolbarItem::Flyout { target, .. } => p.toolbar(target).map(|t| t.name.clone()),
            _ => None,
        })
        .collect();
    p.toolbars.iter().map(|t| t.name.clone()).filter(|n| !targets.contains(n)).collect()
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('\\', "/").to_lowercase();
    norm(a) == norm(b)
}

fn describe(entry: &CuiEntry, p: &CuiPackage) -> Value {
    let toolbars: Vec<Value> = p
        .toolbars
        .iter()
        .map(|t| {
            let buttons = t.items.iter().filter(|i| !matches!(i, ToolbarItem::Separator)).count();
            json!({ "name": t.name, "shown": entry.shown.contains(&t.name), "place": entry.place(&t.name), "buttons": buttons })
        })
        .collect();
    json!({ "path": entry.path, "group": p.group, "toolbars": toolbars })
}

/// CUILOAD: add a package to the list (again: re-read it), its top-level toolbars shown.
fn run_load(_s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").map(|s| s.trim().trim_matches('"')).filter(|s| !s.is_empty()).ok_or_else(|| bad("cuiload", "`path` is required"))?;
    if !Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("cuix")) {
        return Err(bad("cuiload", "a toolbar package is a .cuix file"));
    }
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|c| !same_path(&c.path, path));
    }
    let pkg = package(path).map_err(|e| bad("cuiload", e))?;
    let mut files = list_files();
    let entry = match files.iter().position(|e| same_path(&e.path, path)) {
        Some(i) => files[i].clone(),
        None => {
            if files.len() >= MAX_FILES {
                return Err(bad("cuiload", format!("at most {MAX_FILES} toolbar packages")));
            }
            let e = CuiEntry { path: path.to_string(), shown: top_level(&pkg), ..CuiEntry::default() };
            files.push(e.clone());
            e
        }
    };
    save_files(files);
    Ok(describe(&entry, &pkg))
}

/// CUIUNLOAD: take a package off the list.
fn run_unload(_s: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| bad("cuiunload", "`path` is required"))?;
    let mut files = list_files();
    let before = files.len();
    files.retain(|e| !same_path(&e.path, path));
    if files.len() == before {
        return Err(bad("cuiunload", format!("{path} is not loaded")));
    }
    save_files(files.clone());
    Ok(json!({ "files": files.iter().map(|e| e.path.clone()).collect::<Vec<_>>() }))
}

/// CUITOOLBAR: list the packages' toolbars, or show or hide some.
fn run_toolbar(_s: &mut Session, p: &Value) -> Result<Value> {
    let op = str_param(p, "op").unwrap_or("list");
    let only = str_param(p, "path");
    let mut files = list_files();
    match op {
        "list" => {}
        "show" | "hide" | "place" => {
            let name = str_param(p, "name").ok_or_else(|| bad("cuitoolbar", "`name` is required"))?;
            let side = str_param(p, "side").unwrap_or("palette");
            if op == "place" && side != "palette" && side != "float" && !SIDES.contains(&side) {
                return Err(bad("cuitoolbar", format!("unknown side \"{side}\"")));
            }
            let num = |k: &str| p.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
            let float = if side == "float" {
                let (Some(x), Some(y)) = (num("x"), num("y")) else { return Err(bad("cuitoolbar", "a floating toolbar needs `x` and `y`")) };
                Some(format!("float:{:.0},{:.0}", x.clamp(-1e5, 1e5), y.clamp(-1e5, 1e5)))
            } else {
                None
            };
            let index = p.get("index").and_then(Value::as_u64).map(|i| i as usize);
            let mut found = false;
            for e in files.iter_mut().filter(|e| only.is_none_or(|o| same_path(o, &e.path))) {
                let Ok(pkg) = package(&e.path) else { continue };
                for t in pkg.toolbars.iter().filter(|t| name == "*" || t.name.eq_ignore_ascii_case(name)) {
                    found = true;
                    if op == "place" {
                        match (&float, side) {
                            (Some(f), _) => {
                                e.placement.insert(t.name.clone(), f.clone());
                            }
                            (None, "palette") => {
                                e.placement.remove(&t.name);
                            }
                            (None, s) => {
                                e.placement.insert(t.name.clone(), s.to_string());
                                reorder(e, &pkg, &t.name, s, index);
                            }
                        }
                        if !e.shown.contains(&t.name) {
                            e.shown.push(t.name.clone());
                        }
                        continue;
                    }
                    e.shown.retain(|n| n != &t.name);
                    if op == "show" {
                        e.shown.push(t.name.clone());
                    }
                }
            }
            if !found {
                return Err(bad("cuitoolbar", format!("no loaded package has a toolbar named \"{name}\"")));
            }
            save_files(files.clone());
        }
        other => return Err(bad("cuitoolbar", format!("unknown op \"{other}\""))),
    }
    let out: Vec<Value> = files
        .iter()
        .filter(|e| only.is_none_or(|o| same_path(o, &e.path)))
        .map(|e| match package(&e.path) {
            Ok(pkg) => describe(e, &pkg),
            Err(why) => json!({ "path": e.path, "error": why }),
        })
        .collect();
    Ok(json!({ "files": out }))
}

/// Put `name` at `index` among the toolbars docked on `side` (last when `None` or past the end).
fn reorder(e: &mut CuiEntry, pkg: &CuiPackage, name: &str, side: &str, index: Option<usize>) {
    let mut all: Vec<(usize, String)> = pkg.toolbars.iter().enumerate().map(|(i, t)| (i, t.name.clone())).collect();
    all.sort_by_key(|(i, n)| e.rank(n, *i));
    let mut order: Vec<String> = all.into_iter().map(|(_, n)| n).filter(|n| n != name).collect();
    let same: Vec<String> = order.iter().filter(|n| e.shown.contains(n) && e.place(n) == side).cloned().collect();
    let at = match index.and_then(|i| same.get(i)) {
        Some(before) => order.iter().position(|n| n == before).unwrap_or(order.len()),
        None => same.last().and_then(|l| order.iter().position(|n| n == l)).map_or(order.len(), |i| i + 1),
    };
    order.insert(at.min(order.len()), name.to_string());
    e.order = order;
}

/// Typed CUILOAD: "Enter name of toolbar package to load:".
struct LoadM;

impl Interactive for LoadM {
    fn name(&self) -> &'static str {
        "CUILOAD"
    }
    fn prompt(&self, _s: &Session) -> Prompt {
        Prompt::new("Enter name of toolbar package (.cuix) to load", Accept::TEXT)
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        let Input::Text(t) = i else { return Ok(Step::Cancel) };
        match run_load(s, &json!({ "path": t })) {
            Ok(v) => {
                let n = v["toolbars"].as_array().map_or(0, Vec::len);
                s.echo(format!("Loaded {n} toolbars from {}.", t.trim().trim_matches('"')));
            }
            Err(e) => s.echo(e.to_string()),
        }
        Ok(Step::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cuix::Toolbar;

    fn bar(name: &str, alias: &str, items: Vec<ToolbarItem>) -> Toolbar {
        Toolbar { name: name.into(), aliases: vec![alias.into()], items }
    }

    #[test]
    fn toolbars_a_flyout_opens_are_not_shown_on_their_own() {
        let fly = ToolbarItem::Flyout { name: "More".into(), target: "TB_SUB".into(), small_image: None, large_image: None };
        let p = CuiPackage { group: "G".into(), toolbars: vec![bar("Main", "TB_MAIN", vec![fly]), bar("Sub", "TB_SUB", vec![])], ..CuiPackage::default() };
        assert_eq!(top_level(&p), vec!["Main".to_string()]);
    }

    #[test]
    fn a_toolbar_with_no_or_an_unknown_side_sits_in_the_palette() {
        let mut e = CuiEntry::default();
        assert_eq!(e.place("A"), "palette");
        e.placement.insert("A".into(), "top".into());
        e.placement.insert("B".into(), "ceiling".into());
        assert_eq!(e.place("A"), "top");
        assert_eq!(e.place("B"), "palette");
        e.placement.insert("C".into(), "float:120,80".into());
        assert_eq!(e.place("C"), "float");
        e.placement.insert("D".into(), "float:abc".into());
        assert_eq!(e.place("D"), "palette");
    }

    #[test]
    fn a_toolbar_dropped_between_two_docked_ones_goes_between_them() {
        let p = CuiPackage { group: "G".into(), toolbars: vec![bar("A", "a", vec![]), bar("B", "b", vec![]), bar("C", "c", vec![])], ..CuiPackage::default() };
        let mut e = CuiEntry { shown: vec!["A".into(), "B".into(), "C".into()], ..CuiEntry::default() };
        for n in ["A", "B"] {
            e.placement.insert(n.into(), "top".into());
            reorder(&mut e, &p, n, "top", None);
        }
        e.placement.insert("C".into(), "top".into());
        reorder(&mut e, &p, "C", "top", Some(1));
        let pos = |n: &str| e.order.iter().position(|x| x == n).unwrap();
        assert!(pos("A") < pos("C") && pos("C") < pos("B"));
    }
}
