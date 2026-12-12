//! Customization packages (`.cuix`): the toolbars a user built in another CAD program, read as
//! data so CADCraft can show them as clickable tool rows.
//!
//! A package is a zip archive (Open Packaging Conventions) of XML parts plus button images.
//! Only two parts matter for toolbars: `ToolbarRoot.cui` lists each toolbar's items in order,
//! and `MenuGroup.cui` holds the macros those items point at by id (name, command string,
//! small and large image names). [`read`] joins the two, so each [`ToolbarItem::Button`]
//! carries its own command text and image bytes come from [`CuiPackage::image`].
//!
//! The reader is defensive: sizes, entry counts and nesting are capped, unknown elements are
//! skipped, and a button whose macro is missing is kept with no command rather than refused.

use std::collections::{BTreeMap, HashMap};

/// Most entries read from one archive.
const MAX_ENTRIES: usize = 20_000;
/// Largest single decompressed entry.
const MAX_ENTRY_BYTES: usize = 32 << 20;
/// Most bytes decompressed from one archive in total.
const MAX_TOTAL_BYTES: usize = 128 << 20;
/// Deepest XML nesting accepted.
const MAX_DEPTH: usize = 64;

/// Why a package could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CuixError {
    #[error("not a customization package: {0}")]
    NotPackage(String),
    #[error("damaged customization package: {0}")]
    Damaged(String),
}

pub type Result<T> = std::result::Result<T, CuixError>;

/// One toolbar of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toolbar {
    /// The display name.
    pub name: String,
    /// Other names flyouts use to point at this toolbar.
    pub aliases: Vec<String>,
    /// Items in display order.
    pub items: Vec<ToolbarItem>,
}

/// One item of a toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolbarItem {
    Separator,
    Button {
        /// The tooltip name.
        name: String,
        /// The macro's command string (`^C^C_LINE`); `None` when the macro is missing.
        command: Option<String>,
        /// Image names as the package spells them; look them up with [`CuiPackage::image`].
        small_image: Option<String>,
        large_image: Option<String>,
    },
    /// A button that opens another toolbar of the package.
    Flyout {
        name: String,
        /// The alias (or name) of the toolbar it opens; resolve with [`CuiPackage::toolbar`].
        target: String,
        small_image: Option<String>,
        large_image: Option<String>,
    },
}

/// A read package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CuiPackage {
    /// The menu group name (`<MenuGroup Name=...>`).
    pub group: String,
    pub toolbars: Vec<Toolbar>,
    /// Image bytes by lower-case file name (PNG or BMP data, whatever the extension says).
    pub(crate) images: BTreeMap<String, Vec<u8>>,
}

impl CuiPackage {
    /// The bytes of an image, matched case-insensitively.
    pub fn image(&self, name: &str) -> Option<&[u8]> {
        self.images.get(&name.to_lowercase()).map(Vec::as_slice)
    }

    /// The toolbar a flyout target names: by alias first, then by display name, case-insensitively.
    pub fn toolbar(&self, target: &str) -> Option<&Toolbar> {
        let t = target.to_lowercase();
        self.toolbars
            .iter()
            .find(|tb| tb.aliases.iter().any(|a| a.to_lowercase() == t))
            .or_else(|| self.toolbars.iter().find(|tb| tb.name.to_lowercase() == t))
    }

    /// How many images the package holds.
    pub fn image_count(&self) -> usize {
        self.images.len()
    }
}

