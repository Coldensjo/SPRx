pub mod dat;
pub mod itemsxml;
pub mod otb;
mod protocol;
pub mod spr;

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use dat::{Category, DatInfo, DatManager, DatManagerState};
use itemsxml::{XmlManager, XmlManagerState};
use otb::{OtbManager, OtbManagerState};
use serde::Serialize;
use spr::{SprInfo, SprManager, SprManagerState};
use tauri::State;

// ---------- Editing ----------

#[tauri::command]
fn open_otb(state: State<OtbManagerState>, path: String) -> Result<otb::OtbInfo, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.open_file(path)
}

#[tauri::command]
fn close_otb(state: State<OtbManagerState>, path: String) -> Result<(), String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.close_file(&path);
    Ok(())
}

#[tauri::command]
fn open_items_xml(state: State<XmlManagerState>, path: String) -> Result<itemsxml::XmlInfo, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.open_file(path)
}

#[tauri::command]
fn close_items_xml(state: State<XmlManagerState>, path: String) -> Result<(), String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.close_file(&path);
    Ok(())
}

/// Attribute catalog for the open .dat's client version (the editor's flag list).
#[tauri::command]
fn get_flag_specs(state: State<DatManagerState>, path: String) -> Result<Vec<dat::FlagSpecInfo>, String> {
    let manager = state.read().map_err(|e| format!("lock: {e}"))?;
    let file = manager.file(&path)?;
    Ok(dat::flag_specs(&file.config))
}

/// Replaces a thing's attributes and frame groups (validated against the file
/// layout) and returns the refreshed thing.
#[tauri::command]
fn update_thing(
    state: State<DatManagerState>,
    path: String,
    category: String,
    id: u32,
    attrs: Vec<dat::ThingAttr>,
    groups: Vec<dat::FrameGroup>,
) -> Result<dat::Thing, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    let file = manager.file_mut(&path)?;
    file.update_thing(cat, id, attrs, groups)
}

fn load_png_rgba(path: &str) -> Result<(Vec<u8>, u32, u32), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Failed to read {}: {}", path, e))?;
    let img = image::load_from_memory(&bytes).map_err(|e| format!("Not a readable image: {}", e))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((rgba.into_raw(), w, h))
}

/// Applies a dropped image file to a thing (see `dat::replace_thing_sprites`).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn replace_thing_sprites(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    id: u32,
    frame: u32,
    dir: u32,
    diry: u32,
    patz: u32,
    layer: u32,
    image_path: String,
    transparent: bool,
) -> Result<dat::ReplaceOutcome, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let (rgba, w, h) = load_png_rgba(&image_path)?;
    let mut dat_manager = dat_state.write().map_err(|e| format!("lock: {e}"))?;
    let mut spr_manager = spr_state.write().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file_mut(&dat_path)?;
    dat::replace_thing_sprites(
        file,
        &mut spr_manager,
        &spr_path,
        cat,
        id,
        frame,
        dir,
        diry,
        patz,
        layer,
        &rgba,
        w,
        h,
        transparent,
    )
}

/// Replaces one sprite id's pixels from an image file (a single 32×32 tile);
/// used when the user drops an image onto a specific sprite slot. Allocates a
/// new sprite when the id is shared, returning the id to store in the slot.
#[tauri::command]
fn import_sprite(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    sprite_id: u32,
    image_path: String,
    transparent: bool,
) -> Result<u32, String> {
    let (rgba, w, h) = load_png_rgba(&image_path)?;
    let mut spr_manager = spr_state.write().map_err(|e| format!("lock: {e}"))?;
    let tile = spr_manager.sprite_size(&spr_path)? as u32;
    if w != tile || h != tile {
        return Err(format!("image must be exactly {}×{} px for a single sprite", tile, tile));
    }
    let compressed = spr::compress_rgba(&rgba, tile as usize, transparent);
    let usage = {
        let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
        dat_manager.file(&dat_path)?.sprite_usage()
    };
    if sprite_id != 0 && usage.get(&sprite_id).copied().unwrap_or(0) <= 1 {
        spr_manager.set_sprite(&spr_path, sprite_id, compressed)?;
        Ok(sprite_id)
    } else {
        spr_manager.add_sprite(&spr_path, compressed)
    }
}

