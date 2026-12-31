// Tibia .dat metadata reader, ported from SpriteForge's dat_reader.rs but
// table-driven and with automatic client-version detection: every behavior-
// distinct parser configuration is tried and the one that consumes the file
// exactly to EOF wins.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, RwLock};

use crate::spr::{decompress_to_rgba_sized, SprManager, SPRITE_SIZE};

// ---------- Lossless attribute / frame-group model ----------
//
// The `Thing` fields used for rendering (width, frames, sprite_index, props…)
// are a *derived* view. The editor and the writer work on `attrs` and `groups`,
// which keep every attribute (including ignored/unknown ones) in file order
// with its original payload bytes, and every frame group with its animation
// data, so an untouched thing writes back byte-for-byte.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AttrKind {
    /// No payload.
    #[default]
    None,
    /// One little-endian u16.
    U16,
    /// Two little-endian u16 (light: level, color; offset: x, y).
    U16x2,
    /// Market block: category, tradeAs, showAs, name, profession, level.
    Market,
    /// Four (x, y) i16 pairs.
    Bones,
    /// Length-prefixed string.
    Str,
    /// Opaque payload kept verbatim (e.g. npcSale lists).
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MarketValue {
    pub category: u16,
    pub trade_as: u16,
    pub show_as: u16,
    pub name: String,
    pub profession: u16,
    pub level: u16,
}

/// One .dat attribute in file order. `raw` holds the original payload bytes;
/// on write they are reused verbatim as long as the typed value still matches
/// them, so untouched attributes never get re-encoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThingAttr {
    /// Flag byte (≤ 10.x) or varint attribute id (11+).
    pub id: u32,
    /// Canonical name for this client version, "" for unnamed flags.
    pub name: String,
    pub kind: AttrKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<[i32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market: Option<MarketValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bones: Option<Vec<[i32; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Animation {
    /// 0 = asynchronous, 1 = synchronous.
    pub mode: u8,
    /// 0 = infinite, >0 = loop count, <0 = ping-pong.
    pub loop_count: i32,
    /// -1 = random start frame.
    pub start_frame: i8,
    /// (min, max) milliseconds per frame.
    pub durations: Vec<[u32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameGroup {
    /// 0 = idle, 1 = moving (only written when the file has frame groups).
    pub group_type: u8,
    pub width: u8,
    pub height: u8,
    pub exact_size: u8,
    pub layers: u8,
    pub pattern_x: u8,
    pub pattern_y: u8,
    pub pattern_z: u8,
    pub frames: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<Animation>,
    pub sprite_index: Vec<u32>,
}

impl FrameGroup {
    pub fn block(&self) -> u32 {
        self.width as u32
            * self.height as u32
            * self.layers as u32
            * self.pattern_x as u32
            * self.pattern_y as u32
            * self.pattern_z as u32
    }

    pub fn total(&self) -> u32 {
        self.block() * self.frames as u32
    }
}

/// Parser/writer layout for a .dat file: what the auto-detection settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatConfig {
    pub version: u32,
    pub extended: bool,
    pub frame_durations: bool,
    pub frame_groups: bool,
    /// Tibia 11+ varint-encoded attribute ids (0x80+ bytes are continuations, not flags).
    pub vli_attrs: bool,
}

/// One entry of the attribute catalog for a client version (for the editor).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagSpecInfo {
    pub id: u32,
    pub name: String,
    pub kind: AttrKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Item,
    Outfit,
    Effect,
    Missile,
}

impl Category {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "item" => Some(Self::Item),
            "outfit" => Some(Self::Outfit),
            "effect" => Some(Self::Effect),
            "missile" => Some(Self::Missile),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThingProp {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thing {
    pub id: u32,
    pub width: u8,
    pub height: u8,
    pub exact_size: u8,
    pub layers: u8,
    pub pattern_x: u8,
    pub pattern_y: u8,
    pub pattern_z: u8,
    pub frames: u8,
    pub sprite_index: Vec<u32>,
    pub props: Vec<ThingProp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub is_outfit: bool,
    /// Lossless attribute list in file order (see module notes above).
    pub attrs: Vec<ThingAttr>,
    /// Lossless frame groups; exactly one for non-outfits and for files
    /// without frame groups.
    pub groups: Vec<FrameGroup>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatInfo {
    pub signature: u32,
    pub version: u32,
    pub item_first_id: u32,
    pub item_last_id: u32,
    pub outfit_count: u32,
    pub effect_count: u32,
    pub missile_count: u32,
    pub config: DatConfig,
}

pub struct DatFile {
    pub info: DatInfo,
    pub items: Vec<Thing>,
    pub outfits: Vec<Thing>,
    pub effects: Vec<Thing>,
    pub missiles: Vec<Thing>,
    pub config: DatConfig,
    /// Set by every in-memory edit; cleared when the file is written.
    pub dirty: bool,
}

impl DatFile {
    pub fn things(&self, cat: Category) -> &Vec<Thing> {
        match cat {
            Category::Item => &self.items,
            Category::Outfit => &self.outfits,
            Category::Effect => &self.effects,
            Category::Missile => &self.missiles,
        }
    }

    pub fn things_mut(&mut self, cat: Category) -> &mut Vec<Thing> {
        match cat {
            Category::Item => &mut self.items,
            Category::Outfit => &mut self.outfits,
            Category::Effect => &mut self.effects,
            Category::Missile => &mut self.missiles,
        }
    }

    pub fn thing(&self, cat: Category, id: u32) -> Option<&Thing> {
        let list = self.things(cat);
        let first = if cat == Category::Item { 100 } else { 1 };
        if id < first {
            return None;
        }
        list.get((id - first) as usize)
    }

    pub fn thing_mut(&mut self, cat: Category, id: u32) -> Option<&mut Thing> {
        let first = if cat == Category::Item { 100 } else { 1 };
        if id < first {
            return None;
        }
        self.things_mut(cat).get_mut((id - first) as usize)
    }

    /// How many sprite-index slots (across every thing and frame group)
    /// reference each sprite id. Used to decide whether a sprite can be
    /// replaced in place or must be allocated fresh.
    pub fn sprite_usage(&self) -> HashMap<u32, u32> {
        let mut usage = HashMap::new();
        for list in [&self.items, &self.outfits, &self.effects, &self.missiles] {
            for t in list {
                for g in &t.groups {
                    for &sid in &g.sprite_index {
                        if sid != 0 {
                            *usage.entry(sid).or_insert(0) += 1;
                        }
                    }
                }
            }
        }
        usage
    }

    /// Replaces a thing's attributes and frame groups after validating them
    /// against this file's layout, then refreshes the derived render view.
    pub fn update_thing(
        &mut self,
        cat: Category,
        id: u32,
        attrs: Vec<ThingAttr>,
        groups: Vec<FrameGroup>,
    ) -> Result<Thing, String> {
        let config = self.config;
        let thing = self
            .thing_mut(cat, id)
            .ok_or_else(|| format!("unknown thing id {}", id))?;
        let mut candidate = thing.clone();
        candidate.attrs = attrs;
        candidate.groups = groups;
        validate_thing(&candidate, &config)?;
        derive_props(&mut candidate);
        merge_groups(&mut candidate);
        *thing = candidate.clone();
        self.dirty = true;
        Ok(candidate)
    }
}

/// Checks a thing can be written with the file's layout.
pub fn validate_thing(t: &Thing, cfg: &DatConfig) -> Result<(), String> {
    let has_frame_groups = cfg.frame_groups && t.is_outfit;
    if t.groups.is_empty() {
        return Err("a thing needs at least one frame group".to_string());
    }
    if !has_frame_groups && t.groups.len() != 1 {
        return Err("this file stores one frame group per thing".to_string());
    }
    for g in &t.groups {
        if g.width == 0 || g.height == 0 || g.layers == 0 {
            return Err("width, height and layers must be at least 1".to_string());
        }
        if g.pattern_x == 0 || g.pattern_y == 0 || g.pattern_z == 0 || g.frames == 0 {
            return Err("patterns and frames must be at least 1".to_string());
        }
        if cfg.version <= 750 && g.pattern_z != 1 {
            return Err("clients up to 7.50 have no Z pattern (must be 1)".to_string());
        }
        if g.total() > 4096 {
            return Err(format!("frame group has {} sprites (max 4096)", g.total()));
        }
        if g.sprite_index.len() != g.total() as usize {
            return Err(format!(
                "sprite index has {} entries but the geometry needs {}",
                g.sprite_index.len(),
                g.total()
            ));
        }
        if !cfg.extended {
            if let Some(bad) = g.sprite_index.iter().find(|&&s| s > 0xFFFF) {
                return Err(format!("sprite id {} does not fit this file's 16-bit sprite ids", bad));
            }
        }
        if let Some(anim) = &g.animation {
            if g.frames > 1 && cfg.frame_durations && anim.durations.len() != g.frames as usize {
                return Err(format!(
                    "animation has {} durations for {} frames",
                    anim.durations.len(),
                    g.frames
                ));
            }
        }
    }
    for a in &t.attrs {
        // An id's payload shape is fixed by the file layout; a mismatch would
        // desync every later thing in the file.
        if let Some((_, extra)) = spec_for_id(cfg, a.id) {
            if kind_of(extra) != a.kind {
                return Err(format!(
                    "attribute {} (0x{:02X}) must be of kind {:?} in this client version",
                    a.name,
                    a.id,
                    kind_of(extra)
                ));
            }
        } else if !cfg.vli_attrs {
            return Err(format!(
                "attribute 0x{:02X} is not defined for client version {}",
                a.id, cfg.version
            ));
        }
    }
    let mut w = DatWriter::new(*cfg);
    w.write_attrs(t)?;
    Ok(())
}

/// Recomputes the display `props` (and market `name`) from `attrs`.
pub fn derive_props(t: &mut Thing) {
    t.props.clear();
    t.name = None;
    for a in &t.attrs {
        if a.name.is_empty() {
            continue;
        }
        let value = match a.kind {
            AttrKind::None => {
                // Pre-7.55 "offset" has no payload and means an implicit (8, 8).
                if a.name == "offset" {
                    Some("8, 8".to_string())
                } else {
                    None
                }
            }
            AttrKind::U16 => a.num.map(|v| v.to_string()),
            AttrKind::U16x2 => a.pair.map(|[x, y]| format!("{}, {}", x, y)),
            AttrKind::Market => a.market.as_ref().map(|m| {
                t.name = Some(m.name.clone());
                format!(
                    "\"{}\" cat {} tradeAs {} showAs {} prof {} lvl {}",
                    m.name, m.category, m.trade_as, m.show_as, m.profession, m.level
                )
            }),
            AttrKind::Bones => a.bones.as_ref().map(|b| {
                b.iter()
                    .map(|[x, y]| format!("({}, {})", x, y))
                    .collect::<Vec<_>>()
                    .join(" ")
            }),
            AttrKind::Str => a.text.clone(),
            AttrKind::Raw => Some(format!("{} bytes", a.raw.as_ref().map_or(0, Vec::len))),
        };
        t.props.push(ThingProp {
            name: a.name.clone(),
            value,
        });
    }
}

/// Flattens `groups` into the single-geometry render view (width, frames,
/// sprite_index…). OTClient stores multiple frame groups for creatures:
/// group 0 = idle (the standing pose) and group 1 = moving (the walk cycle).
/// Groups can have DIFFERENT geometry — many creatures store a compact 1x1
/// idle group and a full 2x2 moving group (with the whole 8-frame walk). Since
/// `sprite_slot` assumes one constant per-frame block, we anchor on the group
/// with the LARGEST block (the full-size / moving animation, the one worth
/// seeing) and concatenate every group that shares that block. This recovers
/// the walk frames that an anchor-on-group-0 approach would drop for those
/// creatures, while behaving identically when all groups share a block (the
/// common case).
pub fn merge_groups(t: &mut Thing) {
    let base_idx = t
        .groups
        .iter()
        .enumerate()
        .max_by_key(|(_, g)| g.block())
        .map(|(i, _)| i)
        .unwrap_or(0);
    let Some(base) = t.groups.get(base_idx) else {
        return;
    };
    t.width = base.width;
    t.height = base.height;
    t.exact_size = base.exact_size;
    t.layers = base.layers;
    t.pattern_x = base.pattern_x;
    t.pattern_y = base.pattern_y;
    t.pattern_z = base.pattern_z;
    let base_block = base.block();

    let mut merged: Vec<u32> = Vec::new();
    let mut total_frames: u32 = 0;
    for g in &t.groups {
        if g.block() == base_block {
            merged.extend_from_slice(&g.sprite_index);
            total_frames += g.frames as u32;
        }
    }
    t.frames = total_frames.clamp(1, 255) as u8;
    t.sprite_index = merged;
}

/// Maps a frame of the merged render view back to (group index, frame within
/// that group). Only groups sharing the anchor block contribute frames.
pub fn merged_frame_to_group(t: &Thing, frame: u32) -> Option<(usize, u32)> {
    let base_block = t.groups.iter().map(FrameGroup::block).max()?;
    let mut offset = 0u32;
    for (i, g) in t.groups.iter().enumerate() {
        if g.block() != base_block {
            continue;
        }
        if frame < offset + g.frames as u32 {
            return Some((i, frame - offset));
        }
        offset += g.frames as u32;
    }
    None
}

// ---------- Flag tables (one per client-version era, from ObjectBuilder) ----------

#[derive(Clone, Copy)]
enum Extra {
    None,
    U16,
    U16x2,
    OffsetLegacy, // no payload, implicit 8,8
    Market,
    Bones,
    NpcSale,
    ChangedToExpire,
    Cyclopedia,
    Str, // length-prefixed string payload (u16 len + bytes)
    Ignored, // accepted, no payload, not recorded
}

type FlagSpec = (u8, &'static str, Extra);

const FLAGS_V1: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "onBottom", Extra::None),
    (0x02, "onTop", Extra::None),
    (0x03, "container", Extra::None),
    (0x04, "stackable", Extra::None),
    (0x05, "multiUse", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "writable", Extra::U16),
    (0x08, "writableOnce", Extra::U16),
    (0x09, "fluidContainer", Extra::None),
    (0x0A, "fluid", Extra::None),
    (0x0B, "unpassable", Extra::None),
    (0x0C, "unmoveable", Extra::None),
    (0x0D, "blockMissile", Extra::None),
    (0x0E, "blockPathfind", Extra::None),
    (0x0F, "pickupable", Extra::None),
    (0x10, "light", Extra::U16x2),
    (0x11, "floorChange", Extra::None),
    (0x12, "fullGround", Extra::None),
    (0x13, "elevation", Extra::U16),
    (0x14, "offset", Extra::OffsetLegacy),
    (0x15, "", Extra::Ignored),
    (0x16, "miniMap", Extra::U16),
    (0x17, "rotatable", Extra::None),
    (0x18, "lyingObject", Extra::None),
    (0x19, "animateAlways", Extra::None),
    (0x1A, "lensHelp", Extra::U16),
    (0x24, "wrappable", Extra::None),
    (0x25, "unwrappable", Extra::None),
    (0x26, "topEffect", Extra::None),
];

const FLAGS_V2: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "onBottom", Extra::None),
    (0x02, "onTop", Extra::None),
    (0x03, "container", Extra::None),
    (0x04, "stackable", Extra::None),
    (0x05, "multiUse", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "writable", Extra::U16),
    (0x08, "writableOnce", Extra::U16),
    (0x09, "fluidContainer", Extra::None),
    (0x0A, "fluid", Extra::None),
    (0x0B, "unpassable", Extra::None),
    (0x0C, "unmoveable", Extra::None),
    (0x0D, "blockMissile", Extra::None),
    (0x0E, "blockPathfind", Extra::None),
    (0x0F, "pickupable", Extra::None),
    (0x10, "light", Extra::U16x2),
    (0x11, "floorChange", Extra::None),
    (0x12, "fullGround", Extra::None),
    (0x13, "elevation", Extra::U16),
    (0x14, "offset", Extra::OffsetLegacy),
    (0x15, "", Extra::Ignored),
    (0x16, "miniMap", Extra::U16),
    (0x17, "rotatable", Extra::None),
    (0x18, "lyingObject", Extra::None),
    (0x19, "hangable", Extra::None),
    (0x1A, "vertical", Extra::None),
    (0x1B, "horizontal", Extra::None),
    (0x1C, "animateAlways", Extra::None),
    (0x1D, "lensHelp", Extra::U16),
    (0x24, "wrappable", Extra::None),
    (0x25, "unwrappable", Extra::None),
    (0x26, "topEffect", Extra::None),
];

const FLAGS_V3: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "groundBorder", Extra::None),
    (0x02, "onBottom", Extra::None),
    (0x03, "onTop", Extra::None),
    (0x04, "container", Extra::None),
    (0x05, "stackable", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "multiUse", Extra::None),
    (0x08, "writable", Extra::U16),
    (0x09, "writableOnce", Extra::U16),
    (0x0A, "fluidContainer", Extra::None),
    (0x0B, "fluid", Extra::None),
    (0x0C, "unpassable", Extra::None),
    (0x0D, "unmoveable", Extra::None),
    (0x0E, "blockMissile", Extra::None),
    (0x0F, "blockPathfind", Extra::None),
    (0x10, "pickupable", Extra::None),
    (0x11, "hangable", Extra::None),
    (0x12, "vertical", Extra::None),
    (0x13, "horizontal", Extra::None),
    (0x14, "rotatable", Extra::None),
    (0x15, "light", Extra::U16x2),
    (0x16, "", Extra::Ignored),
    (0x17, "floorChange", Extra::None),
    (0x18, "offset", Extra::U16x2),
    (0x19, "elevation", Extra::U16),
    (0x1A, "lyingObject", Extra::None),
    (0x1B, "animateAlways", Extra::None),
    (0x1C, "miniMap", Extra::U16),
    (0x1D, "lensHelp", Extra::U16),
    (0x1E, "fullGround", Extra::None),
    // OTClient/OTCv8 8.6-era attributes back-ported onto 7.55-7.72 clients
    // (e.g. Realera): market/cloth/bones carried on a 772 dat. On-disk ids are
    // unshifted for this era, so these sit one below their 7.80+ positions.
    (0x20, "cloth", Extra::U16),
    (0x21, "market", Extra::Market),
    (0x22, "defaultAction", Extra::U16),
    (0x26, "bones", Extra::Bones),
    (0x27, "name", Extra::Str),
    (0x28, "changedToExpire", Extra::U16),
    (0xFE, "chargeable", Extra::Ignored),
];

