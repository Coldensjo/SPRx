// items.otb reader/writer (TFS / OTServ binary item table), kept lossless:
// the node tree is stored as-is (type byte, raw data, children, trailing
// bytes), item attributes keep their order and original payloads, and only
// the attributes the user edits are re-encoded. An unedited file writes back
// byte-for-byte.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

const NODE_START: u8 = 0xFE;
const NODE_END: u8 = 0xFF;
const ESCAPE: u8 = 0xFD;

const ROOT_ATTR_VERSION: u8 = 0x01;
pub const ATTR_SERVER_ID: u8 = 0x10;
pub const ATTR_CLIENT_ID: u8 = 0x11;

#[derive(Debug, Clone)]
pub struct OtbNode {
    pub kind: u8,
    pub data: Vec<u8>,
    pub children: Vec<OtbNode>,
}

/// One raw item attribute: id byte + payload (length prefix is implicit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtbAttr {
    pub attr: u8,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct OtbItem {
    pub group: u8,
    pub flags: u32,
    pub attrs: Vec<OtbAttr>,
    /// Bytes after the last well-formed attribute (normally empty).
    pub tail: Vec<u8>,
    /// Nested nodes (never seen in practice, preserved anyway).
    pub children: Vec<OtbNode>,
    pub server_id: u16,
    pub client_id: u16,
}

pub struct OtbFile {
    /// The 4 bytes before the root node (always 0 in known files).
    pub header: Vec<u8>,
    pub root_kind: u8,
    pub root_data: Vec<u8>,
    pub items: Vec<OtbItem>,
    /// Anything after the root node's end marker.
    pub trailing: Vec<u8>,
    pub major_version: u32,
    pub minor_version: u32,
    pub build_number: u32,
    pub dirty: bool,
}

// ---------- Typed view for the editor ----------

/// Payload shape of a known attribute id. Unknown ids (and known ones whose
/// payload has an unexpected length) are exposed as `bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OtbAttrKind {
    U8,
    U16,
    Str,
    /// u16 level + u16 color.
    Light,
    Bytes,
}

