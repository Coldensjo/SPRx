// items.xml (TFS server item definitions) editor that works on the original
// bytes: every `<item>` element is located by byte span, and an edit splices a
// re-serialized element into exactly that span. Everything else — comments,
// whitespace, ordering, entries the user never touched — stays byte-identical.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum XmlChild {
    Element(XmlElement),
    Comment { text: String },
    Text { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XmlElement {
    pub name: String,
    /// Attributes in document order as (key, value) pairs.
    pub attrs: Vec<[String; 2]>,
    #[serde(default)]
    pub children: Vec<XmlChild>,
}

impl XmlElement {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|[k, _]| k.eq_ignore_ascii_case(key))
            .map(|[_, v]| v.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct XmlItem {
    /// Byte span of the element in `ItemsXml::bytes` (start of `<item`,
    /// one past `>` of `</item>` or `/>`).
    pub start: usize,
    pub end: usize,
    pub id: Option<u32>,
    pub from_id: Option<u32>,
    pub to_id: Option<u32>,
    pub element: XmlElement,
}

impl XmlItem {
    pub fn covers(&self, server_id: u32) -> bool {
        match (self.id, self.from_id, self.to_id) {
            (Some(id), _, _) if id == server_id => true,
            (_, Some(from), Some(to)) => from <= server_id && server_id <= to,
            _ => false,
        }
    }

    fn first_id(&self) -> Option<u32> {
        self.id.or(self.from_id)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XmlItemView {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_id: Option<u32>,
    pub element: XmlElement,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XmlInfo {
    pub path: String,
    pub item_count: usize,
}

pub struct ItemsXml {
    pub bytes: Vec<u8>,
    pub items: Vec<XmlItem>,
    /// Where a new item goes when the file has none: just before `</items>`.
    root_end: Option<usize>,
    pub dirty: bool,
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_attrs(e: &BytesStart) -> Vec<[String; 2]> {
    e.attributes()
        .filter_map(|a| a.ok())
        .map(|a| {
            let key = text_of(a.key.as_ref());
            let value = a
                .unescape_value()
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| text_of(&a.value));
            [key, value]
        })
        .collect()
}

/// Parses the children of an already-opened element up to its matching end tag.
fn parse_children(reader: &mut Reader<&[u8]>) -> Result<Vec<XmlChild>, String> {
    let mut children = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                let name = text_of(e.name().as_ref());
                let attrs = parse_attrs(&e);
                let inner = parse_children(reader)?;
                children.push(XmlChild::Element(XmlElement {
                    name,
                    attrs,
                    children: inner,
                }));
            }
            Event::Empty(e) => {
                children.push(XmlChild::Element(XmlElement {
                    name: text_of(e.name().as_ref()),
                    attrs: parse_attrs(&e),
                    children: Vec::new(),
                }));
            }
            Event::End(_) => return Ok(children),
            Event::Text(t) => {
                let raw = text_of(&t);
                if !raw.trim().is_empty() {
                    let text = t
                        .unescape()
                        .map(|v| v.into_owned())
                        .unwrap_or(raw);
                    children.push(XmlChild::Text { text: text.trim().to_string() });
                }
            }
            Event::CData(c) => {
                children.push(XmlChild::Text { text: text_of(&c) });
            }
            Event::Comment(c) => children.push(XmlChild::Comment { text: text_of(&c) }),
            Event::Eof => return Err("unexpected end of items.xml inside an element".to_string()),
            _ => {}
        }
    }
}

fn parse_u32(v: Option<&str>) -> Option<u32> {
    v.and_then(|s| s.trim().parse().ok())
}

fn make_item(start: usize, end: usize, element: XmlElement) -> XmlItem {
    XmlItem {
        start,
        end,
        id: parse_u32(element.attr("id")),
        from_id: parse_u32(element.attr("fromid")),
        to_id: parse_u32(element.attr("toid")),
        element,
    }
}

pub fn parse_items_xml(bytes: Vec<u8>) -> Result<ItemsXml, String> {
    let mut reader = Reader::from_reader(bytes.as_slice());
    reader.config_mut().trim_text(false);
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut root_end = None;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|e| format!("items.xml: {}", e))?;
        match event {
            Event::Start(e) => {
                let name = text_of(e.name().as_ref());
                if depth == 1 && name.eq_ignore_ascii_case("item") {
                    let attrs = parse_attrs(&e);
                    let children = parse_children(&mut reader)?;
                    let end = reader.buffer_position() as usize;
                    items.push(make_item(start, end, XmlElement { name, attrs, children }));
                } else {
                    depth += 1;
                }
            }
            Event::Empty(e) => {
                let name = text_of(e.name().as_ref());
                if depth == 1 && name.eq_ignore_ascii_case("item") {
                    let end = reader.buffer_position() as usize;
                    items.push(make_item(
                        start,
                        end,
                        XmlElement {
                            name,
                            attrs: parse_attrs(&e),
                            children: Vec::new(),
                        },
                    ));
                }
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 && root_end.is_none() {
                    root_end = Some(start);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(ItemsXml {
        bytes,
        items,
        root_end,
        dirty: false,
    })
}

// ---------- Serialization of an edited element ----------

fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn write_element(out: &mut String, el: &XmlElement, indent: &str, newline: &str) {
    out.push('<');
    out.push_str(&el.name);
    for [k, v] in &el.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        out.push_str(&escape_attr(v));
        out.push('"');
    }
    if el.children.is_empty() {
        out.push_str(" />");
        return;
    }
    out.push('>');
    let inner = format!("{indent}\t");
    for child in &el.children {
        out.push_str(newline);
        out.push_str(&inner);
        match child {
            XmlChild::Element(e) => write_element(out, e, &inner, newline),
            XmlChild::Comment { text } => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            XmlChild::Text { text } => out.push_str(&escape_text(text)),
        }
    }
    out.push_str(newline);
    out.push_str(indent);
    out.push_str("</");
    out.push_str(&el.name);
    out.push('>');
}

impl ItemsXml {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    /// Debug aid: every recorded span must start with `<item` and end with `>`.
    pub fn verify_spans(&self) -> Result<(), String> {
        for it in &self.items {
            let slice = &self.bytes[it.start..it.end];
            if !slice.starts_with(b"<item") || !slice.ends_with(b">") {
                return Err(format!(
                    "bad span {}..{}: {:?}",
                    it.start,
                    it.end,
                    String::from_utf8_lossy(&slice[..slice.len().min(40)])
                ));
            }
        }
        Ok(())
    }

    fn newline(&self) -> &'static str {
        if self.bytes.windows(2).take(4096).any(|w| w == b"\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }

    /// Leading whitespace on the line an item starts on (its indentation).
    fn indent_at(&self, pos: usize) -> String {
        let mut i = pos;
        while i > 0 && (self.bytes[i - 1] == b'\t' || self.bytes[i - 1] == b' ') {
            i -= 1;
        }
        text_of(&self.bytes[i..pos])
    }

    pub fn items_for_server(&self, server_id: u32) -> Vec<XmlItemView> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.covers(server_id))
            .map(|(i, it)| self.view(i, it))
            .collect()
    }

    fn view(&self, index: usize, it: &XmlItem) -> XmlItemView {
        XmlItemView {
            index,
            id: it.id,
            from_id: it.from_id,
            to_id: it.to_id,
            element: it.element.clone(),
        }
    }

    pub fn item_view(&self, index: usize) -> Result<XmlItemView, String> {
        self.items
            .get(index)
            .map(|it| self.view(index, it))
            .ok_or_else(|| format!("no items.xml entry at index {}", index))
    }

    /// Replaces the bytes in `start..end` and re-parses so spans stay valid.
    fn splice(&mut self, start: usize, end: usize, replacement: &[u8]) -> Result<(), String> {
        let mut next = Vec::with_capacity(self.bytes.len() + replacement.len());
        next.extend_from_slice(&self.bytes[..start]);
        next.extend_from_slice(replacement);
        next.extend_from_slice(&self.bytes[end..]);
        let parsed = parse_items_xml(next)?;
        self.bytes = parsed.bytes;
        self.items = parsed.items;
        self.root_end = parsed.root_end;
        self.dirty = true;
        Ok(())
    }

    pub fn update_item(&mut self, index: usize, element: XmlElement) -> Result<XmlItemView, String> {
        let it = self
            .items
            .get(index)
            .ok_or_else(|| format!("no items.xml entry at index {}", index))?;
        if it.element == element {
            return Ok(self.view(index, it));
        }
        if !element.name.eq_ignore_ascii_case("item") {
            return Err("items.xml entries must be <item> elements".to_string());
        }
        let (start, end) = (it.start, it.end);
        let indent = self.indent_at(start);
        let newline = self.newline();
        let mut text = String::new();
        write_element(&mut text, &element, &indent, newline);
        self.splice(start, end, text.as_bytes())?;
        // The re-parse keeps entries in document order, so the index is stable.
        self.item_view(index)
    }

    /// Inserts a new `<item id=… name=…/>` keeping the file's id ordering:
    /// right after the last entry whose id is below `server_id`.
    pub fn add_item(&mut self, server_id: u32, name: &str) -> Result<XmlItemView, String> {
        if self.items.iter().any(|it| it.covers(server_id)) {
            return Err(format!("items.xml already has an entry for id {}", server_id));
        }
        let element = XmlElement {
            name: "item".to_string(),
            attrs: vec![
                ["id".to_string(), server_id.to_string()],
                ["name".to_string(), name.to_string()],
            ],
            children: Vec::new(),
        };
        let newline = self.newline();
        let anchor = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.first_id().map_or(false, |id| id < server_id))
            .last()
            .map(|(i, _)| i);
        let (pos, indent, text) = match anchor {
            Some(i) => {
                let it = &self.items[i];
                let indent = self.indent_at(it.start);
                let mut text = String::new();
                text.push_str(newline);
                text.push_str(&indent);
                write_element(&mut text, &element, &indent, newline);
                (it.end, indent, text)
            }
            None => {
                let first = self.items.first();
                let pos = first
                    .map(|it| it.start)
                    .or(self.root_end)
                    .ok_or("items.xml has no <items> root to insert into")?;
                let indent = first
                    .map(|it| self.indent_at(it.start))
                    .unwrap_or_else(|| "\t".to_string());
                let mut text = String::new();
                write_element(&mut text, &element, &indent, newline);
                text.push_str(newline);
                text.push_str(&indent);
                (pos, indent, text)
            }
        };
        let _ = indent;
        self.splice(pos, pos, text.as_bytes())?;
        let index = self
            .items
            .iter()
            .position(|it| it.id == Some(server_id))
            .ok_or("inserted entry not found after re-parse")?;
        self.item_view(index)
    }
}

pub struct XmlManager {
    files: HashMap<String, ItemsXml>,
}

impl XmlManager {
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    pub fn open_file(&mut self, path: String) -> Result<XmlInfo, String> {
        let bytes = std::fs::read(&path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
        let doc = parse_items_xml(bytes)?;
        let info = XmlInfo {
            path: path.clone(),
            item_count: doc.items.len(),
        };
        self.files.insert(path, doc);
        Ok(info)
    }

    pub fn close_file(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub fn file(&self, path: &str) -> Result<&ItemsXml, String> {
        self.files
            .get(path)
            .ok_or_else(|| format!("items.xml not open: {}", path))
    }

    pub fn file_mut(&mut self, path: &str) -> Result<&mut ItemsXml, String> {
        self.files
            .get_mut(path)
            .ok_or_else(|| format!("items.xml not open: {}", path))
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.files.get(path).map_or(false, |f| f.dirty)
    }

    pub fn save(&mut self, path: &str) -> Result<(), String> {
        let doc = self.file_mut(path)?;
        crate::dat::write_atomic(path, &doc.bytes)?;
        doc.dirty = false;
        Ok(())
    }
}

pub type XmlManagerState = Arc<RwLock<XmlManager>>;
