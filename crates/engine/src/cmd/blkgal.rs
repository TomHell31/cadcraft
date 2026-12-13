//! KV fork: BLKGAL lists one group of a block gallery catalogue (`arx_lib.json`): named groups of
//! drawings, each drawing placed as a block named after it.
//!
//! The catalogue is JSON: `{ "basePath": ..., "groups": [ { "name", "code", "folder"?, "items": [
//! "NAME" | { "name", "desc" } ] } ] }`. Drawings are looked up by file name (without `.dwg`)
//! anywhere under the catalogue's own folder, so a copied catalogue uses the drawings copied with
//! it; `basePath` is ignored on purpose. A group's `folder`, when set, is searched first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde_json::{Value, json};

use super::{CommandSpec, always, bad, str_param};
use crate::{Result, Session};

const MAX_CATALOGUE_BYTES: usize = 16 << 20;
/// Most files looked at while indexing a catalogue's folder.
const MAX_WALK: usize = 200_000;
const MAX_DEPTH: usize = 12;

/// One drawing of a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryItem {
    /// The block name (the file name without `.dwg`).
    pub name: String,
    pub description: String,
    /// The drawing found for it, or `None` when no file has that name.
    pub path: Option<String>,
}

/// One group of a catalogue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryGroup {
    pub name: String,
    pub code: String,
    pub items: Vec<GalleryItem>,
}

/// A read catalogue.
#[derive(Clone, Debug)]
pub struct Gallery {
    pub file: String,
    pub groups: Vec<GalleryGroup>,
}

impl Gallery {
    /// The group whose code or name is `key`, case-insensitively.
    pub fn group(&self, key: &str) -> Option<&GalleryGroup> {
        let k = key.trim().to_lowercase();
        self.groups.iter().find(|g| g.code.to_lowercase() == k).or_else(|| self.groups.iter().find(|g| g.name.to_lowercase() == k))
    }
}

struct Cached {
    file: String,
    stamp: Option<SystemTime>,
    gallery: Arc<Gallery>,
}

static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("blkgal", "Block Gallery", run)
            .params("{file: a gallery catalogue (arx_lib.json), base? (folder a relative file is in), group?: a group code or name} → {file, groups: [{name, code, count}]} or, with group, {file, group, name, items: [{name, description, found}]}")
            .enabled(always)
            .noundo(),
    ]
}

/// Resolve `file` against `base` when it is relative.
pub fn resolve(file: &str, base: Option<&str>) -> String {
    let f = file.trim().trim_matches('"');
    let p = Path::new(f);
    match base {
        Some(b) if !p.is_absolute() && !f.starts_with(['/', '\\']) && f.as_bytes().get(1) != Some(&b':') && !b.trim().is_empty() => Path::new(b.trim()).join(f).to_string_lossy().into_owned(),
        _ => f.to_string(),
    }
}

/// The catalogue at `file`, read again only when it changed.
pub fn gallery(file: &str) -> std::result::Result<Arc<Gallery>, String> {
    let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
    if let Ok(cache) = CACHE.lock()
        && let Some(c) = cache.iter().find(|c| c.file == file && c.stamp == stamp)
    {
        return Ok(c.gallery.clone());
    }
    let g = Arc::new(read(file)?);
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|c| c.file != file);
        cache.push(Cached { file: file.to_string(), stamp, gallery: g.clone() });
    }
    Ok(g)
}