fn known_kind(attr: u8) -> OtbAttrKind {
    match attr {
        0x10 | 0x11 | 0x14 | 0x16 | 0x1E | 0x21 | 0x22 | 0x23 | 0x2D => OtbAttrKind::U16,
        0x12 | 0x13 => OtbAttrKind::Str,
        0x15 | 0x2B | 0x2E => OtbAttrKind::U8,
        0x2A => OtbAttrKind::Light,
        _ => OtbAttrKind::Bytes,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtbAttrView {
    pub attr: u8,
    pub kind: OtbAttrKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<[u16; 2]>,
    /// Original payload bytes (reused on write while the typed value matches).
    #[serde(default)]
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OtbItemView {
    pub index: usize,
    pub server_id: u16,
    pub client_id: u16,
    pub group: u8,
    pub flags: u32,
    pub attrs: Vec<OtbAttrView>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtbItemEdit {
    pub group: u8,
    pub flags: u32,
    pub attrs: Vec<OtbAttrView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OtbInfo {
    pub path: String,
    pub item_count: usize,
    pub major_version: u32,
    pub minor_version: u32,
    pub build_number: u32,
}

fn decode_attr(a: &OtbAttr) -> OtbAttrView {
    let mut v = OtbAttrView {
        attr: a.attr,
        kind: OtbAttrKind::Bytes,
        num: None,
        text: None,
        pair: None,
        raw: a.data.clone(),
    };
    let d = &a.data;
    match known_kind(a.attr) {
        OtbAttrKind::U8 if d.len() == 1 => {
            v.kind = OtbAttrKind::U8;
            v.num = Some(d[0] as u32);
        }
        OtbAttrKind::U16 if d.len() == 2 => {
            v.kind = OtbAttrKind::U16;
            v.num = Some(u16::from_le_bytes([d[0], d[1]]) as u32);
        }
        OtbAttrKind::Str => {
            v.kind = OtbAttrKind::Str;
            v.text = Some(String::from_utf8_lossy(d).into_owned());
        }
        OtbAttrKind::Light if d.len() == 4 => {
            v.kind = OtbAttrKind::Light;
            v.pair = Some([
                u16::from_le_bytes([d[0], d[1]]),
                u16::from_le_bytes([d[2], d[3]]),
            ]);
        }
        _ => {}
    }
    v
}

fn encode_attr_typed(v: &OtbAttrView) -> Result<Vec<u8>, String> {
    Ok(match v.kind {
        OtbAttrKind::U8 => {
            let n = v.num.ok_or("attribute needs a value")?;
            if n > 0xFF {
                return Err(format!("attribute 0x{:02X}: {} does not fit a byte", v.attr, n));
            }
            vec![n as u8]
        }
        OtbAttrKind::U16 => {
            let n = v.num.ok_or("attribute needs a value")?;
            if n > 0xFFFF {
                return Err(format!("attribute 0x{:02X}: {} does not fit 16 bits", v.attr, n));
            }
            (n as u16).to_le_bytes().to_vec()
        }
        OtbAttrKind::Str => v.text.clone().unwrap_or_default().into_bytes(),
        OtbAttrKind::Light => {
            let [a, b] = v.pair.ok_or("light needs level and color")?;
            let mut out = a.to_le_bytes().to_vec();
            out.extend_from_slice(&b.to_le_bytes());
            out
        }
        OtbAttrKind::Bytes => v.raw.clone(),
    })
}

/// Original bytes when the typed value is unchanged, else a fresh encoding.
fn encode_attr(v: &OtbAttrView) -> Result<OtbAttr, String> {
    let candidate = OtbAttr {
        attr: v.attr,
        data: v.raw.clone(),
    };
    if v.kind == OtbAttrKind::Bytes {
        return Ok(candidate);
    }
    let decoded = decode_attr(&candidate);
    let same = decoded.kind == v.kind
        && decoded.num == v.num
        && decoded.text == v.text
        && decoded.pair == v.pair;
    let data = if same { v.raw.clone() } else { encode_attr_typed(v)? };
    if data.len() > 0xFFFF {
        return Err(format!("attribute 0x{:02X} payload too long", v.attr));
    }
    Ok(OtbAttr { attr: v.attr, data })
}

// ---------- Parsing ----------

fn parse_node(b: &[u8], pos: &mut usize) -> Result<OtbNode, String> {
    if *pos >= b.len() || b[*pos] != NODE_START {
        return Err(format!("Expected node start at offset {}", *pos));
    }
    *pos += 1;
    let kind = *b
        .get(*pos)
        .ok_or("Unexpected end of OTB after node start")?;
    *pos += 1;

    let mut data = Vec::new();
    let mut children = Vec::new();
    loop {
        let c = *b.get(*pos).ok_or("Unexpected end of OTB inside node")?;
        match c {
            ESCAPE => {
                *pos += 1;
                data.push(*b.get(*pos).ok_or("Unexpected end of OTB after escape")?);
                *pos += 1;
            }
            NODE_START => children.push(parse_node(b, pos)?),
            NODE_END => {
                *pos += 1;
                break;
            }
            other => {
                data.push(other);
                *pos += 1;
            }
        }
    }
    Ok(OtbNode {
        kind,
        data,
        children,
    })
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*d.get(o)?, *d.get(o + 1)?]))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *d.get(o)?,
        *d.get(o + 1)?,
        *d.get(o + 2)?,
        *d.get(o + 3)?,
    ]))
}