/// Read a `.cuix` package from its bytes.
pub fn read(bytes: &[u8]) -> Result<CuiPackage> {
    let entries = unzip(bytes)?;
    let part = |name: &str| entries.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, b)| b.as_slice());
    let menu_group = part("MenuGroup.cui").ok_or_else(|| CuixError::NotPackage("it has no MenuGroup.cui part".into()))?;
    let menu_group = parse_xml(menu_group)?;
    let toolbar_root = match part("ToolbarRoot.cui") {
        Some(b) => Some(parse_xml(b)?),
        None => None,
    };

    let mut macros: HashMap<String, Macro> = HashMap::new();
    for mm in menu_group.descendants("MenuMacro") {
        let Some(uid) = mm.attr("UID") else { continue };
        let Some(m) = mm.child("Macro") else { continue };
        macros.insert(
            uid.to_string(),
            Macro {
                command: m.child("Command").map(|c| c.text.clone()),
                small: image_name(m.child("SmallImage")),
                large: image_name(m.child("LargeImage")),
            },
        );
    }

    let mut toolbars = Vec::new();
    if let Some(root) = &toolbar_root {
        for tb in root.children.iter().filter(|c| c.name == "Toolbar") {
            let mut items = Vec::new();
            for it in &tb.children {
                match it.name.as_str() {
                    "ToolbarButton" if it.attr("IsSeparator").is_some_and(|v| v.eq_ignore_ascii_case("true")) => items.push(ToolbarItem::Separator),
                    "ToolbarButton" => {
                        let m = it.child("MenuItem").and_then(|mi| mi.child("MacroRef")).and_then(|r| r.attr("MenuMacroID")).and_then(|id| macros.get(id));
                        items.push(ToolbarItem::Button {
                            name: it.child("Name").map(|n| n.text.clone()).unwrap_or_default(),
                            command: m.and_then(|m| m.command.clone()),
                            small_image: image_name(it.child("SmallImage")).or_else(|| m.and_then(|m| m.small.clone())),
                            large_image: image_name(it.child("LargeImage")).or_else(|| m.and_then(|m| m.large.clone())),
                        });
                    }
                    "ToolbarFlyout" => {
                        let Some(target) = it.attr("pTargetAlias").filter(|t| !t.is_empty()) else { continue };
                        items.push(ToolbarItem::Flyout {
                            name: it.child("FlyoutName").or_else(|| it.child("Name")).map(|n| n.text.clone()).unwrap_or_default(),
                            target: target.to_string(),
                            small_image: image_name(it.child("SmallImage")),
                            large_image: image_name(it.child("LargeImage")),
                        });
                    }
                    _ => {}
                }
            }
            let aliases: Vec<String> = tb.children.iter().filter(|c| c.name == "Alias").map(|c| c.text.clone()).filter(|a| !a.is_empty()).collect();
            let name = tb.child("Name").map(|n| n.text.clone()).filter(|n| !n.is_empty()).or_else(|| aliases.first().cloned()).unwrap_or_default();
            toolbars.push(Toolbar { name, aliases, items });
        }
    }

    let images = entries
        .into_iter()
        .filter(|(n, b)| !n.contains('/') && is_image(n, b))
        .map(|(n, b)| (n.to_lowercase(), b))
        .collect();
    Ok(CuiPackage { group: menu_group.attr("Name").unwrap_or_default().to_string(), toolbars, images })
}

struct Macro {
    command: Option<String>,
    small: Option<String>,
    large: Option<String>,
}

