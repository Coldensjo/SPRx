// Adapted from SpriteForge's spr_manager.rs, with automatic detection of the
// sprite-count width (u16 legacy vs u32 extended) so any client version opens
// without asking the user.
//
// The whole .spr file is read into memory at open time (like DatReader):
// sprite extraction becomes bounds-checked slicing instead of seek+read
// syscalls, and read paths take &self so concurrent protocol requests can
// share the manager behind a RwLock.

use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub const SPRITE_SIZE: usize = 32;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SprInfo {
    pub signature: u32,
    pub sprite_count: u32,
    pub extended: bool,
    pub file_size: u64,
    /// Edge length of each sprite in pixels (32 for classic Tibia, 64 for HD).
    pub sprite_size: u32,
}

#[derive(Debug, Clone)]
pub struct SpriteData {
    pub id: u32,
    pub is_empty: bool,
    pub compressed_pixels: Vec<u8>,
}

pub struct SprFileReader {
    data: Vec<u8>,
    info: SprInfo,
    header_size: usize,
    sprite_size: usize,
    /// Number of sprites in the original file (the address table on disk).
    original_count: u32,
    /// In-memory edits: sprite id -> compressed pixel run (empty = blank sprite).
    /// Ids above `original_count` are newly allocated sprites.
    overlay: HashMap<u32, Vec<u8>>,
}

/// Sprite edge length. Every supported client (classic Tibia, Realera, Realesta,
/// Miracle, Midhem) stores 32x32 sprites, so this is always 32.
///
/// NOTE: an earlier RLE-probe heuristic tried to auto-detect 64x64 "HD" sprites,
/// but the .spr RLE has no reliable in-band signal for pixel width — a non-
/// transparency (RGB) sprite makes the colored-run stride ambiguous, so the walk
/// desyncs and massively over-counts, mis-flagging normal 32x32 clients (e.g.
/// Tibia 1098) as 64x64 and combing every sprite. If a true HD client ever needs
/// 64x64, drive it from the sibling .otfi `sprite-size:` field (which is known
/// and unambiguous), not from probing the RLE.
fn detect_sprite_size(_data: &[u8], _header_size: usize, _count: u32) -> usize {
    SPRITE_SIZE
}

/// Scores a candidate header layout by checking how many of the first address
/// table entries are plausible (zero, or pointing past the table and inside the file).
fn score_layout(data: &[u8], header_size: usize, count: u32) -> Option<f64> {
    if count == 0 {
        return None;
    }
    let file_len = data.len() as u64;
    let table_end = header_size as u64 + count as u64 * 4;
    if table_end > file_len {
        return None;
    }
    let sample = count.min(2048) as usize;
    let table = data.get(header_size..header_size + sample * 4)?;

    let mut valid = 0usize;
    for entry in table.chunks_exact(4) {
        let addr = u32::from_le_bytes(entry.try_into().unwrap()) as u64;
        if addr == 0 || (addr >= table_end && addr + 5 <= file_len) {
            valid += 1;
        }
    }
    Some(valid as f64 / sample as f64)
}

impl SprFileReader {
    pub fn open(path: &str, force_extended: Option<bool>) -> Result<Self, String> {
        let data = std::fs::read(path).map_err(|e| format!("Failed to open SPR file: {}", e))?;
        if data.len() < 8 {
            return Err("File too small to be a valid .spr file".to_string());
        }

        let signature = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let count16 = u16::from_le_bytes(data[4..6].try_into().unwrap()) as u32;
        let count32 = u32::from_le_bytes(data[4..8].try_into().unwrap());

        let extended = match force_extended {
            Some(v) => v,
            None => {
                let s16 = score_layout(&data, 6, count16);
                let s32 = score_layout(&data, 8, count32);
                match (s16, s32) {
                    (Some(a), Some(b)) => b > a,
                    (Some(_), None) => false,
                    (None, Some(_)) => true,
                    (None, None) => {
                        return Err("File does not look like a valid .spr file".to_string())
                    }
                }
            }
        };

        let (sprite_count, header_size) = if extended {
            (count32, 8usize)
        } else {
            (count16, 6usize)
        };
        if sprite_count == 0 {
            return Err("SPR file contains no sprites".to_string());
        }

        let file_size = data.len() as u64;
        let sprite_size = detect_sprite_size(&data, header_size, sprite_count);
        Ok(Self {
            data,
            info: SprInfo {
                signature,
                sprite_count,
                extended,
                file_size,
                sprite_size: sprite_size as u32,
            },
            header_size,
            sprite_size,
            original_count: sprite_count,
            overlay: HashMap::new(),
        })
    }