fn item_from_node(node: OtbNode) -> OtbItem {
    let d = &node.data;
    let flags = u32_at(d, 0).unwrap_or(0);
    let mut o = 4.min(d.len());
    let mut attrs = Vec::new();
    let mut tail = Vec::new();
    while o < d.len() {
        let attr = d[o];
        let Some(len) = u16_at(d, o + 1) else {
            tail = d[o..].to_vec();
            break;
        };
        let start = o + 3;
        let end = start + len as usize;
        if end > d.len() {
            tail = d[o..].to_vec();
            break;
        }
        attrs.push(OtbAttr {
            attr,
            data: d[start..end].to_vec(),
        });
        o = end;
    }
    if d.len() < 4 {
        tail = d.clone();
    }
    let mut item = OtbItem {
        group: node.kind,
        flags,
        attrs,
        tail,
        children: node.children,
        server_id: 0,
        client_id: 0,
    };
    item.refresh_ids();
    item
}

impl OtbItem {
    fn attr_u16(&self, id: u8) -> Option<u16> {
        self.attrs
            .iter()
            .find(|a| a.attr == id)
            .and_then(|a| u16_at(&a.data, 0))
    }

    fn refresh_ids(&mut self) {
        self.server_id = self.attr_u16(ATTR_SERVER_ID).unwrap_or(0);
        self.client_id = self.attr_u16(ATTR_CLIENT_ID).unwrap_or(0);
    }

    fn view(&self, index: usize) -> OtbItemView {
        OtbItemView {
            index,
            server_id: self.server_id,
            client_id: self.client_id,
            group: self.group,
            flags: self.flags,
            attrs: self.attrs.iter().map(decode_attr).collect(),
        }
    }
}

pub fn parse_otb(bytes: &[u8]) -> Result<OtbFile, String> {
    if bytes.len() < 5 {
        return Err("OTB file too small".to_string());
    }
    let mut pos = 4usize;
    let root = parse_node(bytes, &mut pos)?;
    let trailing = bytes[pos..].to_vec();

    let (mut major, mut minor, mut build) = (0, 0, 0);
    let d = &root.data;
    if d.get(4) == Some(&ROOT_ATTR_VERSION) {
        if let Some(len) = u16_at(d, 5) {
            if len >= 12 {
                major = u32_at(d, 7).unwrap_or(0);
                minor = u32_at(d, 11).unwrap_or(0);
                build = u32_at(d, 15).unwrap_or(0);
            }
        }
    }

    Ok(OtbFile {
        header: bytes[..4].to_vec(),
        root_kind: root.kind,
        root_data: root.data,
        items: root.children.into_iter().map(item_from_node).collect(),
        trailing,
        major_version: major,
        minor_version: minor,
        build_number: build,
        dirty: false,
    })
}

// ---------- Writing ----------

fn push_escaped(out: &mut Vec<u8>, b: u8) {
    if b == NODE_START || b == NODE_END || b == ESCAPE {
        out.push(ESCAPE);
    }
    out.push(b);
}

fn write_node(out: &mut Vec<u8>, node: &OtbNode) {
    out.push(NODE_START);
    out.push(node.kind);
    for &b in &node.data {
        push_escaped(out, b);
    }
    for child in &node.children {
        write_node(out, child);
    }
    out.push(NODE_END);
}

fn item_data(item: &OtbItem) -> Vec<u8> {
    let mut d = Vec::with_capacity(4 + item.attrs.len() * 8 + item.tail.len());
    d.extend_from_slice(&item.flags.to_le_bytes());
    for a in &item.attrs {
        d.push(a.attr);
        d.extend_from_slice(&(a.data.len() as u16).to_le_bytes());
        d.extend_from_slice(&a.data);
    }
    d.extend_from_slice(&item.tail);
    d
}

pub fn write_otb(file: &OtbFile) -> Vec<u8> {
    let mut out = Vec::with_capacity(file.items.len() * 48 + 256);
    out.extend_from_slice(&file.header);
    out.push(NODE_START);
    out.push(file.root_kind);
    for &b in &file.root_data {
        push_escaped(&mut out, b);
    }
    for item in &file.items {
        out.push(NODE_START);
        out.push(item.group);
        for b in item_data(item) {
            push_escaped(&mut out, b);
        }
        for child in &item.children {
            write_node(&mut out, child);
        }
        out.push(NODE_END);
    }
    out.push(NODE_END);
    out.extend_from_slice(&file.trailing);
    out
}