#[tauri::command]
fn get_server_items(
    state: State<OtbManagerState>,
    path: String,
    client_id: u16,
) -> Result<Vec<otb::OtbItemView>, String> {
    let manager = state.read().map_err(|e| format!("lock: {e}"))?;
    Ok(manager.file(&path)?.items_for_client(client_id))
}

#[tauri::command]
fn update_otb_item(
    state: State<OtbManagerState>,
    path: String,
    index: usize,
    edit: otb::OtbItemEdit,
) -> Result<otb::OtbItemView, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.file_mut(&path)?.update_item(index, edit)
}

#[tauri::command]
fn add_otb_item(
    state: State<OtbManagerState>,
    path: String,
    client_id: u16,
) -> Result<otb::OtbItemView, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.file_mut(&path)?.add_item(client_id)
}

#[tauri::command]
fn get_xml_items(
    state: State<XmlManagerState>,
    path: String,
    server_id: u32,
) -> Result<Vec<itemsxml::XmlItemView>, String> {
    let manager = state.read().map_err(|e| format!("lock: {e}"))?;
    Ok(manager.file(&path)?.items_for_server(server_id))
}

#[tauri::command]
fn update_xml_item(
    state: State<XmlManagerState>,
    path: String,
    index: usize,
    element: itemsxml::XmlElement,
) -> Result<itemsxml::XmlItemView, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.file_mut(&path)?.update_item(index, element)
}

#[tauri::command]
fn add_xml_item(
    state: State<XmlManagerState>,
    path: String,
    server_id: u32,
    name: String,
) -> Result<itemsxml::XmlItemView, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.file_mut(&path)?.add_item(server_id, &name)
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct DirtyState {
    dat: bool,
    spr: bool,
    otb: bool,
    xml: bool,
}

#[tauri::command]
fn get_dirty(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    otb_state: State<OtbManagerState>,
    xml_state: State<XmlManagerState>,
    spr_path: Option<String>,
    dat_path: Option<String>,
    otb_path: Option<String>,
    xml_path: Option<String>,
) -> Result<DirtyState, String> {
    let mut d = DirtyState::default();
    if let Some(p) = spr_path {
        d.spr = spr_state.read().map_err(|e| format!("lock: {e}"))?.is_dirty(&p);
    }
    if let Some(p) = dat_path {
        d.dat = dat_state.read().map_err(|e| format!("lock: {e}"))?.is_dirty(&p);
    }
    if let Some(p) = otb_path {
        d.otb = otb_state.read().map_err(|e| format!("lock: {e}"))?.is_dirty(&p);
    }
    if let Some(p) = xml_path {
        d.xml = xml_state.read().map_err(|e| format!("lock: {e}"))?.is_dirty(&p);
    }
    Ok(d)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveResult {
    saved: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spr_info: Option<SprInfo>,
}

/// Writes every open file that has in-memory edits, in place. Files without
/// changes are left untouched.
#[tauri::command]
fn save_changed(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    otb_state: State<OtbManagerState>,
    xml_state: State<XmlManagerState>,
    spr_path: Option<String>,
    dat_path: Option<String>,
    otb_path: Option<String>,
    xml_path: Option<String>,
) -> Result<SaveResult, String> {
    let mut saved = Vec::new();
    let mut spr_info = None;
    // Write the .spr first: the .dat references sprite ids allocated there.
    if let Some(p) = spr_path {
        let mut m = spr_state.write().map_err(|e| format!("lock: {e}"))?;
        if m.is_dirty(&p) {
            spr_info = Some(m.save(&p)?);
            saved.push(p);
        }
    }
    if let Some(p) = dat_path {
        let mut m = dat_state.write().map_err(|e| format!("lock: {e}"))?;
        if m.is_dirty(&p) {
            m.save(&p)?;
            saved.push(p);
        }
    }
    if let Some(p) = otb_path {
        let mut m = otb_state.write().map_err(|e| format!("lock: {e}"))?;
        if m.is_dirty(&p) {
            m.save(&p)?;
            saved.push(p);
        }
    }
    if let Some(p) = xml_path {
        let mut m = xml_state.write().map_err(|e| format!("lock: {e}"))?;
        if m.is_dirty(&p) {
            m.save(&p)?;
            saved.push(p);
        }
    }
    Ok(SaveResult { saved, spr_info })
}

#[tauri::command]
fn open_spr(
    state: State<SprManagerState>,
    path: String,
    extended: Option<bool>,
) -> Result<SprInfo, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.open_file(path, extended)
}