    pub fn sprite_size(&self) -> usize {
        self.sprite_size
    }

    pub fn get_info(&self) -> &SprInfo {
        &self.info
    }

    pub fn is_dirty(&self) -> bool {
        !self.overlay.is_empty()
    }

    /// One byte per sprite id (1..=count): 1 if the sprite has pixel data, 0 if empty.
    pub fn read_flags(&self) -> Result<Vec<u8>, String> {
        let count = self.info.sprite_count as usize;
        let mut flags = vec![0u8; count];
        let table = self.data.get(self.header_size..).unwrap_or(&[]);
        for (flag, entry) in flags.iter_mut().zip(table.chunks_exact(4)) {
            let addr = u32::from_le_bytes(entry.try_into().unwrap());
            *flag = (addr != 0) as u8;
        }
        for (&id, pixels) in &self.overlay {
            if let Some(flag) = flags.get_mut(id as usize - 1) {
                *flag = (!pixels.is_empty()) as u8;
            }
        }
        Ok(flags)
    }

    /// Address-table entry of an original sprite (0 = empty), or None when the
    /// id is beyond the on-disk table.
    fn original_addr(&self, id: u32) -> Option<usize> {
        if id == 0 || id > self.original_count {
            return None;
        }
        let off = self.header_size + (id as usize - 1) * 4;
        self.data
            .get(off..off + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
    }

    /// Byte range of the whole on-disk blob at `addr` (3 color-key bytes, u16
    /// length, pixel run), or None when the entry is malformed/truncated.
    fn blob_range(&self, addr: usize) -> Option<std::ops::Range<usize>> {
        if addr == 0 {
            return None;
        }
        let length = u16::from_le_bytes(self.data.get(addr + 3..addr + 5)?.try_into().unwrap()) as usize;
        let end = addr + 5 + length;
        if end > self.data.len() {
            return None;
        }
        // A zero-length run is a legitimate (blank) entry some files carry;
        // it is kept on write so the file round-trips.
        Some(addr..end)
    }

    /// Extracts one sprite's compressed pixel run by slicing the in-memory
    /// file (or the edit overlay). Malformed entries (address or length out
    /// of bounds) come back empty, matching the old reader's skip-on-truncation
    /// behavior.
    fn sprite_data(&self, id: u32) -> SpriteData {
        let empty = SpriteData {
            id,
            is_empty: true,
            compressed_pixels: Vec::new(),
        };
        if let Some(pixels) = self.overlay.get(&id) {
            if pixels.is_empty() {
                return empty;
            }
            return SpriteData {
                id,
                is_empty: false,
                compressed_pixels: pixels.clone(),
            };
        }
        let Some(addr) = self.original_addr(id) else {
            return empty;
        };
        // addr points at 3 color-key bytes, then a u16 data length, then the data.
        match self.blob_range(addr) {
            Some(range) if range.len() > 5 => SpriteData {
                id,
                is_empty: false,
                compressed_pixels: self.data[range.start + 5..range.end].to_vec(),
            },
            _ => empty,
        }
    }

    /// Replaces a sprite's pixel run in memory (empty = blank sprite).
    pub fn set_sprite(&mut self, id: u32, compressed: Vec<u8>) -> Result<(), String> {
        if id == 0 || id > self.info.sprite_count {
            return Err(format!("sprite id {} is out of range", id));
        }
        if compressed.len() > 0xFFFF {
            return Err("compressed sprite exceeds 64 KiB".to_string());
        }
        self.overlay.insert(id, compressed);
        Ok(())
    }

    /// Appends a new sprite and returns its id.
    pub fn add_sprite(&mut self, compressed: Vec<u8>) -> Result<u32, String> {
        let limit = if self.info.extended { u32::MAX - 1 } else { 0xFFFE };
        if self.info.sprite_count >= limit {
            return Err("sprite table is full for this file format".to_string());
        }
        if compressed.len() > 0xFFFF {
            return Err("compressed sprite exceeds 64 KiB".to_string());
        }
        let id = self.info.sprite_count + 1;
        self.info.sprite_count = id;
        self.overlay.insert(id, compressed);
        Ok(id)
    }

    /// Serializes the file with edits applied. Every untouched sprite keeps its
    /// original bytes and relative order (shared blobs stay shared); only the
    /// data of replaced sprites is dropped, and new data is appended at the end.
    /// A file with no edits reproduces itself byte-for-byte.
    pub fn write_bytes(&self) -> Result<Vec<u8>, String> {
        let count = self.info.sprite_count;
        if !self.info.extended && count > 0xFFFE {
            return Err("sprite count exceeds the 16-bit .spr header".to_string());
        }
        let data_start = self.header_size + count as usize * 4;

        // Original blobs still referenced by an unedited id, in file order.
        let mut kept: Vec<usize> = (1..=self.original_count)
            .filter(|id| !self.overlay.contains_key(id))
            .filter_map(|id| self.original_addr(id))
            .filter(|&addr| self.blob_range(addr).is_some())
            .collect();
        kept.sort_unstable();
        kept.dedup();

        let mut new_addr: HashMap<usize, u32> = HashMap::with_capacity(kept.len());
        let mut cursor = data_start;
        for &addr in &kept {
            new_addr.insert(addr, cursor as u32);
            cursor += self.blob_range(addr).map_or(0, |r| r.len());
        }
        let mut overlay_ids: Vec<u32> = self.overlay.keys().copied().collect();
        overlay_ids.sort_unstable();
        let mut overlay_addr: HashMap<u32, u32> = HashMap::with_capacity(overlay_ids.len());
        for &id in &overlay_ids {
            let pixels = &self.overlay[&id];
            if !pixels.is_empty() {
                overlay_addr.insert(id, cursor as u32);
                cursor += 5 + pixels.len();
            }
        }
        if cursor > u32::MAX as usize {
            return Err(".spr would exceed 4 GiB".to_string());
        }

        let mut out = Vec::with_capacity(cursor);
        out.extend_from_slice(&self.info.signature.to_le_bytes());
        if self.info.extended {
            out.extend_from_slice(&count.to_le_bytes());
        } else {
            out.extend_from_slice(&(count as u16).to_le_bytes());
        }
        for id in 1..=count {
            let addr = if let Some(a) = overlay_addr.get(&id) {
                *a
            } else if self.overlay.contains_key(&id) {
                0
            } else {
                self.original_addr(id)
                    .and_then(|a| new_addr.get(&a).copied())
                    .unwrap_or(0)
            };
            out.extend_from_slice(&addr.to_le_bytes());
        }
        debug_assert_eq!(out.len(), data_start);
        for &addr in &kept {
            let range = self.blob_range(addr).unwrap();
            out.extend_from_slice(&self.data[range]);
        }
        for &id in &overlay_ids {
            let pixels = &self.overlay[&id];
            if pixels.is_empty() {
                continue;
            }
            out.extend_from_slice(&[0xFF, 0x00, 0xFF]);
            out.extend_from_slice(&(pixels.len() as u16).to_le_bytes());
            out.extend_from_slice(pixels);
        }
        Ok(out)
    }

    pub fn read_sprites_list(&self, ids: &[u32]) -> Result<Vec<SpriteData>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut sorted_ids: Vec<u32> = ids.to_vec();
        sorted_ids.sort_unstable();
        sorted_ids.dedup();

        let max_id = self.info.sprite_count;
        Ok(sorted_ids
            .into_iter()
            .filter(|&id| id > 0 && id <= max_id)
            .map(|id| self.sprite_data(id))
            .collect())
    }
}