const FLAGS_V4: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "groundBorder", Extra::None),
    (0x02, "onBottom", Extra::None),
    (0x03, "onTop", Extra::None),
    (0x04, "container", Extra::None),
    (0x05, "stackable", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "multiUse", Extra::None),
    (0x08, "hasCharges", Extra::None),
    (0x09, "writable", Extra::U16),
    (0x0A, "writableOnce", Extra::U16),
    (0x0B, "fluidContainer", Extra::None),
    (0x0C, "fluid", Extra::None),
    (0x0D, "unpassable", Extra::None),
    (0x0E, "unmoveable", Extra::None),
    (0x0F, "blockMissile", Extra::None),
    (0x10, "blockPathfind", Extra::None),
    (0x11, "pickupable", Extra::None),
    (0x12, "hangable", Extra::None),
    (0x13, "vertical", Extra::None),
    (0x14, "horizontal", Extra::None),
    (0x15, "rotatable", Extra::None),
    (0x16, "light", Extra::U16x2),
    (0x17, "dontHide", Extra::None),
    (0x18, "floorChange", Extra::None),
    (0x19, "offset", Extra::U16x2),
    (0x1A, "elevation", Extra::U16),
    (0x1B, "lyingObject", Extra::None),
    (0x1C, "animateAlways", Extra::None),
    (0x1D, "miniMap", Extra::U16),
    (0x1E, "lensHelp", Extra::U16),
    (0x1F, "fullGround", Extra::None),
    (0x20, "ignoreLook", Extra::None),
    // OTClient/OTCv8 8.6-era attributes carried on 7.80-8.54 dats (e.g. Realera
    // 8.0). For this era every on-disk id >= 8 is +1 vs the 8.6 canonical
    // numbering, so cloth/market/bones land here at 0x21/0x22/0x27.
    (0x21, "cloth", Extra::U16),
    (0x22, "market", Extra::Market),
    (0x23, "defaultAction", Extra::U16),
    (0x24, "wrappable", Extra::None),
    (0x25, "unwrappable", Extra::None),
    (0x26, "topEffect", Extra::None),
    (0x27, "bones", Extra::Bones),
    (0x28, "name", Extra::Str),
    (0x29, "changedToExpire", Extra::U16),
    (0xFE, "chargeable", Extra::Ignored), // deprecated flag still present in some dats
];

const FLAGS_V5: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "groundBorder", Extra::None),
    (0x02, "onBottom", Extra::None),
    (0x03, "onTop", Extra::None),
    (0x04, "container", Extra::None),
    (0x05, "stackable", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "multiUse", Extra::None),
    (0x08, "writable", Extra::U16),
    (0x09, "writableOnce", Extra::U16),
    (0x0A, "fluidContainer", Extra::None),
    (0x0B, "fluid", Extra::None),
    (0x0C, "unpassable", Extra::None),
    (0x0D, "unmoveable", Extra::None),
    (0x0E, "blockMissile", Extra::None),
    (0x0F, "blockPathfind", Extra::None),
    (0x10, "pickupable", Extra::None),
    (0x11, "hangable", Extra::None),
    (0x12, "vertical", Extra::None),
    (0x13, "horizontal", Extra::None),
    (0x14, "rotatable", Extra::None),
    (0x15, "light", Extra::U16x2),
    (0x16, "dontHide", Extra::None),
    (0x17, "translucent", Extra::None),
    (0x18, "offset", Extra::U16x2),
    (0x19, "elevation", Extra::U16),
    (0x1A, "lyingObject", Extra::None),
    (0x1B, "animateAlways", Extra::None),
    (0x1C, "miniMap", Extra::U16),
    (0x1D, "lensHelp", Extra::U16),
    (0x1E, "fullGround", Extra::None),
    (0x1F, "ignoreLook", Extra::None),
    (0x20, "cloth", Extra::U16),
    (0x21, "market", Extra::Market),
    (0x27, "bones", Extra::Bones),
];