#[tauri::command]
fn close_spr(state: State<SprManagerState>, path: String) -> Result<(), String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.close_file(&path);
    Ok(())
}

#[tauri::command]
fn open_dat(
    state: State<DatManagerState>,
    path: String,
    version: Option<u32>,
) -> Result<DatInfo, String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.open_file(path, version)
}

#[tauri::command]
fn close_dat(state: State<DatManagerState>, path: String) -> Result<(), String> {
    let mut manager = state.write().map_err(|e| format!("lock: {e}"))?;
    manager.close_file(&path);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThingSummary {
    id: u32,
    width: u8,
    height: u8,
    layers: u8,
    pattern_x: u8,
    pattern_y: u8,
    pattern_z: u8,
    frames: u8,
    animate_always: bool,
    /// Names of the thing's attribute flags (e.g. "stackable", "container",
    /// "light"), so the frontend can filter the grid by property without
    /// fetching each thing's full detail.
    prop_names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportThingsResult {
    exported: usize,
    failed: Vec<u32>,
}

/// If `path` already exists, appends " (2)", " (3)", … before the extension
/// until a free path is found. Used when auto-exporting to a fixed folder,
/// where there's no save dialog to warn about (or let the user avoid) an overwrite.
fn unique_output_path(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export")
        .to_string();
    let ext = path.extension().and_then(|s| s.to_str()).map(str::to_string);
    let dir = path.parent().map(PathBuf::from).unwrap_or_default();
    let mut n = 2u32;
    loop {
        let name = match &ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

#[tauri::command]
fn get_things(
    state: State<DatManagerState>,
    path: String,
    category: String,
) -> Result<Vec<ThingSummary>, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let manager = state.read().map_err(|e| format!("lock: {e}"))?;
    let file = manager.file(&path)?;
    Ok(file
        .things(cat)
        .iter()
        .map(|t| ThingSummary {
            id: t.id,
            width: t.width,
            height: t.height,
            layers: t.layers,
            pattern_x: t.pattern_x,
            pattern_y: t.pattern_y,
            pattern_z: t.pattern_z,
            frames: t.frames,
            animate_always: dat::thing_animate_always(t),
            prop_names: t.props.iter().map(|p| p.name.clone()).collect(),
            name: t.name.clone(),
        })
        .collect())
}

#[tauri::command]
fn get_thing(
    state: State<DatManagerState>,
    path: String,
    category: String,
    id: u32,
) -> Result<dat::Thing, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let manager = state.read().map_err(|e| format!("lock: {e}"))?;
    let file = manager.file(&path)?;
    file.thing(cat, id)
        .cloned()
        .ok_or_else(|| format!("unknown {} id {}", category, id))
}

/// Exports a thing as PNG. `mode`: "image" = composed preview cell (first
/// frame), "sheet" = full spritesheet (patterns×layers wide, frames×patterns×mount tall).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_thing(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    id: u32,
    mode: String,
    addons: Option<u32>,
    transparent: bool,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let thing = file
        .thing(cat, id)
        .ok_or_else(|| format!("unknown {} id {}", category, id))?;

    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;
    let render = match mode.as_str() {
        "sheet" => dat::compose_thing_sheet(&spr_manager, &spr_path, thing, transparent)?,
        _ => {
            let (frame, px, py, pz) = dat::preview_pattern(thing);
            dat::compose_thing_cell(
                &spr_manager,
                &spr_path,
                thing,
                frame,
                px,
                py,
                pz,
                None,
                addons.unwrap_or(0),
                transparent,
            )?
        }
    };
    let png = dat::encode_png(&render)?;
    let path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&path, png)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    Ok(path.display().to_string())
}

