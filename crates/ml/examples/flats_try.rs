//! Scratch (paid, one 2K picture a run): Make Flat Colors' request with words from a file.
//! `flats_try page.png words.txt|- answer.png` ("-": the words in use). The answer is saved as the
//! model drew it, for replaying with `saved_answers_on_pages`.
use photocraft_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use photocraft_raster::Interrupt;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let img = photocraft_codecs::decode(&std::fs::read(&a[0]).expect("page")).expect("decode");
    let (w, h) = (img.width(), img.height());
    let px = img.to_normalized();
    let ch = px.len() / (w as usize * h as usize);
    let rgb: Vec<f32> = px.chunks_exact(ch).flat_map(|c| if ch >= 3 { [c[0], c[1], c[2]] } else { [c[0]; 3] }).collect();
    let words = if a[1] == "-" { photocraft_ml::gemini::flats::flats_words(false, "") } else { std::fs::read_to_string(&a[1]).expect("words") };
    let t = std::time::Instant::now();
    match photocraft_ml::gemini::flats::flats_worded(rgb, (w, h), &words, &Interrupt::NONE) {
        Ok(f) => {
            let im = Image::from_normalized(f.size.0 as u32, f.size.1 as u32, ChannelLayout::Rgb, SampleType::U8, &f.rgb).expect("image");
            std::fs::write(&a[2], photocraft_codecs::encode(&im, Format::Png, &EncodeOptions::default()).expect("png")).expect("write");
            println!("ok {} x {} in {:.1} s", f.size.0, f.size.1, t.elapsed().as_secs_f32());
        }
        Err(e) => println!("error after {:.1} s: {e}", t.elapsed().as_secs_f32()),
    }
}