const FLAGS_V6: &[FlagSpec] = &[
    (0x00, "ground", Extra::U16),
    (0x01, "groundBorder", Extra::None),
    (0x02, "onBottom", Extra::None),
    (0x03, "onTop", Extra::None),
    (0x04, "container", Extra::None),
    (0x05, "stackable", Extra::None),
    (0x06, "forceUse", Extra::None),
    (0x07, "multiUse", Extra::None),
    (0x08, "writable", Extra::U16),
    (0x09, "writableOnce", Extra::U16),
    (0x0A, "fluidContainer", Extra::None),
    (0x0B, "fluid", Extra::None),
    (0x0C, "unpassable", Extra::None),
    (0x0D, "unmoveable", Extra::None),
    (0x0E, "blockMissile", Extra::None),
    (0x0F, "blockPathfind", Extra::None),
    (0x10, "noMoveAnimation", Extra::None),
    (0x11, "pickupable", Extra::None),
    (0x12, "hangable", Extra::None),
    (0x13, "vertical", Extra::None),
    (0x14, "horizontal", Extra::None),
    (0x15, "rotatable", Extra::None),
    (0x16, "light", Extra::U16x2),
    (0x17, "dontHide", Extra::None),
    (0x18, "translucent", Extra::None),
    (0x19, "offset", Extra::U16x2),
    (0x1A, "elevation", Extra::U16),
    (0x1B, "lyingObject", Extra::None),
    (0x1C, "animateAlways", Extra::None),
    (0x1D, "miniMap", Extra::U16),
    (0x1E, "lensHelp", Extra::U16),
    (0x1F, "fullGround", Extra::None),
    (0x20, "ignoreLook", Extra::None),
    (0x21, "cloth", Extra::U16),
    (0x22, "market", Extra::Market),
    (0x23, "defaultAction", Extra::U16),
    (0x24, "wrappable", Extra::None),
    (0x25, "unwrappable", Extra::None),
    (0x26, "topEffect", Extra::None),
    (0x27, "bones", Extra::Bones),
    (0xFE, "usable", Extra::None),
];

/// Matches ObjectBuilder ThingTypeStorage reader selection (MetadataReader1–6).
fn flags_for_version(version: u32) -> &'static [FlagSpec] {
    if version <= 730 {
        FLAGS_V1
    } else if version <= 750 {
        FLAGS_V2
    } else if version <= 772 {
        FLAGS_V3
    } else if version <= 854 {
        FLAGS_V4
    } else if version <= 986 {
        FLAGS_V5
    } else {
        FLAGS_V6
    }
}

/// Tibia 11+ encodes attribute ids as protobuf-style varints (decoded ThingAttr ids).
type VliFlagSpec = (u32, &'static str, Extra);

const FLAGS_VLI: &[VliFlagSpec] = &[
    (0, "ground", Extra::U16),
    (1, "groundBorder", Extra::None),
    (2, "onBottom", Extra::None),
    (3, "onTop", Extra::None),
    (4, "container", Extra::None),
    (5, "stackable", Extra::None),
    (6, "forceUse", Extra::None),
    (7, "multiUse", Extra::None),
    (8, "writable", Extra::U16),
    (9, "writableOnce", Extra::U16),
    (10, "fluidContainer", Extra::None),
    (11, "fluid", Extra::None),
    (12, "unpassable", Extra::None),
    (13, "unmoveable", Extra::None),
    (14, "blockMissile", Extra::None),
    (15, "blockPathfind", Extra::None),
    (16, "noMoveAnimation", Extra::None),
    (17, "pickupable", Extra::None),
    (18, "hangable", Extra::None),
    (19, "vertical", Extra::None),
    (20, "horizontal", Extra::None),
    (21, "rotatable", Extra::None),
    (22, "light", Extra::U16x2),
    (23, "dontHide", Extra::None),
    (24, "translucent", Extra::None),
    (25, "offset", Extra::U16x2),
    (26, "elevation", Extra::U16),
    (27, "lyingObject", Extra::None),
    (28, "animateAlways", Extra::None),
    (29, "miniMap", Extra::U16),
    (30, "lensHelp", Extra::U16),
    (31, "fullGround", Extra::None),
    (32, "ignoreLook", Extra::None),
    (33, "cloth", Extra::U16),
    (34, "market", Extra::Market),
    (35, "usable", Extra::None),
    (36, "wrappable", Extra::None),
    (37, "unwrappable", Extra::None),
    (38, "topEffect", Extra::None),
    (39, "upgradeClassification", Extra::U16),
    (40, "npcSale", Extra::NpcSale),
    (41, "changedToExpire", Extra::ChangedToExpire),
    (42, "corpse", Extra::Ignored),
    (43, "playerCorpse", Extra::Ignored),
    (44, "cyclopedia", Extra::Cyclopedia),
    (45, "ammo", Extra::Ignored),
    (46, "showOffSocket", Extra::Ignored),
    (47, "reportable", Extra::Ignored),
    (48, "wearOut", Extra::Ignored),
    (49, "clockExpire", Extra::Ignored),
    (50, "expire", Extra::Ignored),
    (51, "expireStop", Extra::Ignored),
    (52, "decoKit", Extra::Ignored),
    (100, "opacity", Extra::Ignored),
    (101, "notPreWalkable", Extra::Ignored),
    (251, "defaultAction", Extra::U16),
    (252, "floorChange", Extra::Ignored),
    (253, "noMoveAnimation", Extra::None),
    (254, "chargeable", Extra::Ignored),
];

fn attr_spec_vli(id: u32) -> Option<(&'static str, Extra)> {
    if id == 255 {
        return None;
    }
    Some(
        FLAGS_VLI
            .iter()
            .find(|(i, _, _)| *i == id)
            .map(|(_, name, extra)| (*name, *extra))
            // Unknown ids are accepted as payload-less flags.
            .unwrap_or(("", Extra::Ignored)),
    )
}

/// Which payload shape an attribute has, as exposed to the editor.
fn kind_of(extra: Extra) -> AttrKind {
    match extra {
        Extra::None | Extra::OffsetLegacy | Extra::Ignored => AttrKind::None,
        Extra::U16 | Extra::ChangedToExpire | Extra::Cyclopedia => AttrKind::U16,
        Extra::U16x2 => AttrKind::U16x2,
        Extra::Market => AttrKind::Market,
        Extra::Bones => AttrKind::Bones,
        Extra::NpcSale => AttrKind::Raw,
        Extra::Str => AttrKind::Str,
    }
}

/// Every attribute this file's layout can express (the editor's flag catalog).
pub fn flag_specs(cfg: &DatConfig) -> Vec<FlagSpecInfo> {
    if cfg.vli_attrs {
        FLAGS_VLI
            .iter()
            .map(|(id, name, extra)| FlagSpecInfo {
                id: *id,
                name: name.to_string(),
                kind: kind_of(*extra),
            })
            .collect()
    } else {
        flags_for_version(cfg.version)
            .iter()
            .map(|(id, name, extra)| FlagSpecInfo {
                id: *id as u32,
                name: name.to_string(),
                kind: kind_of(*extra),
            })
            .collect()
    }
}

/// Looks up the canonical name/shape of an attribute id in this file's layout.
fn spec_for_id(cfg: &DatConfig, id: u32) -> Option<(&'static str, Extra)> {
    if cfg.vli_attrs {
        attr_spec_vli(id)
    } else {
        flags_for_version(cfg.version)
            .iter()
            .find(|(f, _, _)| *f as u32 == id)
            .map(|(_, name, extra)| (*name, *extra))
    }
}

// ---------- Reader ----------

/// Optional hints from a sibling `.otfi` file (Object Builder export metadata).
#[derive(Clone, Copy, Debug, Default)]
pub struct OtfiSettings {
    pub extended: Option<bool>,
    pub transparency: Option<bool>,
    pub frame_durations: Option<bool>,
    pub frame_groups: Option<bool>,
}

type DatParserConfig = DatConfig;

/// Parses a .dat already read into memory: auto-detection retries several
/// parser configs, so paying the file read once and scanning a slice keeps
/// each attempt cheap (no per-field BufReader syscall machinery).
struct DatReader<'a> {
    data: &'a [u8],
    pos: usize,
    config: DatConfig,
    version: u32,
    extended: bool,
    frame_durations: bool,
    frame_groups: bool,
    vli_attrs: bool,
}

fn version_defaults(version: u32) -> (bool, bool, bool) {
    (version >= 960, version >= 1050, version >= 1057)
}

fn config_for_version(
    version: u32,
    otfi: Option<&OtfiSettings>,
    vli_attrs: bool,
) -> DatParserConfig {
    let (def_ext, def_fd, def_fg) = version_defaults(version);
    DatParserConfig {
        version,
        extended: otfi.and_then(|o| o.extended).unwrap_or(def_ext),
        frame_durations: otfi.and_then(|o| o.frame_durations).unwrap_or(def_fd),
        frame_groups: otfi.and_then(|o| o.frame_groups).unwrap_or(def_fg),
        vli_attrs,
    }
}