/// Exports a thing's animation as a looping GIF. `dir` selects the outfit
/// direction (0=N, 1=E, 2=S, 3=W); ignored for things without directional
/// patterns. `all_dirs` renders every direction side by side in each frame.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_thing_gif(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    id: u32,
    dir: Option<u32>,
    addons: Option<u32>,
    skip_first_frame: Option<bool>,
    all_dirs: Option<bool>,
    transparent: bool,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let thing = file
        .thing(cat, id)
        .ok_or_else(|| format!("unknown {} id {}", category, id))?;

    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;
    let px = (dir.unwrap_or(0) as u8).min(thing.pattern_x.saturating_sub(1)) as u32;
    let gif = dat::compose_thing_gif(
        &spr_manager,
        &spr_path,
        thing,
        px,
        0,
        0,
        addons.unwrap_or(0),
        transparent,
        220,
        skip_first_frame.unwrap_or(false),
        all_dirs.unwrap_or(false),
    )?;

    let path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&path, gif)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    Ok(path.display().to_string())
}

/// Exports several things as individual PNG files in one backend call.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_things(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    ids: Vec<u32>,
    mode: String,
    addons: Option<u32>,
    transparent: bool,
    out_dir: String,
    unique: Option<bool>,
) -> Result<ExportThingsResult, String> {
    use rayon::prelude::*;

    if ids.is_empty() {
        return Err("Nothing to export".to_string());
    }

    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let out_dir = PathBuf::from(out_dir);
    let suffix = if mode == "sheet" { "sheet" } else { "image" };

    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;

    let results: Vec<(u32, Result<(), String>)> = ids
        .par_iter()
        .map(|&id| {
            let result = (|| {
                let thing = file
                    .thing(cat, id)
                    .ok_or_else(|| format!("unknown {} id {}", category, id))?;
                let render = match mode.as_str() {
                    "sheet" => {
                        dat::compose_thing_sheet(&spr_manager, &spr_path, thing, transparent)?
                    }
                    _ => {
                        let (frame, px, py, pz) = dat::preview_pattern(thing);
                        dat::compose_thing_cell(
                            &spr_manager,
                            &spr_path,
                            thing,
                            frame,
                            px,
                            py,
                            pz,
                            None,
                            addons.unwrap_or(0),
                            transparent,
                        )?
                    }
                };
                let png = dat::encode_png(&render)?;
                let out_path = out_dir.join(format!("{}_{}_{}.png", id, category, suffix));
                let out_path = if unique.unwrap_or(false) {
                    unique_output_path(out_path)
                } else {
                    out_path
                };
                std::fs::write(&out_path, png)
                    .map_err(|e| format!("Failed to write {}: {}", out_path.display(), e))
            })();
            (id, result)
        })
        .collect();

    let failed: Vec<u32> = results
        .iter()
        .filter_map(|(id, result)| result.as_ref().err().map(|_| *id))
        .collect();
    Ok(ExportThingsResult {
        exported: results.len() - failed.len(),
        failed,
    })
}

