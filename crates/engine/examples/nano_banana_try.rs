//! The Nano Banana features of 2026-12-09 on an image file, through the real commands, with the
//! saved API key (paid: Google bills each picture). Writes PNGs to `out_dir` to look at.
//!
//! ```sh
//! cargo run --release -p photocraft-engine --example nano_banana_try -- object page.png out x,y,w,h "a wooden crate"
//! cargo run --release -p photocraft-engine --example nano_banana_try -- page page.png out "give him a red scarf"
//! cargo run --release -p photocraft-engine --example nano_banana_try -- split page.png out ["notes"]   (the quick map)
//! cargo run --release -p photocraft-engine --example nano_banana_try -- layers page.png out ["notes"]  (complete layers)
//! cargo run --release -p photocraft-engine --example nano_banana_try -- replay page.png out   (free: Google's layers kept in out/google)
//! ```

use photocraft_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use photocraft_doc::{Document, Layer};
use photocraft_engine::Session;
use serde_json::json;

fn save(path: &std::path::Path, doc: &Document) {
    let r = photocraft_compose::render(doc, doc.bounds());
    let data: Vec<f32> = r.px.iter().flat_map(|p| *p).collect();
    let img = Image::from_normalized(doc.size.width, doc.size.height, ChannelLayout::Rgba, SampleType::U8, &data).expect("image");
    std::fs::write(path, photocraft_codecs::encode(&img, Format::Png, &EncodeOptions::default()).expect("png")).expect("write");
    println!("wrote {}", path.display());
}

/// The document with only the layers `keep` says yes to shown (inside the top group too).
fn only(doc: &Document, keep: &dyn Fn(&Layer) -> bool) -> Document {
    let mut d = doc.clone();
    for l in d.layers.iter_mut() {
        let group = l.is_group();
        l.visible = group || keep(l);
        if let Some(children) = l.children_mut() {
            for c in children.iter_mut() {
                c.visible = keep(c);
            }
        }
    }
    d
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, page, out, rest @ ..] = &args[..] else {
        eprintln!("usage: nano_banana_try object|page|split page.png out_dir [x,y,w,h] [prompt]");
        std::process::exit(2);
    };
    let out = std::path::Path::new(out);
    std::fs::create_dir_all(out).expect("out dir");
    let mut s = Session::new();
    // The page as a white document with the picture on its background.
    let img = photocraft_codecs::decode(&std::fs::read(page).expect("read")).expect("decode");
    let (w, h) = (img.width(), img.height());
    let px: Vec<f32> = img.to_rgba_f32();
    s.execute("file.new", json!({"width": w, "height": h, "background": "white"})).expect("new");
    s.edit("Open", |doc, active| {
        let id = active.expect("a layer");
        let l = doc.layer_mut(id).expect("the layer");
        l.surface_mut().expect("pixels").write_region(photocraft_geom::Rect::new(0, 0, w as i32, h as i32), &px);
        Ok(())
    })
    .expect("paste");
    let started = std::time::Instant::now();
    let r = match mode.as_str() {
        "object" => {
            let v: Vec<i64> = rest[0].split(',').filter_map(|s| s.trim().parse().ok()).collect();
            s.execute("select.rect", json!({"x": v[0], "y": v[1], "width": v[2], "height": v[3]})).expect("select");
            s.execute("edit.generativeFill", json!({"model": "nanoBanana3", "prompt": rest[1], "object": true}))
        }
        "page" => {
            s.execute("select.all", json!({})).expect("select");
            s.execute("edit.generativeFill", json!({"model": "nanoBanana3", "prompt": rest[0]}))
        }
        "split" => s.execute("layer.splitIntoLayers", json!({"prompt": rest.first().cloned().unwrap_or_default(), "method": "map"})),
        "layers" | "replay" => {
            // Google's layers kept (as answered, placed on the page) to try the making again for free.
            let kept = out.join("google");
            let mut ask = photocraft_engine::split_layers_cmds::google();
            if mode == "replay" {
                ask.layers = Box::new(move |_, (w, h), _, _| {
                    let mut layers = Vec::new();
                    for i in 0.. {
                        let Ok(bytes) = std::fs::read(kept.join(format!("{i}.png"))) else { break };
                        let img = photocraft_codecs::decode(&bytes).expect("decode");
                        assert_eq!((img.width(), img.height()), (w, h));
                        layers.push(img.to_rgba_f32());
                    }
                    Ok(photocraft_ml::gemini::split::Decomposed { layers, matched: 1.0 })
                });
            } else {
                let live = ask.layers;
                ask.layers = Box::new(move |page, (w, h), extra, ctl| {
                    let got = live(page, (w, h), extra, ctl)?;
                    std::fs::create_dir_all(&kept).expect("google dir");
                    for (i, l) in got.layers.iter().enumerate() {
                        let img = Image::from_normalized(w, h, ChannelLayout::Rgba, SampleType::U8, l).expect("image");
                        std::fs::write(kept.join(format!("{i}.png")), photocraft_codecs::encode(&img, Format::Png, &EncodeOptions::default()).expect("png")).expect("write");
                    }
                    println!("Google's layers matched the page {:.2}", got.matched);
                    Ok(got)
                });
            }
            photocraft_engine::split_layers_cmds::split_with(&mut s, &json!({"prompt": rest.first().cloned().unwrap_or_default(), "method": "complete"}), ask)
        }
        _ => panic!("mode is object, page or split"),
    };
    println!("{mode}: {:?} in {:.1} s, Google billed ${:.4}", r, started.elapsed().as_secs_f32(), photocraft_ml::gemini::billed());
    let r = r.expect("the command");
    let doc = s.active().expect("doc").doc.clone();
    save(&out.join("composite.png"), &doc);
    match mode.as_str() {
        "object" | "page" => {
            let id = r["layer"].as_u64().expect("layer");
            save(&out.join("layer.png"), &only(&doc, &|l| l.id.0 == id));
            if let Some(mask) = doc.layers.iter().find(|l| l.id.0 == id).and_then(|l| l.mask.clone()) {
                let mut m = Vec::new();
                mask.surface.read_region_into(doc.bounds(), &mut m);
                let grey: Vec<f32> = m.iter().flat_map(|v| [*v, *v, *v]).collect();
                let img = Image::from_normalized(doc.size.width, doc.size.height, ChannelLayout::Rgb, SampleType::U8, &grey).expect("image");
                std::fs::write(out.join("mask.png"), photocraft_codecs::encode(&img, Format::Png, &EncodeOptions::default()).expect("png")).expect("write");
                let mut bare = (*doc).clone();
                for l in bare.layers.iter_mut().filter(|l| l.id.0 == id) {
                    l.mask = None;
                }
                save(&out.join("answer.png"), &bare);
            }
        }
        _ => {
            let names: Vec<String> = doc.layers.last().and_then(|g| g.children()).map(|c| c.iter().map(|l| l.name.clone()).collect()).unwrap_or_default();
            for (i, name) in names.iter().enumerate() {
                save(&out.join(format!("{i}-{}.png", name.replace(['(', ')', ' '], ""))), &only(&doc, &|l| &l.name == name));
            }
            save(&out.join("background-only.png"), &only(&doc, &|l| l.name == "Background"));
            // Each layer but the background hidden in turn: what shows behind it.
            for name in names.iter().skip(1) {
                save(&out.join(format!("without-{}.png", name.replace(['(', ')', ' '], ""))), &only(&doc, &|l| &l.name != name));
            }
        }
    }
}