fn read(file: &str) -> std::result::Result<Gallery, String> {
    let len = std::fs::metadata(file).map_err(|e| format!("{file}: {e}"))?.len();
    if len > MAX_CATALOGUE_BYTES as u64 {
        return Err(format!("{file}: the catalogue is too large"));
    }
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{file}: not a gallery catalogue ({e})"))?;
    let root = Path::new(file).parent().map(Path::to_path_buf).unwrap_or_default();
    let index = index_drawings(&root);
    let groups = v
        .get("groups")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{file}: not a gallery catalogue (it has no groups)"))?
        .iter()
        .map(|g| {
            let s = |k: &str| g.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            let folder = g.get("folder").and_then(Value::as_str).filter(|f| !f.trim().is_empty()).map(|f| root.join(f));
            let items = g
                .get("items")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|it| match it {
                            Value::String(n) => Some((n.clone(), String::new())),
                            Value::Object(o) => o.get("name").and_then(Value::as_str).map(|n| (n.to_string(), o.get("desc").and_then(Value::as_str).unwrap_or_default().to_string())),
                            _ => None,
                        })
                        .filter(|(n, _)| !n.trim().is_empty())
                        .map(|(name, description)| {
                            let in_folder = folder.as_ref().map(|f| f.join(format!("{name}.dwg"))).filter(|p| p.is_file());
                            let path = in_folder.or_else(|| index.get(&name.to_lowercase()).cloned()).map(|p| p.to_string_lossy().into_owned());
                            GalleryItem { name, description, path }
                        })
                        .collect()
                })
                .unwrap_or_default();
            GalleryGroup { name: s("name"), code: s("code"), items }
        })
        .collect();
    Ok(Gallery { file: file.to_string(), groups })
}

/// Every `.dwg` under `root` by lower-case file stem; of two with one name, the shallower wins.
fn index_drawings(root: &Path) -> HashMap<String, PathBuf> {
    let mut out: HashMap<String, (usize, PathBuf)> = HashMap::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_WALK {
                return out.into_iter().map(|(k, (_, p))| (k, p)).collect();
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((p, depth + 1));
                }
            } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("dwg"))
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                let key = stem.to_lowercase();
                match out.get(&key) {
                    Some((d, _)) if *d <= depth => {}
                    _ => {
                        out.insert(key, (depth, p));
                    }
                }
            }
        }
    }
    out.into_iter().map(|(k, (_, p))| (k, p)).collect()
}

/// BLKGAL: a catalogue's groups, or one group's drawings.
fn run(_s: &mut Session, p: &Value) -> Result<Value> {
    let file = str_param(p, "file").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad("blkgal", "`file` is required"))?;
    let file = resolve(file, str_param(p, "base"));
    let g = gallery(&file).map_err(|e| bad("blkgal", e))?;
    match str_param(p, "group").filter(|s| !s.trim().is_empty()) {
        None => Ok(json!({
            "file": file,
            "groups": g.groups.iter().map(|gr| json!({ "name": gr.name, "code": gr.code, "count": gr.items.len() })).collect::<Vec<_>>(),
        })),
        Some(key) => {
            let gr = g.group(key).ok_or_else(|| bad("blkgal", format!("{file} has no group \"{key}\"")))?;
            Ok(json!({
                "file": file,
                "group": gr.code,
                "name": gr.name,
                "items": gr.items.iter().map(|i| json!({ "name": i.name, "description": i.description, "found": i.path.is_some() })).collect::<Vec<_>>(),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_found_under_the_catalogues_own_folder_not_its_base_path() {
        let dir = std::env::temp_dir().join(format!("kv-blkgal-{}", std::process::id()));
        let sub = dir.join("deep").join("er");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("ARROW_1.DWG"), b"x").unwrap();
        let cat = dir.join("arx_lib.json");
        std::fs::write(&cat, "\u{feff}{\"basePath\":\"Z:\\\\nowhere\",\"groups\":[{\"name\":\"Βελάκια\",\"code\":\"ΒΕΛΑΚΙΑ\",\"items\":[{\"name\":\"arrow_1\",\"desc\":\"Βελάκι\"},\"MISSING\"]}]}").unwrap();
        let g = gallery(&cat.to_string_lossy()).unwrap();
        let gr = g.group("βελακια").unwrap();
        assert!(gr.items[0].path.as_deref().is_some_and(|p| p.ends_with("ARROW_1.DWG")));
        assert_eq!(gr.items[0].description, "Βελάκι");
        assert!(gr.items[1].path.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_relative_catalogue_is_read_beside_the_base() {
        assert!(resolve("arx_lib.json", Some("C:\\KV")).ends_with("arx_lib.json"));
        assert!(resolve("arx_lib.json", Some("C:\\KV")).starts_with("C:\\KV"));
        assert_eq!(resolve("C:\\X\\a.json", Some("C:\\KV")), "C:\\X\\a.json");
    }
}