/// Exports several animated things as individual looping GIFs in one backend
/// call. Outfits with directional patterns get every direction side by side;
/// everything else uses its default preview pattern. `skip_first_frame` only
/// applies to outfits (frame 0 is their standing pose). Things with a single
/// frame are reported as failed.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_things_gif(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    ids: Vec<u32>,
    addons: Option<u32>,
    skip_first_frame: Option<bool>,
    transparent: bool,
    out_dir: String,
    unique: Option<bool>,
) -> Result<ExportThingsResult, String> {
    use rayon::prelude::*;

    if ids.is_empty() {
        return Err("Nothing to export".to_string());
    }

    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let out_dir = PathBuf::from(out_dir);

    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;

    let results: Vec<(u32, Result<(), String>)> = ids
        .par_iter()
        .map(|&id| {
            let result = (|| {
                let thing = file
                    .thing(cat, id)
                    .ok_or_else(|| format!("unknown {} id {}", category, id))?;
                let all_dirs = thing.is_outfit && thing.pattern_x > 1;
                let (_, px, py, pz) = dat::preview_pattern(thing);
                let gif = dat::compose_thing_gif(
                    &spr_manager,
                    &spr_path,
                    thing,
                    px,
                    py,
                    pz,
                    addons.unwrap_or(0),
                    transparent,
                    220,
                    skip_first_frame.unwrap_or(false) && thing.is_outfit,
                    all_dirs,
                )?;
                let out_path = out_dir.join(format!("{}_{}.gif", id, category));
                let out_path = if unique.unwrap_or(false) {
                    unique_output_path(out_path)
                } else {
                    out_path
                };
                std::fs::write(&out_path, gif)
                    .map_err(|e| format!("Failed to write {}: {}", out_path.display(), e))
            })();
            (id, result)
        })
        .collect();

    let failed: Vec<u32> = results
        .iter()
        .filter_map(|(id, result)| result.as_ref().err().map(|_| *id))
        .collect();
    Ok(ExportThingsResult {
        exported: results.len() - failed.len(),
        failed,
    })
}

/// Exports several things into one combined spritesheet PNG, arranging each
/// thing's own full sheet into a grid per the caller's layout options. Used
/// when multiple things are selected.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_things_sheet(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    ids: Vec<u32>,
    transparent: bool,
    columns: usize,
    spacing: usize,
    align: String,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let things: Vec<&dat::Thing> = ids
        .iter()
        .map(|&id| {
            file.thing(cat, id)
                .ok_or_else(|| format!("unknown {} id {}", category, id))
        })
        .collect::<Result<_, _>>()?;

    let layout = dat::SheetLayout {
        columns: columns.max(1),
        spacing: spacing.min(256),
        align: dat::Align::parse(&align),
    };
    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;
    let render = dat::compose_things_sheet(&spr_manager, &spr_path, &things, transparent, &layout)?;
    let png = dat::encode_png(&render)?;
    let path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&path, png)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    Ok(path.display().to_string())
}