impl<'a> DatReader<'a> {
    fn new(data: &'a [u8], config: DatParserConfig) -> Self {
        Self {
            data,
            pos: 0,
            config,
            version: config.version,
            extended: config.extended,
            frame_durations: config.frame_durations,
            frame_groups: config.frame_groups,
            vli_attrs: config.vli_attrs,
        }
    }

    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::UnexpectedEof, "unexpected end of file")
            })?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn read_u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn read_u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn read_string(&mut self) -> io::Result<String> {
        let len = self.read_u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(len)?).into_owned())
    }

    /// Protobuf-style varint used by Tibia 11+ .dat attribute ids.
    fn read_varint_u32(&mut self) -> io::Result<u32> {
        let mut result: u32 = 0;
        let mut shift = 0;
        loop {
            let byte = self.read_u8()?;
            result |= ((byte & 0x7F) as u32) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
            if shift >= 35 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Varint exceeds 32 bits",
                ));
            }
        }
    }

    fn read_npc_sale(&mut self) -> io::Result<()> {
        let count = self.read_u16()?;
        for _ in 0..count {
            self.read_string()?;
            self.read_string()?;
            self.read_u32()?;
            self.read_u32()?;
            self.read_u16()?;
            self.read_string()?;
        }
        Ok(())
    }

    /// Reads one attribute payload of the given shape into a typed `ThingAttr`
    /// (id/name left blank). `raw` receives the exact bytes consumed.
    fn read_attr_payload(&mut self, extra: Extra) -> io::Result<ThingAttr> {
        let start = self.pos;
        let mut attr = ThingAttr {
            kind: kind_of(extra),
            ..ThingAttr::default()
        };
        match extra {
            Extra::None | Extra::Ignored | Extra::OffsetLegacy => {}
            Extra::U16 | Extra::ChangedToExpire | Extra::Cyclopedia => {
                attr.num = Some(self.read_u16()?);
            }
            Extra::U16x2 => {
                let a = self.read_u16()? as i16 as i32;
                let b = self.read_u16()? as i16 as i32;
                attr.pair = Some([a, b]);
            }
            Extra::Market => {
                attr.market = Some(MarketValue {
                    category: self.read_u16()?,
                    trade_as: self.read_u16()?,
                    show_as: self.read_u16()?,
                    name: self.read_string()?,
                    profession: self.read_u16()?,
                    level: self.read_u16()?,
                });
            }
            Extra::Bones => {
                let mut bones = Vec::with_capacity(4);
                for _ in 0..4 {
                    let x = self.read_u16()? as i16 as i32;
                    let y = self.read_u16()? as i16 as i32;
                    bones.push([x, y]);
                }
                attr.bones = Some(bones);
            }
            Extra::NpcSale => {
                self.read_npc_sale()?;
            }
            Extra::Str => {
                attr.text = Some(self.read_string()?);
            }
        }
        attr.raw = Some(self.data[start..self.pos].to_vec());
        Ok(attr)
    }

    fn read_properties(&mut self, thing: &mut Thing) -> io::Result<()> {
        if self.vli_attrs {
            loop {
                let id = self.read_varint_u32()?;
                let Some((name, extra)) = attr_spec_vli(id) else {
                    break;
                };
                let mut attr = self.read_attr_payload(extra)?;
                attr.id = id;
                attr.name = name.to_string();
                thing.attrs.push(attr);
            }
        } else {
            let table = flags_for_version(self.version);
            loop {
                let flag = self.read_u8()?;
                if flag == 0xFF {
                    break;
                }
                let spec = table.iter().find(|(f, _, _)| *f == flag).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "Unknown flag 0x{:02X} (dat version {}). \
                             If this is a Tibia 11+ client, the file may use varint-encoded attributes.",
                            flag, self.version
                        ),
                    )
                })?;
                let (_, name, extra) = *spec;
                let mut attr = self.read_attr_payload(extra)?;
                attr.id = flag as u32;
                attr.name = name.to_string();
                thing.attrs.push(attr);
            }
        }
        derive_props(thing);
        Ok(())
    }

    fn read_texture_patterns(&mut self, thing: &mut Thing) -> io::Result<()> {
        let has_frame_groups = self.frame_groups && thing.is_outfit;
        let group_count = if has_frame_groups { self.read_u8()? } else { 1 };

        let mut groups: Vec<FrameGroup> = Vec::with_capacity(group_count as usize);

        for _ in 0..group_count {
            let group_type = if has_frame_groups { self.read_u8()? } else { 0 };

            let width = self.read_u8()?;
            let height = self.read_u8()?;
            let exact_size = if width > 1 || height > 1 {
                self.read_u8()?
            } else {
                32
            };
            let layers = self.read_u8()?;
            let pattern_x = self.read_u8()?;
            let pattern_y = self.read_u8()?;
            // Dat versions <= 750 (pre-floor-pattern) don't encode a Z pattern byte.
            let pattern_z = if self.version > 750 { self.read_u8()? } else { 1 };
            let frames = self.read_u8()?;

            let animation = if frames > 1 && self.frame_durations {
                let mode = self.read_u8()?;
                let loop_count = self.read_u32()? as i32;
                let start_frame = self.read_u8()? as i8;
                let mut durations = Vec::with_capacity(frames as usize);
                for _ in 0..frames {
                    let min = self.read_u32()?;
                    let max = self.read_u32()?;
                    durations.push([min, max]);
                }
                Some(Animation {
                    mode,
                    loop_count,
                    start_frame,
                    durations,
                })
            } else {
                None
            };

            let mut group = FrameGroup {
                group_type,
                width,
                height,
                exact_size,
                layers,
                pattern_x,
                pattern_y,
                pattern_z,
                frames,
                animation,
                sprite_index: Vec::new(),
            };
            let total = group.total();
            // A zero-size group (e.g. a deprecated/gap item id) is a legitimate
            // empty entry, not a version-detection mismatch.
            if total > 4096 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Frame group has {} sprites (out of range)", total),
                ));
            }

            let id_width = if self.extended { 4 } else { 2 };
            let id_bytes = self.take(total as usize * id_width)?;
            group.sprite_index = id_bytes
                .chunks_exact(id_width)
                .map(|b| {
                    if self.extended {
                        u32::from_le_bytes(b.try_into().unwrap())
                    } else {
                        u16::from_le_bytes(b.try_into().unwrap()) as u32
                    }
                })
                .collect();

            groups.push(group);
        }

        thing.groups = groups;
        merge_groups(thing);
        Ok(())
    }

    fn read_thing(&mut self, id: u32, is_outfit: bool) -> io::Result<Thing> {
        let mut thing = Thing {
            id,
            width: 1,
            height: 1,
            exact_size: 32,
            layers: 1,
            pattern_x: 1,
            pattern_y: 1,
            pattern_z: 1,
            frames: 1,
            sprite_index: Vec::new(),
            props: Vec::new(),
            name: None,
            is_outfit,
            attrs: Vec::new(),
            groups: Vec::new(),
        };
        self.read_properties(&mut thing)?;
        self.read_texture_patterns(&mut thing)?;
        Ok(thing)
    }

    fn read_dat(&mut self) -> Result<DatFile, String> {
        let signature = self
            .read_u32()
            .map_err(|e| format!("Failed to read signature: {}", e))?;
        let items_last = self
            .read_u16()
            .map_err(|e| format!("Failed to read items count: {}", e))?;
        let outfits_count = self
            .read_u16()
            .map_err(|e| format!("Failed to read outfits count: {}", e))?;
        let effects_count = self
            .read_u16()
            .map_err(|e| format!("Failed to read effects count: {}", e))?;
        let missiles_count = self
            .read_u16()
            .map_err(|e| format!("Failed to read missiles count: {}", e))?;

        if items_last < 100 {
            return Err("Invalid .dat header: item count below 100".to_string());
        }

        let mut items = Vec::with_capacity((items_last - 99) as usize);
        for id in 100..=items_last as u32 {
            items.push(
                self.read_thing(id, false)
                    .map_err(|e| format!("item {}: {}", id, e))?,
            );
        }
        let mut outfits = Vec::with_capacity(outfits_count as usize);
        for id in 1..=outfits_count as u32 {
            outfits.push(
                self.read_thing(id, true)
                    .map_err(|e| format!("outfit {}: {}", id, e))?,
            );
        }
        let mut effects = Vec::with_capacity(effects_count as usize);
        for id in 1..=effects_count as u32 {
            effects.push(
                self.read_thing(id, false)
                    .map_err(|e| format!("effect {}: {}", id, e))?,
            );
        }
        let mut missiles = Vec::with_capacity(missiles_count as usize);
        for id in 1..=missiles_count as u32 {
            missiles.push(
                self.read_thing(id, false)
                    .map_err(|e| format!("missile {}: {}", id, e))?,
            );
        }

        // A correct configuration consumes the file exactly.
        if self.pos != self.data.len() {
            return Err(format!(
                "Parsed OK but {} trailing bytes remain (wrong version guess)",
                self.data.len() - self.pos
            ));
        }

        Ok(DatFile {
            info: DatInfo {
                signature,
                version: self.version,
                item_first_id: 100,
                item_last_id: items_last as u32,
                outfit_count: outfits_count as u32,
                effect_count: effects_count as u32,
                missile_count: missiles_count as u32,
                config: self.config,
            },
            items,
            outfits,
            effects,
            missiles,
            config: self.config,
            dirty: false,
        })
    }
}

// ---------- Writer ----------

/// Serializes a `DatFile` back to bytes with the layout it was parsed with.
/// Untouched things reproduce their original bytes exactly: attributes keep
/// their file order and original payloads, frame groups keep their animation
/// data, and nothing is normalised or dropped.
pub struct DatWriter {
    out: Vec<u8>,
    cfg: DatConfig,
}

impl DatWriter {
    pub fn new(cfg: DatConfig) -> Self {
        Self {
            out: Vec::new(),
            cfg,
        }
    }

    fn u8(&mut self, v: u8) {
        self.out.push(v);
    }

    fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    fn varint(&mut self, mut v: u32) {
        loop {
            let byte = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                self.out.push(byte);
                return;
            }
            self.out.push(byte | 0x80);
        }
    }

    pub fn write_attrs(&mut self, t: &Thing) -> Result<(), String> {
        for a in &t.attrs {
            if self.cfg.vli_attrs {
                if a.id == 255 {
                    return Err("attribute id 255 is the terminator".to_string());
                }
                self.varint(a.id);
            } else {
                if a.id > 0xFE {
                    return Err(format!("attribute id {} does not fit a flag byte", a.id));
                }
                self.u8(a.id as u8);
            }
            let payload = encode_attr_payload(a)?;
            self.out.extend_from_slice(&payload);
        }
        if self.cfg.vli_attrs {
            self.varint(255);
        } else {
            self.u8(0xFF);
        }
        Ok(())
    }

    pub fn write_groups(&mut self, t: &Thing) -> Result<(), String> {
        let has_frame_groups = self.cfg.frame_groups && t.is_outfit;
        if has_frame_groups {
            if t.groups.len() > 255 {
                return Err("too many frame groups".to_string());
            }
            self.u8(t.groups.len() as u8);
        } else if t.groups.len() != 1 {
            return Err(format!(
                "thing {} has {} frame groups but the file stores one",
                t.id,
                t.groups.len()
            ));
        }
        for g in &t.groups {
            if has_frame_groups {
                self.u8(g.group_type);
            }
            self.u8(g.width);
            self.u8(g.height);
            if g.width > 1 || g.height > 1 {
                self.u8(g.exact_size);
            }
            self.u8(g.layers);
            self.u8(g.pattern_x);
            self.u8(g.pattern_y);
            if self.cfg.version > 750 {
                self.u8(g.pattern_z);
            }
            self.u8(g.frames);

            if g.frames > 1 && self.cfg.frame_durations {
                let default_anim = Animation {
                    mode: 0,
                    loop_count: 0,
                    start_frame: 0,
                    durations: Vec::new(),
                };
                let anim = g.animation.as_ref().unwrap_or(&default_anim);
                self.u8(anim.mode);
                self.u32(anim.loop_count as u32);
                self.u8(anim.start_frame as u8);
                for f in 0..g.frames as usize {
                    let [min, max] = anim.durations.get(f).copied().unwrap_or([500, 500]);
                    self.u32(min);
                    self.u32(max);
                }
            }

            if g.sprite_index.len() != g.total() as usize {
                return Err(format!(
                    "thing {}: sprite index has {} entries, geometry needs {}",
                    t.id,
                    g.sprite_index.len(),
                    g.total()
                ));
            }
            for &sid in &g.sprite_index {
                if self.cfg.extended {
                    self.u32(sid);
                } else {
                    if sid > 0xFFFF {
                        return Err(format!(
                            "thing {}: sprite id {} needs an extended (u32) .dat",
                            t.id, sid
                        ));
                    }
                    self.u16(sid as u16);
                }
            }
        }
        Ok(())
    }

    fn write_thing(&mut self, t: &Thing) -> Result<(), String> {
        self.write_attrs(t)?;
        self.write_groups(t)
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }
}