// ---------- Editing ----------

impl OtbFile {
    pub fn items_for_client(&self, client_id: u16) -> Vec<OtbItemView> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.client_id == client_id)
            .map(|(i, it)| it.view(i))
            .collect()
    }

    pub fn item_view(&self, index: usize) -> Result<OtbItemView, String> {
        self.items
            .get(index)
            .map(|it| it.view(index))
            .ok_or_else(|| format!("no OTB item at index {}", index))
    }

    pub fn update_item(&mut self, index: usize, edit: OtbItemEdit) -> Result<OtbItemView, String> {
        let attrs = edit
            .attrs
            .iter()
            .map(encode_attr)
            .collect::<Result<Vec<_>, _>>()?;
        let item = self
            .items
            .get_mut(index)
            .ok_or_else(|| format!("no OTB item at index {}", index))?;
        let changed = item.group != edit.group || item.flags != edit.flags || item.attrs != attrs;
        item.group = edit.group;
        item.flags = edit.flags;
        item.attrs = attrs;
        item.refresh_ids();
        if changed {
            self.dirty = true;
        }
        Ok(self.items[index].view(index))
    }

    /// Appends a new server item mapped to `client_id` with the next free
    /// server id (mirroring the neighbouring item's group/flags is left to the
    /// user).
    pub fn add_item(&mut self, client_id: u16) -> Result<OtbItemView, String> {
        let next = self
            .items
            .iter()
            .map(|it| it.server_id)
            .max()
            .unwrap_or(99)
            .checked_add(1)
            .ok_or("server ids exhausted")?;
        let mut item = OtbItem {
            group: 0,
            flags: 0,
            attrs: vec![
                OtbAttr {
                    attr: ATTR_SERVER_ID,
                    data: next.to_le_bytes().to_vec(),
                },
                OtbAttr {
                    attr: ATTR_CLIENT_ID,
                    data: client_id.to_le_bytes().to_vec(),
                },
            ],
            tail: Vec::new(),
            children: Vec::new(),
            server_id: 0,
            client_id: 0,
        };
        item.refresh_ids();
        self.items.push(item);
        self.dirty = true;
        Ok(self.items[self.items.len() - 1].view(self.items.len() - 1))
    }
}

pub struct OtbManager {
    files: HashMap<String, OtbFile>,
}

impl OtbManager {
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    pub fn open_file(&mut self, path: String) -> Result<OtbInfo, String> {
        let bytes = std::fs::read(&path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
        let file = parse_otb(&bytes)?;
        let info = OtbInfo {
            path: path.clone(),
            item_count: file.items.len(),
            major_version: file.major_version,
            minor_version: file.minor_version,
            build_number: file.build_number,
        };
        self.files.insert(path, file);
        Ok(info)
    }

    pub fn close_file(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub fn file(&self, path: &str) -> Result<&OtbFile, String> {
        self.files
            .get(path)
            .ok_or_else(|| format!("OTB file not open: {}", path))
    }

    pub fn file_mut(&mut self, path: &str) -> Result<&mut OtbFile, String> {
        self.files
            .get_mut(path)
            .ok_or_else(|| format!("OTB file not open: {}", path))
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.files.get(path).map_or(false, |f| f.dirty)
    }

    pub fn save(&mut self, path: &str) -> Result<(), String> {
        let file = self.file_mut(path)?;
        let bytes = write_otb(file);
        crate::dat::write_atomic(path, &bytes)?;
        file.dirty = false;
        Ok(())
    }
}

pub type OtbManagerState = Arc<RwLock<OtbManager>>;