#[tauri::command]
fn export_sprites(
    state: State<SprManagerState>,
    path: String,
    ids: Vec<u32>,
    cols: u32,
    transparent: bool,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    if ids.is_empty() {
        return Err("Nothing to export".to_string());
    }
    let png = {
        let manager = state.read().map_err(|e| format!("lock: {e}"))?;
        manager.compose_atlas_png(&path, &ids, cols, transparent)?
    };
    let out_path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&out_path, png)
        .map_err(|e| format!("Failed to write {}: {}", out_path.display(), e))?;
    Ok(out_path.display().to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FilePair {
    spr: Option<String>,
    dat: Option<String>,
    /// From sibling `.otfi` when present; controls 3- vs 4-channel sprite decompression.
    transparency: Option<bool>,
    /// Server item table next to the client files (items.otb / lone *.otb), if any.
    otb: Option<String>,
    /// Server item definitions next to the client files (items.xml), if any.
    xml: Option<String>,
}

/// Given a picked .spr or .dat path, finds the matching sibling file:
/// same stem first, then any tibia.spr/tibia.dat, then a lone *.spr/*.dat.
/// Also picks up a sibling items.otb / items.xml for the item editor.
#[tauri::command]
fn probe_pair(path: String) -> Result<FilePair, String> {
    let picked = std::path::Path::new(&path);
    let dir = picked.parent().ok_or("Invalid path")?;
    let stem = picked
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let ext = picked
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    let mut sprs: Vec<std::path::PathBuf> = Vec::new();
    let mut dats: Vec<std::path::PathBuf> = Vec::new();
    let mut otbs: Vec<std::path::PathBuf> = Vec::new();
    let mut xmls: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            match p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase())
            {
                Some(e) if e == "spr" => sprs.push(p),
                Some(e) if e == "dat" => dats.push(p),
                Some(e) if e == "otb" => otbs.push(p),
                Some(e) if e == "xml" => xmls.push(p),
                _ => {}
            }
        }
    }

    // Server-side item files: prefer the conventional names, else a lone file.
    let named = |list: &[std::path::PathBuf], name: &str| -> Option<String> {
        list.iter()
            .find(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.eq_ignore_ascii_case(name))
                    .unwrap_or(false)
            })
            .or_else(|| if list.len() == 1 { list.first() } else { None })
            .map(|p| p.to_string_lossy().into_owned())
    };
    let otb = named(&otbs, "items.otb");
    let xml = xmls
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("items.xml"))
                .unwrap_or(false)
        })
        .map(|p| p.to_string_lossy().into_owned());

    let find = |list: &[std::path::PathBuf]| -> Option<String> {
        let by_stem = list.iter().find(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase() == stem)
                .unwrap_or(false)
        });
        let by_name = || {
            list.iter().find(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_lowercase() == "tibia")
                    .unwrap_or(false)
            })
        };
        by_stem
            .or_else(by_name)
            .or_else(|| if list.len() == 1 { list.first() } else { None })
            .map(|p| p.to_string_lossy().into_owned())
    };

    let dat_path = if ext == "dat" {
        Some(path.clone())
    } else {
        find(&dats)
    };

    let transparency = dat_path
        .as_deref()
        .and_then(dat::find_otfi)
        .and_then(|o| o.transparency);

    Ok(FilePair {
        spr: if ext == "spr" {
            Some(path.clone())
        } else {
            find(&sprs)
        },
        dat: dat_path,
        transparency,
        otb,
        xml,
    })
}

/// Exports several things as individual PNG files into a zip archive.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_things_to_zip(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    ids: Vec<u32>,
    mode: String,
    addons: Option<u32>,
    transparent: bool,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    use std::io::Write;
    use zip::ZipWriter;

    if ids.is_empty() {
        return Err("Nothing to export".to_string());
    }

    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let suffix = if mode == "sheet" { "sheet" } else { "image" };

    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;

    // Create in-memory zip
    let mut zip_buffer = Vec::new();
    {
        let mut cursor = std::io::Cursor::new(&mut zip_buffer);
        let mut zip = ZipWriter::new(&mut cursor);
        let options = zip::write::FileOptions::default();

        for id in &ids {
            let thing = file
                .thing(cat, *id)
                .ok_or_else(|| format!("unknown {} id {}", category, id))?;
            let render = match mode.as_str() {
                "sheet" => {
                    dat::compose_thing_sheet(&spr_manager, &spr_path, thing, transparent)?
                }
                _ => {
                    let (frame, px, py, pz) = dat::preview_pattern(thing);
                    dat::compose_thing_cell(
                        &spr_manager,
                        &spr_path,
                        thing,
                        frame,
                        px,
                        py,
                        pz,
                        None,
                        addons.unwrap_or(0),
                        transparent,
                    )?
                }
            };
            let png = dat::encode_png(&render)?;
            let filename = format!("{:04}_{}_{}.png", id, category, suffix);
            zip.start_file(&filename, options)
                .map_err(|e| format!("Failed to add file to zip: {}", e))?;
            zip.write_all(&png)
                .map_err(|e| format!("Failed to write to zip: {}", e))?;
        }
        zip.finish()
            .map_err(|e| format!("Failed to finalize zip: {}", e))?;
    }

    let path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&path, zip_buffer)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    Ok(path.display().to_string())
}