/// Decompresses a sprite's RLE into `size`x`size` RGBA. `size` is the edge
/// length (32 for classic, 64 for HD); pass a reader's `sprite_size()`.
pub fn decompress_to_rgba_sized(compressed: &[u8], transparent: bool, size: usize) -> Vec<u8> {
    let sprite_data_size = size * size * 4;
    let mut pixels = vec![0u8; sprite_data_size];
    let mut write_pos = 0;
    let mut read_pos = 0;
    let channels = if transparent { 4 } else { 3 };

    while read_pos + 4 <= compressed.len() && write_pos < sprite_data_size {
        let transparent_count =
            u16::from_le_bytes([compressed[read_pos], compressed[read_pos + 1]]) as usize;
        read_pos += 2;
        let colored_count =
            u16::from_le_bytes([compressed[read_pos], compressed[read_pos + 1]]) as usize;
        read_pos += 2;

        let mut current_channels = channels;
        let bytes_needed = colored_count * current_channels;

        if read_pos + bytes_needed > compressed.len() {
            if transparent && read_pos + colored_count * 3 <= compressed.len() {
                current_channels = 3;
            } else {
                break;
            }
        }

        write_pos += transparent_count * 4;
        if write_pos > sprite_data_size {
            break;
        }

        for _ in 0..colored_count {
            if write_pos >= sprite_data_size {
                break;
            }
            let red = compressed[read_pos];
            let green = compressed[read_pos + 1];
            let blue = compressed[read_pos + 2];
            read_pos += 3;

            let alpha = if current_channels == 4 {
                let a = compressed[read_pos];
                read_pos += 1;
                a
            } else {
                0xFF
            };

            pixels[write_pos] = red;
            pixels[write_pos + 1] = green;
            pixels[write_pos + 2] = blue;
            pixels[write_pos + 3] = alpha;
            write_pos += 4;
        }
    }

    pixels
}