/// Encodes an attribute's payload from its typed value. Bytes go straight into
/// the writer, so this is only used when the original bytes can't be reused.
fn encode_attr_typed(a: &ThingAttr) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let push_str = |out: &mut Vec<u8>, s: &str| -> Result<(), String> {
        let bytes = s.as_bytes();
        if bytes.len() > 0xFFFF {
            return Err("string too long".to_string());
        }
        out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(bytes);
        Ok(())
    };
    match a.kind {
        AttrKind::None => {}
        AttrKind::U16 => {
            let v = a
                .num
                .ok_or_else(|| format!("attribute {} needs a value", a.name))?;
            out.extend_from_slice(&v.to_le_bytes());
        }
        AttrKind::U16x2 => {
            let [x, y] = a
                .pair
                .ok_or_else(|| format!("attribute {} needs two values", a.name))?;
            out.extend_from_slice(&(x as i16 as u16).to_le_bytes());
            out.extend_from_slice(&(y as i16 as u16).to_le_bytes());
        }
        AttrKind::Market => {
            let m = a
                .market
                .as_ref()
                .ok_or_else(|| "market attribute needs its fields".to_string())?;
            out.extend_from_slice(&m.category.to_le_bytes());
            out.extend_from_slice(&m.trade_as.to_le_bytes());
            out.extend_from_slice(&m.show_as.to_le_bytes());
            push_str(&mut out, &m.name)?;
            out.extend_from_slice(&m.profession.to_le_bytes());
            out.extend_from_slice(&m.level.to_le_bytes());
        }
        AttrKind::Bones => {
            let b = a
                .bones
                .as_ref()
                .ok_or_else(|| "bones attribute needs four points".to_string())?;
            if b.len() != 4 {
                return Err("bones attribute needs exactly four points".to_string());
            }
            for [x, y] in b {
                out.extend_from_slice(&(*x as i16 as u16).to_le_bytes());
                out.extend_from_slice(&(*y as i16 as u16).to_le_bytes());
            }
        }
        AttrKind::Str => {
            let s = a
                .text
                .as_ref()
                .ok_or_else(|| format!("attribute {} needs text", a.name))?;
            push_str(&mut out, s)?;
        }
        AttrKind::Raw => {
            out.extend_from_slice(a.raw.as_deref().unwrap_or(&[]));
        }
    }
    Ok(out)
}

/// Reader shape used to re-decode a payload of a given kind (for the
/// "reuse original bytes if the value is unchanged" check).
fn extra_for_kind(kind: AttrKind) -> Extra {
    match kind {
        AttrKind::None => Extra::None,
        AttrKind::U16 => Extra::U16,
        AttrKind::U16x2 => Extra::U16x2,
        AttrKind::Market => Extra::Market,
        AttrKind::Bones => Extra::Bones,
        AttrKind::Str => Extra::Str,
        AttrKind::Raw => Extra::NpcSale,
    }
}

/// Payload bytes for an attribute: the original bytes when the typed value
/// still decodes to the same thing (so non-canonical encodings such as
/// non-UTF-8 strings survive untouched), otherwise a fresh encoding.
fn encode_attr_payload(a: &ThingAttr) -> Result<Vec<u8>, String> {
    if a.kind == AttrKind::Raw {
        return Ok(a.raw.clone().unwrap_or_default());
    }
    if let Some(raw) = &a.raw {
        let dummy = DatConfig {
            version: 1098,
            extended: true,
            frame_durations: false,
            frame_groups: false,
            vli_attrs: false,
        };
        let mut r = DatReader::new(raw, dummy);
        if let Ok(decoded) = r.read_attr_payload(extra_for_kind(a.kind)) {
            let same = r.pos == raw.len()
                && decoded.num == a.num
                && decoded.pair == a.pair
                && decoded.text == a.text
                && decoded.market == a.market
                && decoded.bones == a.bones;
            if same {
                return Ok(raw.clone());
            }
        }
    }
    encode_attr_typed(a)
}

pub fn write_dat(file: &DatFile) -> Result<Vec<u8>, String> {
    let mut w = DatWriter::new(file.config);
    let items_last = 99 + file.items.len();
    if items_last > 0xFFFF
        || file.outfits.len() > 0xFFFF
        || file.effects.len() > 0xFFFF
        || file.missiles.len() > 0xFFFF
    {
        return Err("too many things for a .dat header".to_string());
    }
    w.u32(file.info.signature);
    w.u16(items_last as u16);
    w.u16(file.outfits.len() as u16);
    w.u16(file.effects.len() as u16);
    w.u16(file.missiles.len() as u16);
    for (label, list) in [
        ("item", &file.items),
        ("outfit", &file.outfits),
        ("effect", &file.effects),
        ("missile", &file.missiles),
    ] {
        for t in list {
            w.write_thing(t)
                .map_err(|e| format!("{} {}: {}", label, t.id, e))?;
        }
    }
    Ok(w.finish())
}

/// Dat signatures from ObjectBuilder `versions.xml` (newest version first per signature).
const SIGNATURE_VERSIONS: &[(u32, u32)] = &[
    (0x3DFF4B2A, 710),
    (0x411A6233, 730),
    (0x41BF619C, 740),
    (0x42F81973, 750),
    (0x437B2B8F, 755),
    (0x439D5A66, 772),
    (0x439D5A33, 770),
    (0x439D5A33, 760),
    (0x44CE4743, 780),
    (0x457D854E, 790),
    (0x459E7B73, 792),
    (0x467FD7E6, 800),
    (0x475D3747, 810),
    (0x47F60E37, 811),
    (0x486905AA, 820),
    (0x48DA1FB6, 830),
    (0x493D607A, 840),
    (0x49B7CC19, 841),
    (0x49C233C9, 842),
    (0x4A49C5EB, 850),
    (0x4A4CC0DC, 852),
    (0x4A4CC0DC, 850),
    (0x4AE97492, 853),
    (0x4AE97492, 850),
    (0x4B1E2CAA, 854),
    (0x4B0D46A9, 854),
    (0x4B28B89E, 854),
    (0x4B98FF53, 855),
    (0x4C28B721, 860),
    (0x4C2C7993, 860),
    (0x4C6A4CBC, 861),
    (0x4C973450, 862),
    (0x4CFE22C5, 870),
    (0x4D41979E, 871),
    (0x4DAD1A1A, 872),
    (0x4DBAA20B, 900),
    (0x4E12DAFF, 910),
    (0x4E807C08, 920),
    (0x4EE71DE5, 940),
    (0x4F0EEFBB, 944),
    (0x4F105168, 944),
    (0x4F16C0D7, 944),
    (0x4F3131CF, 944),
    (0x4F75B7AB, 950),
    (0x4F75B7AB, 946),
    (0x4F857F6C, 952),
    (0x4FA11252, 953),
    (0x4FD5956B, 954),
    (0x4FFA74CC, 960),
    (0x50226F9D, 961),
    (0x503CB933, 963),
    (0x5072A490, 970),
    (0x50C70674, 980),
    (0x50D1C5B6, 981),
    (0x512CAD09, 982),
    (0x51407B67, 983),
    (0x51641A1B, 985),
    (0x5170E904, 986),
    (0x51E3F8C3, 1010),
    (0x5236F129, 1020),
    (0x526A5068, 1021),
    (0x52A59036, 1030),
    (0x52AED581, 1031),
    (0x52D8D0A9, 1032),
    (0x52E74AB5, 1034),
    (0x52FDFC2C, 1035),
    (0x53159C7E, 1036),
    (0x531EA82E, 1037),
    (0x5333C199, 1038),
    (0x535A50AD, 1039),
    (0x5379984D, 1040),
    (0x5383504E, 1041),
    (0x53B6460E, 1050),
    (0x53C8CC17, 1051),
    (0x53E898BD, 1052),
    (0x53FAD76E, 1053),
    (0x540D3A47, 1054),
    (0x54128727, 1055),
    (0x542143B0, 1056),
    (0x542535F9, 1057),
    (0x542D12E7, 1058),
    (0x5434084B, 1059),
    (0x5448D9C7, 1061),
    (0x5448D9C7, 1060),
    (0x54622638, 1062),
    (0x546B502A, 1063),
    (0x547F05BE, 1064),
    (0x5481BB97, 1070),
    (0x334F, 1071),
    (0x3729, 1072),
    (0x374D, 1073),
    (0x375E, 1074),
    (0x3775, 1075),
    (0x37DF, 1076),
    (0x38DE, 1077),
    (0x3F26, 1090),
    (0x3F81, 1091),
    (0x4086, 1092),
    (0x40FF, 1093),
    (0x413F, 1093),
    (0x41E5, 1094),
    (0x41F3, 1095),
    (0x42A3, 1098),
    (0x4347, 1099),
    (0x4A10, 1286),
];

fn versions_for_signature(signature: u32) -> impl Iterator<Item = u32> + 'static {
    SIGNATURE_VERSIONS
        .iter()
        .filter(move |(sig, _)| *sig == signature)
        .map(|(_, version)| *version)
}

/// Fallback configs when signature lookup fails (newest parser behavior first).
const FALLBACK_VERSIONS: &[u32] = &[
    1286, 1098, 1057, 1050, 1010, 960, 900, 854, 780, 772, 760, 750, 740, 710,
];

fn push_config(configs: &mut Vec<DatParserConfig>, config: DatParserConfig) {
    if !configs.contains(&config) {
        configs.push(config);
    }
}

/// Build parser candidates: signature match + `.otfi` hints + extended-sprite retries.
fn parser_configs_for(path: &str, signature: u32) -> Vec<DatParserConfig> {
    let otfi = find_otfi(path);
    let mut configs = Vec::new();

    for version in versions_for_signature(signature) {
        push_config(
            &mut configs,
            config_for_version(version, otfi.as_ref(), false),
        );
        push_config(
            &mut configs,
            config_for_version(version, otfi.as_ref(), true),
        );
        // Custom clients often keep an old dat signature but use u32 sprite ids.
        let (def_ext, def_fd, def_fg) = version_defaults(version);
        if !def_ext {
            push_config(
                &mut configs,
                DatParserConfig {
                    version,
                    extended: true,
                    frame_durations: otfi.and_then(|o| o.frame_durations).unwrap_or(def_fd),
                    frame_groups: otfi.and_then(|o| o.frame_groups).unwrap_or(def_fg),
                    vli_attrs: false,
                },
            );
            push_config(
                &mut configs,
                DatParserConfig {
                    version,
                    extended: true,
                    frame_durations: otfi.and_then(|o| o.frame_durations).unwrap_or(def_fd),
                    frame_groups: otfi.and_then(|o| o.frame_groups).unwrap_or(def_fg),
                    vli_attrs: true,
                },
            );
        }
    }

    for &version in FALLBACK_VERSIONS {
        push_config(
            &mut configs,
            config_for_version(version, otfi.as_ref(), false),
        );
        let (def_ext, _, _) = version_defaults(version);
        if !def_ext {
            push_config(
                &mut configs,
                DatParserConfig {
                    version,
                    extended: true,
                    ..config_for_version(version, otfi.as_ref(), false)
                },
            );
        }
    }

    // Last resort: Tibia 11+ varint attribute ids (sprites stay u32 when extended).
    push_config(&mut configs, config_for_version(1286, otfi.as_ref(), true));

    configs
}