/// Exports several things into one combined spritesheet PNG and saves it in a zip archive.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn export_combined_sheet_to_zip(
    spr_state: State<SprManagerState>,
    dat_state: State<DatManagerState>,
    spr_path: String,
    dat_path: String,
    category: String,
    ids: Vec<u32>,
    transparent: bool,
    columns: usize,
    spacing: usize,
    align: String,
    out_path: String,
    unique: Option<bool>,
) -> Result<String, String> {
    use std::io::Write;
    use zip::ZipWriter;

    let cat =
        Category::parse(&category).ok_or_else(|| format!("invalid category: {}", category))?;
    let dat_manager = dat_state.read().map_err(|e| format!("lock: {e}"))?;
    let file = dat_manager.file(&dat_path)?;
    let things: Vec<&dat::Thing> = ids
        .iter()
        .map(|&id| {
            file.thing(cat, id)
                .ok_or_else(|| format!("unknown {} id {}", category, id))
        })
        .collect::<Result<_, _>>()?;

    let layout = dat::SheetLayout {
        columns: columns.max(1),
        spacing: spacing.min(256),
        align: dat::Align::parse(&align),
    };
    let spr_manager = spr_state.read().map_err(|e| format!("lock: {e}"))?;
    let render = dat::compose_things_sheet(&spr_manager, &spr_path, &things, transparent, &layout)?;
    let png = dat::encode_png(&render)?;

    // Create in-memory zip
    let mut zip_buffer = Vec::new();
    {
        let mut cursor = std::io::Cursor::new(&mut zip_buffer);
        let mut zip = ZipWriter::new(&mut cursor);
        let options = zip::write::FileOptions::default();
        let filename = match (ids.first(), ids.last()) {
            (Some(first), Some(last)) if first != last => {
                format!("{}-{}_{}_combined_sheet.png", first, last, category)
            }
            (Some(first), _) => format!("{}_{}_combined_sheet.png", first, category),
            _ => format!("{}_combined_sheet.png", category),
        };
        zip.start_file(&filename, options)
            .map_err(|e| format!("Failed to add file to zip: {}", e))?;
        zip.write_all(&png)
            .map_err(|e| format!("Failed to write to zip: {}", e))?;
        zip.finish()
            .map_err(|e| format!("Failed to finalize zip: {}", e))?;
    }

    let path = if unique.unwrap_or(false) {
        unique_output_path(PathBuf::from(&out_path))
    } else {
        PathBuf::from(&out_path)
    };
    std::fs::write(&path, zip_buffer)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    Ok(path.display().to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let spr_manager: SprManagerState = Arc::new(RwLock::new(SprManager::new()));
    let dat_manager: DatManagerState = Arc::new(RwLock::new(DatManager::new()));
    let otb_manager: OtbManagerState = Arc::new(RwLock::new(OtbManager::new()));
    let xml_manager: XmlManagerState = Arc::new(RwLock::new(XmlManager::new()));

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol(protocol::SCHEME, protocol::handle)
        .manage(spr_manager)
        .manage(dat_manager)
        .manage(otb_manager)
        .manage(xml_manager)
        .invoke_handler(tauri::generate_handler![
            open_spr,
            close_spr,
            open_dat,
            close_dat,
            get_things,
            get_thing,
            export_thing,
            export_thing_gif,
            export_things,
            export_things_gif,
            export_things_sheet,
            export_sprites,
            export_things_to_zip,
            export_combined_sheet_to_zip,
            probe_pair,
            open_otb,
            close_otb,
            open_items_xml,
            close_items_xml,
            get_flag_specs,
            update_thing,
            replace_thing_sprites,
            import_sprite,
            get_server_items,
            update_otb_item,
            add_otb_item,
            get_xml_items,
            update_xml_item,
            add_xml_item,
            get_dirty,
            save_changed
        ])
        .run(tauri::generate_context!())
        .expect("error while running SPRx");
}
