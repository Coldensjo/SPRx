// Lossless-writer check: parses client files and re-serializes them without
// edits, reporting whether the output is byte-identical to the input.
// Usage: cargo run --example roundtrip -- <file.dat> [file.spr] [items.otb] [items.xml]

use sprx_lib::{dat, itemsxml, otb, spr::SprManager};

fn report(label: &str, original: &[u8], written: &[u8]) -> bool {
    if original == written {
        println!("{label}: identical ({} bytes)", original.len());
        return true;
    }
    let first_diff = original
        .iter()
        .zip(written.iter())
        .position(|(a, b)| a != b)
        .unwrap_or(original.len().min(written.len()));
    println!(
        "{label}: DIFFERENT (in {} bytes, out {} bytes, first difference at offset {})",
        original.len(),
        written.len(),
        first_diff
    );
    false
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dat_path = args.next().expect("usage: roundtrip <file.dat> [file.spr] [items.otb] [items.xml]");
    let mut ok = true;

    let original = std::fs::read(&dat_path).expect("read dat");
    let start = std::time::Instant::now();
    let file = dat::open_dat_auto(&dat_path, None).expect("failed to parse dat");
    println!(
        "dat parsed in {:?}: v{} extended={} frameDurations={} frameGroups={} varint={}",
        start.elapsed(),
        file.config.version,
        file.config.extended,
        file.config.frame_durations,
        file.config.frame_groups,
        file.config.vli_attrs
    );
    let written = dat::write_dat(&file).expect("write dat");
    ok &= report("dat", &original, &written);

    if let Some(spr_path) = args.next() {
        let original = std::fs::read(&spr_path).expect("read spr");
        let mut spr = SprManager::new();
        spr.open_file(spr_path.clone(), None).expect("open spr");
        let written = spr.write_bytes(&spr_path).expect("write spr");
        ok &= report("spr", &original, &written);
    }

    if let Some(otb_path) = args.next() {
        let original = std::fs::read(&otb_path).expect("read otb");
        let file = otb::parse_otb(&original).expect("parse otb");
        println!(
            "otb: {} items, version {}.{}.{}",
            file.items.len(),
            file.major_version,
            file.minor_version,
            file.build_number
        );
        let written = otb::write_otb(&file);
        ok &= report("otb", &original, &written);
    }

    if let Some(xml_path) = args.next() {
        let original = std::fs::read(&xml_path).expect("read xml");
        let doc = itemsxml::parse_items_xml(original.clone()).expect("parse xml");
        println!("xml: {} item entries", doc.items.len());
        if let Err(e) = doc.verify_spans() {
            println!("xml spans: {e}");
            ok = false;
        }
        let written = doc.to_bytes();
        ok &= report("xml", &original, &written);
    }

    if !ok {
        std::process::exit(1);
    }
}