fn otfi_path_for_dat(dat_path: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(dat_path);
    let stem = path.file_stem()?.to_str()?;
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    Some(dir.join(format!("{stem}.otfi")))
}

/// Read Object Builder `.otfi` metadata beside a `.dat` file, if present.
pub fn find_otfi(dat_path: &str) -> Option<OtfiSettings> {
    let otfi_path = otfi_path_for_dat(dat_path)?;
    parse_otfi(&otfi_path).ok()
}

fn parse_otfi(path: &std::path::Path) -> Result<OtfiSettings, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut settings = OtfiSettings::default();
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let Some(parsed) = parse_bool(value) else {
            continue;
        };
        match key.as_str() {
            "extended" => settings.extended = Some(parsed),
            "transparency" => settings.transparency = Some(parsed),
            "frame-durations" => settings.frame_durations = Some(parsed),
            "frame-groups" => settings.frame_groups = Some(parsed),
            _ => {}
        }
    }
    Ok(settings)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" => Some(true),
        "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn try_parse_dat(data: &[u8], config: DatParserConfig) -> Result<DatFile, String> {
    DatReader::new(data, config).read_dat()
}

pub fn open_dat_auto(path: &str, force_version: Option<u32>) -> Result<DatFile, String> {
    // Read the file once; every detection attempt parses the same buffer.
    let data = std::fs::read(path).map_err(|e| format!("Failed to open DAT file: {}", e))?;
    let otfi = find_otfi(path);
    if let Some(v) = force_version {
        let config = config_for_version(v, otfi.as_ref(), false);
        if let Ok(dat) = try_parse_dat(&data, config) {
            return Ok(dat);
        }
        return try_parse_dat(&data, config_for_version(v, otfi.as_ref(), true))
            .map_err(|e| format!("DAT parse error (version {}): {}", v, e));
    }

    let signature = data
        .get(0..4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| "File too small to be a .dat file".to_string())?;
    let mut last_err = String::new();

    for config in parser_configs_for(path, signature) {
        match try_parse_dat(&data, config) {
            Ok(dat) => return Ok(dat),
            Err(e) => {
                last_err = format!(
                    "v{}{}{}{}{}: {}",
                    config.version,
                    if config.extended { " ext" } else { "" },
                    if config.frame_durations { " fd" } else { "" },
                    if config.frame_groups { " fg" } else { "" },
                    if config.vli_attrs { " varint" } else { "" },
                    e
                );
            }
        }
    }

    Err(format!(
        "Could not auto-detect .dat version (signature 0x{:X}); no known layout parses cleanly. Last error: {}",
        signature, last_err
    ))
}

// ---------- Sprite replacement (editor) ----------

/// Slot index inside one frame group's sprite index (same layout as `sprite_slot`).
#[allow(clippy::too_many_arguments)]
fn group_slot(g: &FrameGroup, frame: u32, pz: u32, py: u32, px: u32, layer: u32, ty: u32, tx: u32) -> usize {
    ((((((frame * g.pattern_z as u32 + pz) * g.pattern_y as u32 + py) * g.pattern_x as u32 + px)
        * g.layers as u32
        + layer)
        * g.height as u32
        + ty)
        * g.width as u32
        + tx) as usize
}