fn image_name(el: Option<&El>) -> Option<String> {
    el.and_then(|e| e.attr("Name")).map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

fn is_image(name: &str, bytes: &[u8]) -> bool {
    let lower = name.to_lowercase();
    (lower.ends_with(".bmp") || lower.ends_with(".png") || lower.ends_with(".ico")) && !bytes.is_empty()
}

// ---- zip ----

fn le16(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
}

fn le32(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

/// Every file entry of a zip archive, names percent-decoded (OPC part names).
fn unzip(b: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    if b.get(..4) != Some(b"PK\x03\x04".as_slice()) {
        return Err(CuixError::NotPackage("it is not a zip archive".into()));
    }
    let damaged = |what: &str| CuixError::Damaged(what.to_string());
    // End of central directory: the last `PK\5\6` within the final 64 KiB + 22 bytes.
    let floor = b.len().saturating_sub(22 + 0xFFFF);
    let eocd = (floor..b.len().saturating_sub(21)).rev().find(|&i| b.get(i..i + 4) == Some(b"PK\x05\x06".as_slice())).ok_or_else(|| damaged("the zip directory is missing"))?;
    let count = le16(b, eocd + 10).ok_or_else(|| damaged("the zip directory is cut short"))?;
    let mut at = le32(b, eocd + 16).ok_or_else(|| damaged("the zip directory is cut short"))?;
    if count > MAX_ENTRIES {
        return Err(damaged("the archive has too many entries"));
    }
    let mut out = Vec::with_capacity(count);
    let mut total = 0usize;
    for _ in 0..count {
        if b.get(at..at + 4) != Some(b"PK\x01\x02".as_slice()) {
            return Err(damaged("a zip directory entry is damaged"));
        }
        let field = |off: usize| le16(b, at + off).ok_or_else(|| damaged("a zip directory entry is cut short"));
        let field32 = |off: usize| le32(b, at + off).ok_or_else(|| damaged("a zip directory entry is cut short"));
        let flags = field(8)?;
        let method = field(10)?;
        let csize = field32(20)?;
        let usize_ = field32(24)?;
        let (nlen, xlen, clen) = (field(28)?, field(30)?, field(32)?);
        let local = field32(42)?;
        let raw_name = b.get(at + 46..at + 46 + nlen).ok_or_else(|| damaged("a zip entry name is cut short"))?;
        at += 46 + nlen + xlen + clen;
        let name = String::from_utf8_lossy(raw_name);
        if name.ends_with('/') {
            continue;
        }
        if flags & 1 != 0 {
            return Err(damaged("the archive is encrypted"));
        }
        if usize_ > MAX_ENTRY_BYTES || total + usize_ > MAX_TOTAL_BYTES {
            return Err(damaged("an entry is too large"));
        }
        if b.get(local..local + 4) != Some(b"PK\x03\x04".as_slice()) {
            return Err(damaged("a zip entry header is damaged"));
        }
        let lnlen = le16(b, local + 26).ok_or_else(|| damaged("a zip entry header is cut short"))?;
        let lxlen = le16(b, local + 28).ok_or_else(|| damaged("a zip entry header is cut short"))?;
        let start = local + 30 + lnlen + lxlen;
        let data = b.get(start..start.saturating_add(csize)).ok_or_else(|| damaged("a zip entry's data is cut short"))?;
        let bytes = match method {
            0 => data.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, MAX_ENTRY_BYTES).map_err(|_| damaged("a compressed entry is damaged"))?,
            _ => continue,
        };
        total += bytes.len();
        out.push((percent_decode(&name), bytes));
    }
    Ok(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(hex) = b.get(i + 1..i + 3)
            && let Ok(h) = std::str::from_utf8(hex)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---- xml ----

/// A minimal element tree: names without prefixes, attributes, child elements and joined text.
#[derive(Debug, Default)]
struct El {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<El>,
    text: String,
}

impl El {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&El> {
        self.children.iter().find(|c| c.name == name)
    }

    fn descendants<'a>(&'a self, name: &'a str) -> Vec<&'a El> {
        let mut out = Vec::new();
        let mut stack: Vec<&El> = vec![self];
        while let Some(e) = stack.pop() {
            if e.name == name {
                out.push(e);
            }
            stack.extend(e.children.iter().rev());
        }
        out
    }
}

fn parse_xml(bytes: &[u8]) -> Result<El> {
    use quick_xml::events::{BytesStart, Event};
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = quick_xml::Reader::from_str(text);
    let damaged = |e: &dyn std::fmt::Display| CuixError::Damaged(format!("bad XML: {e}"));
    let element = |s: &BytesStart| -> El {
        let full = s.name();
        let full: &str = full.as_ref();
        let name = full.rsplit(':').next().unwrap_or(full).to_string();
        let attrs = s
            .attributes()
            .flatten()
            .map(|a| {
                let k: &str = a.key.as_ref();
                let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map(|v| v.into_owned()).unwrap_or_else(|_| a.value.clone().into_owned());
                (k.rsplit(':').next().unwrap_or(k).to_string(), v)
            })
            .collect();
        El { name, attrs, ..El::default() }
    };
    let mut stack: Vec<El> = vec![El::default()];
    loop {
        match reader.read_event().map_err(|e| damaged(&e))? {
            Event::Start(s) => {
                if stack.len() > MAX_DEPTH {
                    return Err(CuixError::Damaged("XML nesting is too deep".into()));
                }
                stack.push(element(&s));
            }
            Event::Empty(s) => {
                let el = element(&s);
                if let Some(top) = stack.last_mut() {
                    top.children.push(el);
                }
            }
            Event::End(_) => {
                if stack.len() > 1
                    && let Some(mut done) = stack.pop()
                {
                    done.text = done.text.trim().to_string();
                    if let Some(top) = stack.last_mut() {
                        top.children.push(done);
                    }
                }
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml_content(quick_xml::XmlVersion::Implicit1_0));
                }
            }
            Event::CData(c) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(c.as_ref());
                }
            }
            Event::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    if let Ok(Some(ch)) = r.resolve_char_ref() {
                        top.text.push(ch);
                    } else if let Some(s) = quick_xml::escape::resolve_predefined_entity(r.as_ref()) {
                        top.text.push_str(s);
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut root = stack.into_iter().next().unwrap_or_default();
    root.children.pop().ok_or_else(|| CuixError::Damaged("the XML part is empty".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored (uncompressed) zip of the given entries, enough for tests.
    pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for (name, data) in entries {
            let off = out.len() as u32;
            let crc = 0u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            dir.extend_from_slice(b"PK\x01\x02");
            dir.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dir.extend_from_slice(&crc.to_le_bytes());
            dir.extend_from_slice(&(data.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(data.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 12]);
            dir.extend_from_slice(&off.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_at.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    const GROUP: &str = r#"<?xml version="1.0"?><MenuGroup Name="DEMO"><MacroGroup Name="M">
<MenuMacro UID="M1"><Macro type="Any"><Name>Wall</Name><Command>^C^C(load "walls") _WALL;</Command><SmallImage Name="wall16.png" /><LargeImage Name="" /></Macro></MenuMacro>
<MenuMacro UID="M2"><Macro type="Any"><Name>Note</Name><Command>^C^C_TEXT &amp; more</Command><SmallImage Name="NOTE.PNG" /></Macro></MenuMacro>
</MacroGroup></MenuGroup>"#;

    const BARS: &str = r#"<?xml version="1.0"?><ToolbarRoot>
<Toolbar UID="T1"><Alias>TB_MAIN</Alias><Name>Main tools</Name>
  <ToolbarButton IsSeparator="false"><Name>Draw a wall</Name><MenuItem><MacroRef MenuMacroID="M1" /></MenuItem></ToolbarButton>
  <ToolbarButton IsSeparator="true" />
  <ToolbarFlyout pTargetAlias="TB_MORE"><FlyoutName>More</FlyoutName><SmallImage Name="more.png" /></ToolbarFlyout>
  <ToolbarButton IsSeparator="false"><Name>Lost</Name><MenuItem><MacroRef MenuMacroID="GONE" /></MenuItem></ToolbarButton>
</Toolbar>
<Toolbar UID="T2"><Alias>TB_MORE</Alias><Name>Μεγάλα</Name>
  <ToolbarButton IsSeparator="false"><Name>Note</Name><MenuItem><MacroRef MenuMacroID="M2" /></MenuItem></ToolbarButton>
</Toolbar></ToolbarRoot>"#;

    fn demo() -> Vec<u8> {
        zip(&[
            ("MenuGroup.cui", GROUP.as_bytes()),
            ("ToolbarRoot.cui", BARS.as_bytes()),
            ("wall16.png", b"\x89PNGwall"),
            ("note.png", b"\x89PNGnote"),
            ("%CE%BC.png", b"\x89PNGmu"),
        ])
    }

    #[test]
    fn buttons_carry_their_macro_command_and_image() {
        let p = read(&demo()).unwrap();
        assert_eq!(p.group, "DEMO");
        let main = &p.toolbars[0];
        let ToolbarItem::Button { command, small_image, .. } = &main.items[0] else { panic!("{:?}", main.items[0]) };
        assert!(command.as_deref().is_some_and(|c| c.contains("_WALL")));
        assert!(p.image(small_image.as_deref().unwrap()).is_some());
        assert_eq!(main.items[1], ToolbarItem::Separator);
    }

    #[test]
    fn a_flyout_resolves_to_the_toolbar_with_that_alias() {
        let p = read(&demo()).unwrap();
        let ToolbarItem::Flyout { target, .. } = &p.toolbars[0].items[2] else { panic!() };
        assert_eq!(p.toolbar(target).map(|t| t.name.as_str()), Some("Μεγάλα"));
    }

    #[test]
    fn a_missing_macro_keeps_the_button_without_a_command() {
        let p = read(&demo()).unwrap();
        assert!(matches!(&p.toolbars[0].items[3], ToolbarItem::Button { command: None, .. }));
    }

    #[test]
    fn entities_and_case_and_percent_names_are_decoded() {
        let p = read(&demo()).unwrap();
        let ToolbarItem::Button { command, small_image, .. } = &p.toolbars[1].items[0] else { panic!() };
        assert!(command.as_deref().is_some_and(|c| c.contains("& more")));
        assert!(p.image(small_image.as_deref().unwrap()).is_some(), "NOTE.PNG matches note.png");
        assert!(p.image("μ.png").is_some());
    }

    #[test]
    fn hostile_input_is_refused_not_panicked() {
        assert!(read(b"").is_err());
        assert!(read(b"PK\x03\x04garbage").is_err());
        let good = demo();
        for cut in [10, good.len() / 2, good.len() - 5] {
            let _ = read(&good[..cut]);
        }
        let mut flipped = good.clone();
        for i in (0..flipped.len()).step_by(7) {
            flipped[i] ^= 0x5a;
            let _ = read(&flipped);
        }
        assert!(matches!(read(&zip(&[("x.txt", b"x")])), Err(CuixError::NotPackage(_))));
    }
}
