//! Lists a file's smart objects and their smart filters, as PhotoCraft opens it, and those inside
//! embedded smart objects' contents.
//!
//! `cargo run --release -p photocraft-io --example smart_filter_probe -- <file.psd>`

use photocraft_doc::{Document, LayerContent, SmartSource};

fn main() {
    let path = std::env::args().nth(1).expect("usage: smart_filter_probe <file.psd>");
    let res = photocraft_io::import_file(&path, std::path::Path::new(&path), &photocraft_io::ImportOptions::default(), &photocraft_raster::Interrupt::NONE)
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    for w in &res.warnings {
        println!("warning: {w}");
    }
    let icc = res.document.icc_profile.as_deref().map(|b| String::from_utf8_lossy(b).chars().filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>());
    println!("profile: {}", icc.map_or("none (sRGB)".into(), |s| s.chars().take(160).collect::<String>()));
    list(&res.document, 0);
}

fn list(doc: &Document, depth: usize) {
    let pad = "  ".repeat(depth);
    for (p, _, l) in doc.walk() {
        if let LayerContent::Smart(sm) = &l.content {
            let filters: Vec<String> = sm.smart_filters.iter().map(|f| format!("{} (visible {})", f.command, f.visible)).collect();
            println!("{pad}{p:?} {:?}: smart, filters_enabled {}, filter mask {}, filters {filters:?}", l.name, sm.filters_enabled, sm.filter_mask.is_some());
            if let SmartSource::Linked { path } = &sm.source {
                println!("{pad}  linked to {path}");
            }
            if let SmartSource::Embedded { file_name, bytes } = &sm.source {
                println!("{pad}  contents {file_name} ({} bytes)", bytes.len());
                match photocraft_io::import(file_name, bytes) {
                    Ok(r) => list(&r.document, depth + 2),
                    Err(e) => println!("{pad}  (can't open: {e})"),
                }
            }
        } else if depth > 0 {
            println!("{pad}{p:?} {:?}", l.name);
        }
    }
}