/// Changes a group's tile footprint, keeping every sprite that still fits at
/// its (frame, pattern, layer, tile) position and blanking the new tiles.
fn resize_group(g: &mut FrameGroup, new_w: u8, new_h: u8) {
    let old = g.clone();
    g.width = new_w;
    g.height = new_h;
    g.exact_size = if new_w > 1 || new_h > 1 {
        32 * new_w.max(new_h)
    } else {
        32
    };
    let mut index = vec![0u32; g.total() as usize];
    for f in 0..g.frames as u32 {
        for pz in 0..g.pattern_z as u32 {
            for py in 0..g.pattern_y as u32 {
                for px in 0..g.pattern_x as u32 {
                    for l in 0..g.layers as u32 {
                        for ty in 0..(new_h as u32).min(old.height as u32) {
                            for tx in 0..(new_w as u32).min(old.width as u32) {
                                let from = group_slot(&old, f, pz, py, px, l, ty, tx);
                                let to = group_slot(g, f, pz, py, px, l, ty, tx);
                                index[to] = old.sprite_index.get(from).copied().unwrap_or(0);
                            }
                        }
                    }
                }
            }
        }
    }
    g.sprite_index = index;
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceOutcome {
    pub thing: Thing,
    /// The thing's tile footprint was changed to match the image.
    pub resized: bool,
    /// Whether the image was treated as the whole spritesheet.
    pub whole_sheet: bool,
    /// Sprites overwritten in place (they were only used by this slot).
    pub replaced_in_place: u32,
    /// Sprites appended to the .spr (shared or empty slots got fresh ids).
    pub allocated: u32,
    pub sprite_count: u32,
}

/// Applies an RGBA image to a thing. An image the size of the thing's cell
/// (width×height tiles) replaces the cell at (frame, px, py, pz, layer); an
/// image the size of the whole spritesheet replaces every cell in sheet
/// layout; any other tile-aligned size first resizes the thing to that
/// footprint and then replaces the cell. Sprites used only by the affected slot
/// are overwritten in place; otherwise a new sprite id is allocated so other
/// things keep their appearance.
#[allow(clippy::too_many_arguments)]
pub fn replace_thing_sprites(
    dat: &mut DatFile,
    spr: &mut SprManager,
    spr_path: &str,
    cat: Category,
    id: u32,
    frame: u32,
    px: u32,
    py: u32,
    pz: u32,
    layer: u32,
    rgba: &[u8],
    w_px: u32,
    h_px: u32,
    transparent: bool,
) -> Result<ReplaceOutcome, String> {
    let tile = spr.sprite_size(spr_path)? as u32;
    if w_px == 0 || h_px == 0 || w_px % tile != 0 || h_px % tile != 0 {
        return Err(format!(
            "image is {}×{} px; it must be a multiple of {}×{}",
            w_px, h_px, tile, tile
        ));
    }
    if rgba.len() != (w_px * h_px * 4) as usize {
        return Err("image buffer size mismatch".to_string());
    }
    let tw = w_px / tile;
    let th = h_px / tile;
    if tw > 255 || th > 255 {
        return Err("image is too large for a thing footprint".to_string());
    }

    let usage = dat.sprite_usage();
    let cfg = dat.config;
    let thing = dat
        .thing_mut(cat, id)
        .ok_or_else(|| format!("unknown thing id {}", id))?;
    let (gi, local_frame) =
        merged_frame_to_group(thing, frame).ok_or_else(|| format!("frame {} out of range", frame))?;
    let mut candidate = thing.clone();
    let g = &mut candidate.groups[gi];
    if px >= g.pattern_x as u32 || py >= g.pattern_y as u32 || pz >= g.pattern_z as u32 || layer >= g.layers as u32 {
        return Err("pattern or layer out of range".to_string());
    }

    // Cells to fill: (frame, px, py, pz, layer, image x origin, image y origin).
    let mut cells: Vec<(u32, u32, u32, u32, u32, u32, u32)> = Vec::new();
    let cell_w = g.width as u32 * tile;
    let cell_h = g.height as u32 * tile;
    let sheet_w = g.pattern_x as u32 * g.layers as u32 * cell_w;
    let sheet_h = g.pattern_y as u32 * g.frames as u32 * g.pattern_z as u32 * cell_h;
    let mut resized = false;
    let mut whole_sheet = false;
    if tw == g.width as u32 && th == g.height as u32 {
        cells.push((local_frame, px, py, pz, layer, 0, 0));
    } else if w_px == sheet_w && h_px == sheet_h {
        whole_sheet = true;
        for f in 0..g.frames as u32 {
            for z in 0..g.pattern_z as u32 {
                for y in 0..g.pattern_y as u32 {
                    for x in 0..g.pattern_x as u32 {
                        for l in 0..g.layers as u32 {
                            let ox = (x * g.layers as u32 + l) * cell_w;
                            let oy = ((z * g.pattern_y as u32 + y) * g.frames as u32 + f) * cell_h;
                            cells.push((f, x, y, z, l, ox, oy));
                        }
                    }
                }
            }
        }
    } else {
        resize_group(g, tw as u8, th as u8);
        resized = true;
        cells.push((local_frame, px, py, pz, layer, 0, 0));
    }
    validate_thing(&candidate, &cfg)?;
    let g = &mut candidate.groups[gi];

    let mut replaced_in_place = 0u32;
    let mut allocated = 0u32;
    let tile_us = tile as usize;
    let mut tile_buf = vec![0u8; tile_us * tile_us * 4];
    for (f, x, y, z, l, ox, oy) in cells {
        for r in 0..g.height as u32 {
            for c in 0..g.width as u32 {
                // Tile (0,0) of the sprite index is the bottom-right corner.
                let tx = g.width as u32 - 1 - c;
                let ty = g.height as u32 - 1 - r;
                let slot = group_slot(g, f, z, y, x, l, ty, tx);
                let img_x = (ox + c * tile) as usize;
                let img_y = (oy + r * tile) as usize;
                for row in 0..tile_us {
                    let src = ((img_y + row) * w_px as usize + img_x) * 4;
                    let dst = row * tile_us * 4;
                    tile_buf[dst..dst + tile_us * 4].copy_from_slice(&rgba[src..src + tile_us * 4]);
                }
                let compressed = crate::spr::compress_rgba(&tile_buf, tile_us, transparent);
                let old = g.sprite_index[slot];
                let new_id = if compressed.is_empty() {
                    0
                } else if old != 0 && usage.get(&old).copied().unwrap_or(0) == 1 {
                    spr.set_sprite(spr_path, old, compressed)?;
                    replaced_in_place += 1;
                    old
                } else {
                    allocated += 1;
                    spr.add_sprite(spr_path, compressed)?
                };
                g.sprite_index[slot] = new_id;
            }
        }
    }

    merge_groups(&mut candidate);
    *thing = candidate.clone();
    dat.dirty = true;
    let sprite_count = spr.info(spr_path)?.sprite_count;
    Ok(ReplaceOutcome {
        thing: candidate,
        resized,
        whole_sheet,
        replaced_in_place,
        allocated,
        sprite_count,
    })
}

// ---------- Composition ----------

const TILE: usize = SPRITE_SIZE; // 32 (classic default; HD files use the reader's sprite_size)

fn sprite_slot(
    t: &Thing,
    frame: u32,
    pz: u32,
    py: u32,
    px: u32,
    layer: u32,
    ty: u32,
    tx: u32,
) -> usize {
    let w = t.width as u32;
    let h = t.height as u32;
    ((((((frame * t.pattern_z as u32 + pz) * t.pattern_y as u32 + py) * t.pattern_x as u32 + px)
        * t.layers as u32
        + layer)
        * h
        + ty)
        * w
        + tx) as usize
}

fn blend_tile(
    canvas: &mut [u8],
    canvas_w: usize,
    dst_x: usize,
    dst_y: usize,
    tile: &[u8],
    tile_size: usize,
) {
    for y in 0..tile_size {
        for x in 0..tile_size {
            let s = (y * tile_size + x) * 4;
            let sa = tile[s + 3] as u32;
            if sa == 0 {
                continue;
            }
            let d = ((dst_y + y) * canvas_w + dst_x + x) * 4;
            if sa == 255 {
                canvas[d..d + 4].copy_from_slice(&tile[s..s + 4]);
            } else {
                let da = canvas[d + 3] as u32;
                let out_a = sa + da * (255 - sa) / 255;
                for c in 0..3 {
                    let sc = tile[s + c] as u32;
                    let dc = canvas[d + c] as u32;
                    canvas[d + c] = if out_a == 0 {
                        0
                    } else {
                        ((sc * sa + dc * da * (255 - sa) / 255) / out_a) as u8
                    };
                }
                canvas[d + 3] = out_a as u8;
            }
        }
    }
}

pub struct ThingRender {
    pub width_px: u32,
    pub height_px: u32,
    pub rgba: Vec<u8>,
}

/// Which layers a cell renders: a specific one, or the blended default —
/// outfits blend only layer 0 (layer 1 is the colorization template).
fn cell_layers(t: &Thing, layer: Option<u32>) -> Vec<u32> {
    match layer {
        Some(l) => vec![l],
        None if t.is_outfit => vec![0],
        None => (0..t.layers as u32).collect(),
    }
}

/// Pattern-Y indices a cell blends, bottom-up. Outfits use the Y axis for
/// addons (index 0 = base outfit, 1 = first addon, 2 = second addon), so an
/// `addons` bitmask (1 | 2) stacks the selected addon overlays on top of `py`.
/// Non-outfits render just `py`.
fn cell_pattern_ys(t: &Thing, py: u32, addons: u32) -> Vec<u32> {
    let mut pys = vec![py];
    if t.is_outfit {
        for (bit, addon_py) in [(1u32, 1u32), (2, 2)] {
            if addons & bit != 0 && addon_py < t.pattern_y as u32 && addon_py != py {
                pys.push(addon_py);
            }
        }
    }
    pys
}

/// Sprite ids one cell needs (skips empty slots).
fn cell_sprite_ids(
    t: &Thing,
    frame: u32,
    px: u32,
    py: u32,
    pz: u32,
    layer: Option<u32>,
    addons: u32,
    out: &mut Vec<u32>,
) {
    for &p in &cell_pattern_ys(t, py, addons) {
        for &l in &cell_layers(t, layer) {
            for ty in 0..t.height as u32 {
                for tx in 0..t.width as u32 {
                    if let Some(&sid) = t
                        .sprite_index
                        .get(sprite_slot(t, frame, pz, p, px, l, ty, tx))
                    {
                        if sid != 0 {
                            out.push(sid);
                        }
                    }
                }
            }
        }
    }
}

/// Composes one "cell" of a thing from already-decoded sprites. Tile (0,0) in
/// the sprite index is the bottom-right corner, matching the client's draw order.
pub fn compose_from_decoded(
    decoded: &HashMap<u32, Vec<u8>>,
    t: &Thing,
    frame: u32,
    px: u32,
    py: u32,
    pz: u32,
    layer: Option<u32>,
    addons: u32,
    tile: usize,
) -> ThingRender {
    let w = t.width as usize;
    let h = t.height as usize;
    let canvas_w = w * tile;
    let canvas_h = h * tile;
    let mut canvas = vec![0u8; canvas_w * canvas_h * 4];

    for &p in &cell_pattern_ys(t, py, addons) {
        for &l in &cell_layers(t, layer) {
            for ty in 0..h as u32 {
                for tx in 0..w as u32 {
                    let slot = sprite_slot(t, frame, pz, p, px, l, ty, tx);
                    let Some(&sid) = t.sprite_index.get(slot) else {
                        continue;
                    };
                    if sid == 0 {
                        continue;
                    }
                    let Some(tile_px) = decoded.get(&sid) else {
                        continue;
                    };
                    debug_assert_eq!(tile_px.len(), tile * tile * 4);
                    let dst_x = (w - 1 - tx as usize) * tile;
                    let dst_y = (h - 1 - ty as usize) * tile;
                    blend_tile(&mut canvas, canvas_w, dst_x, dst_y, tile_px, tile);
                }
            }
        }
    }

    ThingRender {
        width_px: canvas_w as u32,
        height_px: canvas_h as u32,
        rgba: canvas,
    }
}

/// Sprite edge length for a file (32 classic, 64 HD), used to size the compose
/// canvas and per-tile decode so HD sprites are not truncated to 32x32.
fn tile_size(spr: &SprManager, spr_path: &str) -> usize {
    spr.sprite_size(spr_path).unwrap_or(TILE)
}

fn read_decoded(
    spr: &SprManager,
    spr_path: &str,
    ids: &[u32],
    transparent: bool,
) -> Result<HashMap<u32, Vec<u8>>, String> {
    use rayon::prelude::*;
    let ts = tile_size(spr, spr_path);
    let sprites = spr.read_sprites_raw(spr_path, ids)?;
    Ok(sprites
        .into_par_iter()
        .filter(|s| !s.is_empty)
        .map(|s| (s.id, decompress_to_rgba_sized(&s.compressed_pixels, transparent, ts)))
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub fn compose_thing_cell(
    spr: &SprManager,
    spr_path: &str,
    t: &Thing,
    frame: u32,
    px: u32,
    py: u32,
    pz: u32,
    layer: Option<u32>,
    addons: u32,
    transparent: bool,
) -> Result<ThingRender, String> {
    let mut ids = Vec::new();
    cell_sprite_ids(t, frame, px, py, pz, layer, addons, &mut ids);
    let decoded = read_decoded(spr, spr_path, &ids, transparent)?;
    let tile = tile_size(spr, spr_path);
    Ok(compose_from_decoded(
        &decoded, t, frame, px, py, pz, layer, addons, tile,
    ))
}

/// Nearest-neighbor blit of `src` into `dst`, scaled to fit and centered in a
/// `cell`×`cell` square whose top-left corner is at (cell_x, 0).
fn blit_scaled_into_cell(
    dst: &mut [u8],
    dst_w: usize,
    cell_x: usize,
    cell: usize,
    src: &ThingRender,
) {
    let sw = src.width_px as usize;
    let sh = src.height_px as usize;
    if sw == 0 || sh == 0 {
        return;
    }
    let scale = (cell as f32 / sw as f32).min(cell as f32 / sh as f32);
    let tw = ((sw as f32 * scale) as usize).clamp(1, cell);
    let th = ((sh as f32 * scale) as usize).clamp(1, cell);
    let ox = cell_x + (cell - tw) / 2;
    let oy = (cell - th) / 2;

    for y in 0..th {
        let sy = y * sh / th;
        for x in 0..tw {
            let sx = x * sw / tw;
            let s = (sy * sw + sx) * 4;
            let d = ((oy + y) * dst_w + ox + x) * 4;
            dst[d..d + 4].copy_from_slice(&src.rgba[s..s + 4]);
        }
    }
}

/// Composes a horizontal strip of thing previews, one `cell`×`cell` square per
/// thing, in the given order. One request per grid row instead of per thing.
#[allow(clippy::too_many_arguments)]
pub fn compose_things_row(
    spr: &SprManager,
    spr_path: &str,
    things: &[&Thing],
    cell: u32,
    global_frame: u32,
    animate_enabled: bool,
    addons: u32,
    transparent: bool,
) -> Result<ThingRender, String> {
    use rayon::prelude::*;

    let cell = cell as usize;
    let mut all_ids = Vec::new();
    for t in things {
        let frame = preview_frame(t, global_frame, animate_enabled);
        let (_, px, py, pz) = preview_pattern(t);
        cell_sprite_ids(t, frame, px, py, pz, None, addons, &mut all_ids);
    }
    let decoded = read_decoded(spr, spr_path, &all_ids, transparent)?;
    let tile = tile_size(spr, spr_path);

    let renders: Vec<ThingRender> = things
        .par_iter()
        .map(|t| {
            let frame = preview_frame(t, global_frame, animate_enabled);
            let (_, px, py, pz) = preview_pattern(t);
            compose_from_decoded(&decoded, t, frame, px, py, pz, None, addons, tile)
        })
        .collect();

    let row_w = cell * things.len().max(1);
    let mut row = vec![0u8; row_w * cell * 4];
    for (i, render) in renders.iter().enumerate() {
        blit_scaled_into_cell(&mut row, row_w, i * cell, cell, render);
    }

    Ok(ThingRender {
        width_px: row_w as u32,
        height_px: cell as u32,
        rgba: row,
    })
}

/// Whether this thing should cycle animation frames in previews.
pub fn thing_animates(t: &Thing, animate_enabled: bool) -> bool {
    t.frames > 1 && animate_enabled
}

pub fn thing_animate_always(t: &Thing) -> bool {
    t.props.iter().any(|p| p.name == "animateAlways")
}

/// Frame index for a preview cell given a global animation tick.
pub fn preview_frame(t: &Thing, global_frame: u32, animate_enabled: bool) -> u32 {
    if thing_animates(t, animate_enabled) {
        global_frame % t.frames.max(1) as u32
    } else {
        0
    }
}

/// Default preview cell: first frame, pattern (0,0,0) — except outfits, which
/// face south (pattern_x index 2) when available.
pub fn preview_pattern(t: &Thing) -> (u32, u32, u32, u32) {
    let px = if t.is_outfit && t.pattern_x >= 3 {
        2
    } else {
        0
    };
    (0, px, 0, 0)
}

/// Full spritesheet matching OTClient / Object Builder layout:
/// columns = pattern_x × layers (directions/addons left-to-right),
/// rows = pattern_y × frames × pattern_z (animation frames top-to-bottom).
pub fn compose_thing_sheet(
    spr: &SprManager,
    spr_path: &str,
    t: &Thing,
    transparent: bool,
) -> Result<ThingRender, String> {
    use rayon::prelude::*;

    let tile = tile_size(spr, spr_path);
    let cell_w = t.width as usize * tile;
    let cell_h = t.height as usize * tile;
    let cols = t.pattern_x as usize * t.layers as usize;
    let rows = t.pattern_y as usize * t.frames as usize * t.pattern_z as usize;
    let sheet_w = cols * cell_w;
    let sheet_h = rows * cell_h;
    if sheet_w * sheet_h > 64 * 1024 * 1024 {
        return Err("Spritesheet would be too large".to_string());
    }

    // The sheet covers every frame/pattern/layer combination, i.e. the whole
    // sprite index — read and decode it in one pass instead of once per cell
    // (cells share many sprites, and each read hits the file).
    let ids: Vec<u32> = t
        .sprite_index
        .iter()
        .copied()
        .filter(|&sid| sid != 0)
        .collect();
    let decoded = read_decoded(spr, spr_path, &ids, transparent)?;

    let mut cells: Vec<(u32, u32, u32, u32, u32)> = Vec::with_capacity(rows * cols);
    for pz in 0..t.pattern_z as u32 {
        for py in 0..t.pattern_y as u32 {
            for px in 0..t.pattern_x as u32 {
                for l in 0..t.layers as u32 {
                    for frame in 0..t.frames as u32 {
                        cells.push((pz, py, px, l, frame));
                    }
                }
            }
        }
    }

    // Cells are independent (each blends its own canvas from `decoded`), so
    // compose them in parallel and blit sequentially after.
    let rendered: Vec<(usize, usize, ThingRender)> = cells
        .into_par_iter()
        .map(|(pz, py, px, l, frame)| {
            let cell = compose_from_decoded(&decoded, t, frame, px, py, pz, Some(l), 0, tile);
            let ox = (px as usize * t.layers as usize + l as usize) * cell_w;
            let oy = ((pz as usize * t.pattern_y as usize + py as usize) * t.frames as usize
                + frame as usize)
                * cell_h;
            (ox, oy, cell)
        })
        .collect();

    let mut sheet = vec![0u8; sheet_w * sheet_h * 4];
    for (ox, oy, cell) in &rendered {
        for y in 0..cell_h {
            let src = y * cell_w * 4;
            let dst = ((oy + y) * sheet_w + ox) * 4;
            sheet[dst..dst + cell_w * 4].copy_from_slice(&cell.rgba[src..src + cell_w * 4]);
        }
    }

    Ok(ThingRender {
        width_px: sheet_w as u32,
        height_px: sheet_h as u32,
        rgba: sheet,
    })
}

/// How each thing's sheet is placed within its grid cell along one axis.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

impl Align {
    pub fn parse(s: &str) -> Align {
        match s {
            "center" => Align::Center,
            "end" => Align::End,
            _ => Align::Start,
        }
    }

    /// Offset of a `size`-wide item inside a `cell`-wide slot.
    fn offset(self, cell: usize, size: usize) -> usize {
        match self {
            Align::Start => 0,
            Align::Center => (cell.saturating_sub(size)) / 2,
            Align::End => cell.saturating_sub(size),
        }
    }
}

/// Layout options for combining several things into one spritesheet.
pub struct SheetLayout {
    /// Number of columns; sheets flow left-to-right, top-to-bottom (row-major).
    /// 1 = vertical stack, `things.len()` = single horizontal row.
    pub columns: usize,
    /// Transparent pixels of blank padding between adjacent cells.
    pub spacing: usize,
    /// Alignment of each sheet within its (possibly larger) grid cell.
    pub align: Align,
}

/// Combines several things into a single spritesheet, arranging each thing's own
/// full sheet (see [`compose_thing_sheet`]) into a grid. Column widths and row
/// heights size to the largest sheet they contain, so sheets of differing sizes
/// stay aligned; each sheet is positioned within its cell per [`SheetLayout`].
pub fn compose_things_sheet(
    spr: &SprManager,
    spr_path: &str,
    things: &[&Thing],
    transparent: bool,
    layout: &SheetLayout,
) -> Result<ThingRender, String> {
    use rayon::prelude::*;

    if things.is_empty() {
        return Err("Nothing to export".to_string());
    }

    let sheets: Vec<ThingRender> = things
        .par_iter()
        .map(|t| compose_thing_sheet(spr, spr_path, t, transparent))
        .collect::<Result<_, _>>()?;

    let n = sheets.len();
    let cols = layout.columns.clamp(1, n);
    let rows = n.div_ceil(cols);
    let gap = layout.spacing;

    // Per-column widths and per-row heights sized to the largest sheet in each.
    let mut col_w = vec![0usize; cols];
    let mut row_h = vec![0usize; rows];
    for (i, s) in sheets.iter().enumerate() {
        let c = i % cols;
        let r = i / cols;
        col_w[c] = col_w[c].max(s.width_px as usize);
        row_h[r] = row_h[r].max(s.height_px as usize);
    }

    // Prefix offsets (including inter-cell spacing) for each column and row.
    let mut col_x = vec![0usize; cols];
    for c in 1..cols {
        col_x[c] = col_x[c - 1] + col_w[c - 1] + gap;
    }
    let mut row_y = vec![0usize; rows];
    for r in 1..rows {
        row_y[r] = row_y[r - 1] + row_h[r - 1] + gap;
    }

    let total_w = col_w.iter().sum::<usize>() + gap * cols.saturating_sub(1);
    let total_h = row_h.iter().sum::<usize>() + gap * rows.saturating_sub(1);
    if total_w * total_h > 64 * 1024 * 1024 {
        return Err("Combined spritesheet would be too large".to_string());
    }

    let mut out = vec![0u8; total_w * total_h * 4];
    for (i, s) in sheets.iter().enumerate() {
        let c = i % cols;
        let r = i / cols;
        let sw = s.width_px as usize;
        let sh = s.height_px as usize;
        let ox = col_x[c] + layout.align.offset(col_w[c], sw);
        let oy = row_y[r] + layout.align.offset(row_h[r], sh);
        for y in 0..sh {
            let src = y * sw * 4;
            let dst = ((oy + y) * total_w + ox) * 4;
            out[dst..dst + sw * 4].copy_from_slice(&s.rgba[src..src + sw * 4]);
        }
    }

    Ok(ThingRender {
        width_px: total_w as u32,
        height_px: total_h as u32,
        rgba: out,
    })
}

/// Composes every animation frame into an animated GIF. `px` selects the
/// outfit direction (0=N, 1=E, 2=S, 3=W); callers pass 0 for things without
/// directional patterns. When `all_dirs` is set, `px` is ignored and every
/// frame is a horizontal strip of all pattern_x directions (N, E, S, W) so an
/// outfit's walking animation is exported for each direction in one file.
/// When `skip_first_frame` is set, frame 0 (the outfit's standing pose) is
/// left out so the GIF loops over just the walking frames.
#[allow(clippy::too_many_arguments)]
pub fn compose_thing_gif(
    spr: &SprManager,
    spr_path: &str,
    t: &Thing,
    px: u32,
    py: u32,
    pz: u32,
    addons: u32,
    transparent: bool,
    delay_ms: u32,
    skip_first_frame: bool,
    all_dirs: bool,
) -> Result<Vec<u8>, String> {
    if t.frames <= 1 {
        return Err("This item has no animation to export".to_string());
    }
    let start = if skip_first_frame { 1 } else { 0 };
    let dirs: Vec<u32> = if all_dirs {
        (0..t.pattern_x.max(1) as u32).collect()
    } else {
        vec![px]
    };

    let mut ids = Vec::new();
    for frame in start..t.frames as u32 {
        for &d in &dirs {
            cell_sprite_ids(t, frame, d, py, pz, None, addons, &mut ids);
        }
    }
    let decoded = read_decoded(spr, spr_path, &ids, transparent)?;
    let tile = tile_size(spr, spr_path);
    let renders: Vec<ThingRender> = (start..t.frames as u32)
        .map(|frame| {
            let cells: Vec<ThingRender> = dirs
                .iter()
                .map(|&d| compose_from_decoded(&decoded, t, frame, d, py, pz, None, addons, tile))
                .collect();
            stitch_horizontal(cells)
        })
        .collect();
    encode_gif(&renders, delay_ms)
}

/// Places same-sized renders side by side, left to right, at 1:1 scale.
fn stitch_horizontal(mut cells: Vec<ThingRender>) -> ThingRender {
    if cells.len() <= 1 {
        return cells.pop().unwrap_or(ThingRender {
            width_px: 0,
            height_px: 0,
            rgba: Vec::new(),
        });
    }
    let (cw, ch) = (cells[0].width_px as usize, cells[0].height_px as usize);
    let out_w = cw * cells.len();
    let mut rgba = vec![0u8; out_w * ch * 4];
    for (i, cell) in cells.iter().enumerate() {
        for y in 0..ch {
            let src = y * cw * 4;
            let dst = (y * out_w + i * cw) * 4;
            rgba[dst..dst + cw * 4].copy_from_slice(&cell.rgba[src..src + cw * 4]);
        }
    }
    ThingRender {
        width_px: out_w as u32,
        height_px: ch as u32,
        rgba,
    }
}

/// Encodes a sequence of same-sized RGBA renders as an animated, looping GIF.
fn encode_gif(renders: &[ThingRender], delay_ms: u32) -> Result<Vec<u8>, String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};
    use std::time::Duration;

    let Some(first) = renders.first() else {
        return Err("No frames to encode".to_string());
    };
    let (w, h) = (first.width_px, first.height_px);

    let mut buf = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut buf);
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|e| format!("GIF encode failed: {e}"))?;
        for r in renders {
            if r.width_px != w || r.height_px != h {
                return Err("Frame size mismatch while building GIF".to_string());
            }
            let img = RgbaImage::from_raw(w, h, r.rgba.clone())
                .ok_or_else(|| "Failed to build GIF frame".to_string())?;
            let delay = Delay::from_saturating_duration(Duration::from_millis(delay_ms as u64));
            let frame = Frame::from_parts(img, 0, 0, delay);
            encoder
                .encode_frame(frame)
                .map_err(|e| format!("GIF encode failed: {e}"))?;
        }
    }
    Ok(buf)
}

