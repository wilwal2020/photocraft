//! Scratch: a PSD's visible picture with the named layers hidden, as PNG.
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let mut doc = photocraft_io::import("a.psd", &std::fs::read(&a[0]).unwrap()).unwrap().document;
    let hide: Vec<photocraft_doc::LayerId> = doc.walk().into_iter().filter(|(_, _, l)| a[2..].contains(&l.name)).map(|(_, _, l)| l.id).collect();
    for id in hide { doc.layer_mut(id).unwrap().visible = false; }
    let c = doc.bounds();
    let buf = photocraft_compose::render(&doc, c);
    let rgb: Vec<f32> = buf.px.iter().flat_map(|p| { let al = p[3].clamp(0.0, 1.0); [0, 1, 2].map(|i| p[i].clamp(0.0, 1.0) * al + 1.0 - al) }).collect();
    let img = photocraft_codecs::Image::from_normalized(c.width(), c.height(), photocraft_codecs::ChannelLayout::Rgb, photocraft_codecs::SampleType::U8, &rgb).unwrap();
    std::fs::write(&a[1], photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).unwrap()).unwrap();
}
