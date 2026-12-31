// Exercises the editing + saving paths end to end on a scratch copy of a
// client asset folder (Tibia.dat/.spr + items.otb + items.xml).
// Usage: cargo run --release --example edit_test -- <asset_dir> <scratch_dir>

use sprx_lib::dat::{self, AttrKind, Category, ThingAttr};
use sprx_lib::itemsxml::{XmlChild, XmlElement, XmlManager};
use sprx_lib::otb::{OtbAttrKind, OtbItemEdit, OtbManager};
use sprx_lib::spr::{decompress_to_rgba, SprManager};
use std::path::Path;

fn check(cond: bool, msg: &str) {
    if cond {
        println!("ok   {msg}");
    } else {
        println!("FAIL {msg}");
        std::process::exit(1);
    }
}

fn solid_tile(size: usize, rgba: [u8; 4], border: usize) -> Vec<u8> {
    let mut px = vec![0u8; size * size * 4];
    for y in border..size - border {
        for x in border..size - border {
            px[(y * size + x) * 4..(y * size + x) * 4 + 4].copy_from_slice(&rgba);
        }
    }
    px
}

fn main() {
    let mut args = std::env::args().skip(1);
    let src = args.next().expect("usage: edit_test <asset_dir> <scratch_dir>");
    let dst = args.next().expect("missing scratch dir");
    std::fs::create_dir_all(&dst).unwrap();
    for name in ["Tibia.dat", "Tibia.spr", "items.otb", "items.xml"] {
        std::fs::copy(Path::new(&src).join(name), Path::new(&dst).join(name)).unwrap();
    }
    let dat_path = Path::new(&dst).join("Tibia.dat").to_string_lossy().into_owned();
    let spr_path = Path::new(&dst).join("Tibia.spr").to_string_lossy().into_owned();
    let otb_path = Path::new(&dst).join("items.otb").to_string_lossy().into_owned();
    let xml_path = Path::new(&dst).join("items.xml").to_string_lossy().into_owned();

    // ---- dat + spr ----
    let mut dats = dat::DatManager::new();
    dats.open_file(dat_path.clone(), None).unwrap();
    let mut sprs = SprManager::new();
    let spr_info = sprs.open_file(spr_path.clone(), None).unwrap();
    let orig_count = spr_info.sprite_count;

    // Pick a 1x1 single-frame item whose sprite is used only once, and a 1x1 one to resize.
    let (id_a, id_b, first_sprite_a) = {
        let file = dats.file(&dat_path).unwrap();
        let usage = file.sprite_usage();
        let mut pick = file.items.iter().filter(|t| {
            t.width == 1
                && t.height == 1
                && t.frames == 1
                && t.layers == 1
                && t.pattern_x * t.pattern_y * t.pattern_z == 1
                && t.sprite_index.first().map_or(false, |&s| s != 0 && usage[&s] == 1)
        });
        let a = pick.next().expect("no simple item");
        let b = pick.next().expect("no second simple item");
        (a.id, b.id, a.sprite_index[0])
    };
    println!("editing items {id_a} (sprite {first_sprite_a}) and {id_b}");

    // Replace item A's sprite with a red tile (unique sprite -> in place).
    let red = solid_tile(32, [255, 0, 0, 255], 4);
    let out = dat::replace_thing_sprites(
        dats.file_mut(&dat_path).unwrap(),
        &mut sprs,
        &spr_path,
        Category::Item,
        id_a,
        0,
        0,
        0,
        0,
        0,
        &red,
        32,
        32,
        false,
    )
    .unwrap();
    check(out.replaced_in_place == 1 && out.allocated == 0, "unique sprite replaced in place");
    check(out.thing.sprite_index[0] == first_sprite_a, "sprite id kept");

    // Resize item B to 2x2 with a 64x64 green image (three new sprites, one in place or new).
    let green = solid_tile(64, [0, 255, 0, 255], 2);
    let out = dat::replace_thing_sprites(
        dats.file_mut(&dat_path).unwrap(),
        &mut sprs,
        &spr_path,
        Category::Item,
        id_b,
        0,
        0,
        0,
        0,
        0,
        &green,
        64,
        64,
        false,
    )
    .unwrap();
    check(out.resized && out.thing.width == 2 && out.thing.height == 2, "item resized to 2x2");
    check(out.thing.sprite_index.len() == 4, "2x2 has 4 slots");
    check(out.thing.sprite_index.iter().all(|&s| s != 0), "all 4 slots filled");
    check(out.sprite_count > orig_count, "new sprites allocated");

    // Edit flags on item A: add a light, set an existing/new u16, keep order otherwise.
    {
        let file = dats.file_mut(&dat_path).unwrap();
        let cfg = file.config;
        let specs = dat::flag_specs(&cfg);
        let light = specs.iter().find(|s| s.name == "light").unwrap();
        let thing = file.thing(Category::Item, id_a).unwrap().clone();
        let mut attrs = thing.attrs.clone();
        attrs.retain(|a| a.name != "light");
        attrs.push(ThingAttr {
            id: light.id,
            name: light.name.clone(),
            kind: AttrKind::U16x2,
            pair: Some([7, 215]),
            ..ThingAttr::default()
        });
        let before = attrs.len();
        let updated = file
            .update_thing(Category::Item, id_a, attrs, thing.groups.clone())
            .unwrap();
        check(updated.attrs.len() == before, "attrs count after edit");
        check(
            updated.props.iter().any(|p| p.name == "light" && p.value.as_deref() == Some("7, 215")),
            "light prop derived"
        );
        // A wrong kind for a known id must be rejected (would corrupt the file).
        let mut bad = updated.attrs.clone();
        bad.push(ThingAttr {
            id: light.id,
            name: "light".into(),
            kind: AttrKind::U16,
            num: Some(1),
            ..ThingAttr::default()
        });
        check(
            file.update_thing(Category::Item, id_a, bad, updated.groups.clone()).is_err(),
            "kind mismatch rejected"
        );
    }

    check(dats.is_dirty(&dat_path) && sprs.is_dirty(&spr_path), "dat and spr dirty");
    sprs.save(&spr_path).unwrap();
    dats.save(&dat_path).unwrap();
    check(!dats.is_dirty(&dat_path) && !sprs.is_dirty(&spr_path), "clean after save");

    // Re-open from disk and verify.
    let reopened = dat::open_dat_auto(&dat_path, None).unwrap();
    let a = reopened.thing(Category::Item, id_a).unwrap();
    check(a.props.iter().any(|p| p.name == "light"), "light persisted in dat");
    let b = reopened.thing(Category::Item, id_b).unwrap();
    check(b.width == 2 && b.height == 2 && b.sprite_index.len() == 4, "resize persisted");
    let mut sprs2 = SprManager::new();
    let info2 = sprs2.open_file(spr_path.clone(), None).unwrap();
    check(info2.sprite_count == out.sprite_count, "spr count persisted");
    let px = sprs2.read_sprites_raw(&spr_path, &[first_sprite_a]).unwrap();
    let rgba = decompress_to_rgba(&px[0].compressed_pixels, false);
    check(rgba[(16 * 32 + 16) * 4..(16 * 32 + 16) * 4 + 4] == [255, 0, 0, 255], "red pixel decoded");
    check(rgba[3] == 0, "border stays transparent");
    let px = sprs2.read_sprites_raw(&spr_path, &b.sprite_index).unwrap();
    check(px.len() == 4 && px.iter().all(|s| !s.is_empty), "all 4 new sprites readable");
    let g = decompress_to_rgba(&px[0].compressed_pixels, false);
    check(g[(16 * 32 + 16) * 4 + 1] == 255, "green pixel decoded");
    // Every other item is untouched: compare the whole file except the two edited things.
    let original = dat::open_dat_auto(&Path::new(&src).join("Tibia.dat").to_string_lossy(), None).unwrap();
    let same_others = original
        .items
        .iter()
        .zip(reopened.items.iter())
        .filter(|(o, _)| o.id != id_a && o.id != id_b)
        .all(|(o, n)| o.attrs == n.attrs && o.groups == n.groups);
    check(same_others, "all other items byte-identical in model");

    // ---- otb ----
    let mut otbs = OtbManager::new();
    otbs.open_file(otb_path.clone()).unwrap();
    let views = otbs.file(&otb_path).unwrap().items_for_client(id_a as u16);
    check(!views.is_empty(), &format!("otb has server item(s) for client {id_a}"));
    let v = &views[0];
    let mut edit = OtbItemEdit {
        group: v.group,
        flags: v.flags | (1 << 5),
        attrs: v.attrs.clone(),
    };
    match edit.attrs.iter_mut().find(|a| a.attr == 0x12) {
        Some(name) => name.text = Some("sprx test name".into()),
        None => edit.attrs.push(sprx_lib::otb::OtbAttrView {
            attr: 0x12,
            kind: OtbAttrKind::Str,
            num: None,
            text: Some("sprx test name".into()),
            pair: None,
            raw: vec![],
        }),
    }
    let sid = v.server_id;
    let updated = otbs.file_mut(&otb_path).unwrap().update_item(v.index, edit).unwrap();
    check(updated.flags & (1 << 5) != 0, "otb flag set");
    let added = otbs.file_mut(&otb_path).unwrap().add_item(id_b as u16).unwrap();
    check(added.client_id == id_b as u16 && added.server_id > sid, "otb item added");
    otbs.save(&otb_path).unwrap();
    let mut otbs2 = OtbManager::new();
    let info = otbs2.open_file(otb_path.clone()).unwrap();
    let again = otbs2.file(&otb_path).unwrap().items_for_client(id_a as u16);
    check(
        again[0].attrs.iter().any(|a| a.attr == 0x12 && a.text.as_deref() == Some("sprx test name")),
        "otb name persisted"
    );
    check(info.item_count == views.len().max(1) + 0 + otbs.file(&otb_path).unwrap().items.len() - views.len().max(1), "otb count persisted");

    // ---- xml ----
    let mut xmls = XmlManager::new();
    xmls.open_file(xml_path.clone()).unwrap();
    let entries = xmls.file(&xml_path).unwrap().items_for_server(sid as u32);
    check(!entries.is_empty(), &format!("xml has entry for server id {sid}"));
    let e = &entries[0];
    let mut el: XmlElement = e.element.clone();
    el.children.push(XmlChild::Element(XmlElement {
        name: "attribute".into(),
        attrs: vec![["key".into(), "weight".into()], ["value".into(), "1234".into()]],
        children: vec![],
    }));
    el.attrs.push(["editorsuffix".into(), "a \"quoted\" & <thing>".into()]);
    let updated = xmls.file_mut(&xml_path).unwrap().update_item(e.index, el.clone()).unwrap();
    check(updated.element == el, "xml element updated in place");
    let new_sid = added.server_id as u32;
    let added_xml = xmls.file_mut(&xml_path).unwrap().add_item(new_sid, "brand new item").unwrap();
    check(added_xml.id == Some(new_sid), "xml item added");
    xmls.save(&xml_path).unwrap();
    let mut xmls2 = XmlManager::new();
    xmls2.open_file(xml_path.clone()).unwrap();
    let doc = xmls2.file(&xml_path).unwrap();
    doc.verify_spans().unwrap();
    let again = doc.items_for_server(sid as u32);
    check(again[0].element == el, "xml edit persisted with escaping round-trip");
    check(doc.items_for_server(new_sid).len() == 1, "xml added entry persisted");
    let text = String::from_utf8_lossy(&doc.bytes);
    check(text.contains("editorsuffix=\"a &quot;quoted&quot; &amp; &lt;thing&gt;\""), "attribute escaped");
    println!("all edit checks passed");
}