pub fn encode_png(render: &ThingRender) -> Result<Vec<u8>, String> {
    use image::codecs::png::PngEncoder;
    use image::ImageEncoder;
    let expected = render.width_px as usize * render.height_px as usize * 4;
    if render.rgba.len() != expected {
        return Err("Failed to build image".to_string());
    }
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            &render.rgba,
            render.width_px,
            render.height_px,
            image::ColorType::Rgba8,
        )
        .map_err(|e| format!("PNG encode failed: {}", e))?;
    Ok(out)
}

// ---------- Manager ----------

pub struct DatManager {
    files: HashMap<String, DatFile>,
}

impl DatManager {
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    pub fn open_file(
        &mut self,
        path: String,
        force_version: Option<u32>,
    ) -> Result<DatInfo, String> {
        let dat = open_dat_auto(&path, force_version)?;
        let info = dat.info.clone();
        self.files.insert(path, dat);
        Ok(info)
    }

    pub fn close_file(&mut self, path: &str) {
        self.files.remove(path);
    }

    pub fn file(&self, path: &str) -> Result<&DatFile, String> {
        self.files
            .get(path)
            .ok_or_else(|| format!("DAT file not open: {}", path))
    }

    pub fn file_mut(&mut self, path: &str) -> Result<&mut DatFile, String> {
        self.files
            .get_mut(path)
            .ok_or_else(|| format!("DAT file not open: {}", path))
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.files.get(path).map_or(false, |f| f.dirty)
    }

    /// Writes the in-memory file back to `path` (atomically via a temp file)
    /// and clears its dirty flag.
    pub fn save(&mut self, path: &str) -> Result<(), String> {
        let file = self.file_mut(path)?;
        let bytes = write_dat(file)?;
        write_atomic(path, &bytes)?;
        file.dirty = false;
        Ok(())
    }
}

/// Writes `bytes` to a sibling temp file and renames it over `path`, so a
/// failed write never leaves a truncated client file behind.
pub fn write_atomic(path: &str, bytes: &[u8]) -> Result<(), String> {
    let target = std::path::Path::new(path);
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid path: {}", path))?;
    let tmp = target.with_file_name(format!(".{}.sprx-tmp", name));
    std::fs::write(&tmp, bytes).map_err(|e| format!("Failed to write {}: {}", tmp.display(), e))?;
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to replace {}: {}", path, e));
    }
    Ok(())
}

pub type DatManagerState = Arc<RwLock<DatManager>>;