/// Backwards-compatible 32x32 decode. Prefer `decompress_to_rgba_sized` with a
/// reader's `sprite_size()` so HD (64x64) sprites are not truncated.
pub fn decompress_to_rgba(compressed: &[u8], transparent: bool) -> Vec<u8> {
    decompress_to_rgba_sized(compressed, transparent, SPRITE_SIZE)
}

/// Inverse of `decompress_to_rgba_sized`: RLE-encodes a `size`x`size` RGBA
/// tile as (transparent run, colored run, pixels…) pairs, writing 4 channels
/// for RGBA files and 3 for classic ones. Trailing transparent pixels are
/// omitted, and a fully transparent tile yields an empty run (= blank sprite).
pub fn compress_rgba(rgba: &[u8], size: usize, transparent: bool) -> Vec<u8> {
    let n = size * size;
    debug_assert_eq!(rgba.len(), n * 4);
    let is_clear = |i: usize| {
        let a = rgba[i * 4 + 3];
        if transparent {
            a == 0
        } else {
            a < 128
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let mut clear = 0usize;
        while i < n && is_clear(i) {
            clear += 1;
            i += 1;
        }
        let colored_start = i;
        while i < n && !is_clear(i) {
            i += 1;
        }
        let colored = i - colored_start;
        if colored == 0 {
            break; // only transparent pixels remain
        }
        out.extend_from_slice(&(clear as u16).to_le_bytes());
        out.extend_from_slice(&(colored as u16).to_le_bytes());
        for p in colored_start..colored_start + colored {
            out.extend_from_slice(&rgba[p * 4..p * 4 + 3]);
            if transparent {
                out.push(rgba[p * 4 + 3]);
            }
        }
    }
    out
}

pub struct SprManager {
    readers: HashMap<String, SprFileReader>,
}

impl SprManager {
    pub fn new() -> Self {
        Self {
            readers: HashMap::new(),
        }
    }

    pub fn open_file(
        &mut self,
        path: String,
        force_extended: Option<bool>,
    ) -> Result<SprInfo, String> {
        let reader = SprFileReader::open(&path, force_extended)?;
        let info = reader.get_info().clone();
        self.readers.insert(path, reader);
        Ok(info)
    }

    pub fn close_file(&mut self, path: &str) {
        self.readers.remove(path);
    }

    fn reader(&self, path: &str) -> Result<&SprFileReader, String> {
        self.readers
            .get(path)
            .ok_or_else(|| format!("SPR file not open: {}", path))
    }

    fn reader_mut(&mut self, path: &str) -> Result<&mut SprFileReader, String> {
        self.readers
            .get_mut(path)
            .ok_or_else(|| format!("SPR file not open: {}", path))
    }

    pub fn info(&self, path: &str) -> Result<SprInfo, String> {
        Ok(self.reader(path)?.get_info().clone())
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.readers.get(path).map_or(false, SprFileReader::is_dirty)
    }

    pub fn set_sprite(&mut self, path: &str, id: u32, compressed: Vec<u8>) -> Result<(), String> {
        self.reader_mut(path)?.set_sprite(id, compressed)
    }

    pub fn add_sprite(&mut self, path: &str, compressed: Vec<u8>) -> Result<u32, String> {
        self.reader_mut(path)?.add_sprite(compressed)
    }

    /// Serializes an open file with its in-memory edits applied.
    pub fn write_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        self.reader(path)?.write_bytes()
    }

    /// Writes the edited file back to disk (atomically) and reloads it so the
    /// overlay is folded into the on-disk data.
    pub fn save(&mut self, path: &str) -> Result<SprInfo, String> {
        let (bytes, extended) = {
            let reader = self.reader(path)?;
            (reader.write_bytes()?, reader.get_info().extended)
        };
        crate::dat::write_atomic(path, &bytes)?;
        let reader = SprFileReader::open(path, Some(extended))?;
        let info = reader.get_info().clone();
        self.readers.insert(path.to_string(), reader);
        Ok(info)
    }

    pub fn read_flags(&self, path: &str) -> Result<Vec<u8>, String> {
        self.reader(path)?.read_flags()
    }

    /// Sprite edge length (32 classic, 64 HD) for an open file.
    pub fn sprite_size(&self, path: &str) -> Result<usize, String> {
        Ok(self.reader(path)?.sprite_size())
    }

    pub fn read_sprites_raw(&self, path: &str, ids: &[u32]) -> Result<Vec<SpriteData>, String> {
        self.reader(path)?.read_sprites_list(ids)
    }

    /// Composes a spritesheet PNG: sprites laid out left-to-right, top-to-bottom
    /// in the order given by `ids`.
    pub fn compose_atlas_png(
        &self,
        path: &str,
        ids: &[u32],
        cols: u32,
        transparent: bool,
    ) -> Result<Vec<u8>, String> {
        use image::codecs::png::PngEncoder;
        use image::ImageEncoder;

        let cols = cols.max(1);
        let n = ids.len() as u32;
        let rows = ((n + cols - 1) / cols).max(1);
        let reader = self.reader(path)?;
        let ssize = reader.sprite_size();
        let atlas_w = cols * ssize as u32;
        let atlas_h = rows * ssize as u32;

        let sprites = reader.read_sprites_list(ids)?;

        let decoded: HashMap<u32, Vec<u8>> = sprites
            .into_par_iter()
            .filter(|s| !s.is_empty)
            .map(|s| (s.id, decompress_to_rgba_sized(&s.compressed_pixels, transparent, ssize)))
            .collect();

        let row_bytes = ssize * 4;
        let mut atlas = vec![0u8; (atlas_w * atlas_h * 4) as usize];

        for (idx, id) in ids.iter().enumerate() {
            let Some(rgba) = decoded.get(id) else {
                continue;
            };
            let dst_x = (idx as u32 % cols) * ssize as u32;
            let dst_y = (idx as u32 / cols) * ssize as u32;
            for y in 0..ssize as u32 {
                let src_off = y as usize * row_bytes;
                let dst_off = (((dst_y + y) * atlas_w + dst_x) as usize) * 4;
                atlas[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&rgba[src_off..src_off + row_bytes]);
            }
        }

        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&atlas, atlas_w, atlas_h, image::ColorType::Rgba8)
            .map_err(|e| format!("PNG encode failed: {}", e))?;
        Ok(out)
    }
}

pub type SprManagerState = Arc<RwLock<SprManager>>;
