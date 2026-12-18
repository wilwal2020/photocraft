//! Flat colours for line art by Nano Banana 3 (user request, 2026-12-09): the page sent whole, a
//! picture of it in solid shapes without lines back.
//!
//! The wording (2026-12-11) asks for a colorist's flats with every component its own colour, small
//! parts named one by one, after the user's own plain request ("distinct colors for every different
//! component") kept a hip pouch, its strap, ring and the scissors on it apart where the earlier
//! wording made them one. Said that plainly it kept lines, lettering and invented teeth on manga
//! pages and painted speech bubbles, so the earlier rules stay: no lines of any kind, nothing without
//! an outline, bubbles and margins white, letters left out. On four pages it gave 15–49 flats where
//! the earlier wording gave 17–27 on three of them, with the bubbles still white. The earlier
//! wording (the fifth of five tried on six pages) found that distinct colours rather than natural
//! ones stop the model inventing things, and that "paper cut-outs" is what gets rid of the lines.

use photocraft_geom::Rect;
use photocraft_raster::Interrupt;

use super::{Crop, MARKERS, Transport, Version, answer_image, availability, body, decode_answer, frame, key, post, send_size};
use crate::MlError;

const CUT_OUTS: &str = "Make the flat color layer for this line art, the way a colorist flats a page before shading: a lineless map of solid shapes, one uniform colour each, touching each other directly with hard, smooth edges, like a collage of paper cut-outs. It goes under the original line art, so it has exactly the same framing, positions and silhouettes.";
const DISTINCT: &str = "Every separate component gets its own distinct, bright, saturated colour, no two alike and none black, dark, grey or white.";
const NATURAL: &str = "Every separate component gets one natural colour that suits it, as in the official coloured version if you know it. Neighbouring components always have colours that can clearly be told apart, also pale skin next to white or cream clothes. No component is black: black hair or clothes are dark grey, navy or brown, so the black line art stays visible on them.";
const THINGS: &str = "The components are: the skin (face, ears, neck, arms and hands together); the hair (strands, highlights and black parts together); the whites of the eyes; the irises; each piece of clothing; and each small part on its own: every strap, belt, buckle, pouch, ring, collar, choker, armband, lace, button, zip, clasp, prop and weapon, and each background object. All parts of the same component have exactly the same colour, also where something in front cuts them apart: a pair of boots, two sleeves, a braid behind the body.
There are no lines of any kind, neither black nor in a darker shade of the colour around them: no outlines, hair strands, wrinkles, folds, hatching, screentone or panel borders. No shading, gradients or texture. Nothing is added that has no outline in the drawing, such as teeth in a closed mouth, lips, jewellery or patterns. Every speech bubble and caption box stays an empty, pure white shape; page margins and the gaps between panels are pure white too. Letters are left out: the shape they are on continues behind them. An empty background is one single colour.";

/// The second look (user request, 2026-12-11: "a second pass that evaluates the result of the
/// first one"): the drawing and the first map go back, the map to be corrected.
const REVIEW: &str = "The first image is a line drawing. The second image is a flat colour map made from it, to go under the line art: solid shapes of one uniform colour each, one colour per thing. The map has mistakes. Return the corrected map, with exactly the same framing as both images and the same colours:
- Where a colour crosses an outline of the drawing into the neighbouring area, or stops short of the outline, move the border onto the outline.
- Where an area closed by outlines is split into two or more colours but is all one thing, give it that thing's one colour.
- All parts of the same thing have exactly the same colour, also where something in front cuts them apart. Two different things never share a colour: give one of them a new colour of its own.
- Fill any part left white or empty that is not a speech bubble, caption box, page margin or gap between panels.
Everything that is already right stays exactly as it is, colour for colour. The map has no lines of any kind, no outlines, shading, texture or letters.";

/// What the model drew, and where the page lies on it: the page's pixel centre `x` is at
/// `x · scale + dx`.
#[derive(Clone, Debug)]
pub struct Flats {
    /// Interleaved sRGB.
    pub rgb: Vec<f32>,
    pub size: (usize, usize),
    pub scale: f64,
    pub dx: f64,
    pub dy: f64,
}

/// The request's words; `extra` is what the user added.
pub(crate) fn words(natural: bool, extra: &str) -> String {
    let colours = if natural { NATURAL } else { DISTINCT };
    let extra = super::typed(extra);
    if extra.is_empty() { format!("{CUT_OUTS}\n{colours}\n{THINGS}") } else { format!("{CUT_OUTS}\n{colours}\n{THINGS}\nAbout this drawing: {extra}") }
}

/// Ask for the flats of `page` (interleaved sRGB, `size` large). Billed: one 2K picture.
pub fn flats(page: Vec<f32>, size: (u32, u32), natural: bool, extra: &str, ctl: &Interrupt) -> Result<Flats, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    flats_via(page, size, natural, extra, ctl, &mut |body, ctl| post(&key, body, ctl))
}

/// [`flats`] asked in other words (for trying wordings; billed the same).
#[doc(hidden)]
pub fn flats_worded(page: Vec<f32>, size: (u32, u32), asked: &str, ctl: &Interrupt) -> Result<Flats, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    drawn_via(page, size, asked, "flat colours", ctl, &mut |body, ctl| post(&key, body, ctl))
}

/// The words [`flats`] asks with.
#[doc(hidden)]
pub fn flats_words(natural: bool, extra: &str) -> String {
    words(natural, extra)
}

pub(crate) fn flats_via(
    page: Vec<f32>,
    size: (u32, u32),
    natural: bool,
    extra: &str,
    ctl: &Interrupt,
    send: &mut Transport<'_>,
) -> Result<Flats, MlError> {
    drawn_via(page, size, &words(natural, extra), "flat colours", ctl, send)
}

/// The words the second look asks with.
pub(crate) fn review_words(natural: bool, extra: &str) -> String {
    let colours = if natural { NATURAL } else { DISTINCT };
    let extra = super::typed(extra);
    if extra.is_empty() { format!("{REVIEW}\n{colours}\n{THINGS}") } else { format!("{REVIEW}\n{colours}\n{THINGS}\nAbout this drawing: {extra}") }
}

/// A second look at `first` (what [`flats`] answered for `page`): the drawing and that map go
/// back, and the model returns the map corrected. Billed: one more 2K picture.
pub fn review(page: Vec<f32>, size: (u32, u32), first: &Flats, natural: bool, extra: &str, ctl: &Interrupt) -> Result<Flats, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    drawn_with(page, size, Some(first), &review_words(natural, extra), "flat colours, second look", ctl, &mut |body, ctl| post(&key, body, ctl))
}

/// The page sent whole with `asked` (no mask, always 2K), and the picture the model drew of it,
/// placed. `what` names it in the log.
pub(crate) fn drawn_via(page: Vec<f32>, size: (u32, u32), asked: &str, what: &str, ctl: &Interrupt, send: &mut Transport<'_>) -> Result<Flats, MlError> {
    drawn_with(page, size, None, asked, what, ctl, send)
}

/// [`drawn_via`], with an earlier answer sent after the page (scaled to the same size).
pub(crate) fn drawn_with(
    page: Vec<f32>,
    (w, h): (u32, u32),
    earlier: Option<&Flats>,
    asked: &str,
    what: &str,
    ctl: &Interrupt,
    send: &mut Transport<'_>,
) -> Result<Flats, MlError> {
    use base64::Engine as _;
    if w == 0 || h == 0 || page.len() != 3 * w as usize * h as usize {
        return Err(MlError::BadInput("the page doesn't match its size".into()));
    }
    ctl.check()?;
    let (ratio, fw, fh) = frame(w, h);
    let (ox, oy) = ((fw - w) / 2, (fh - h) / 2);
    let around = Rect::from_xywh(-i32::try_from(ox).unwrap_or(0), -i32::try_from(oy).unwrap_or(0), fw, fh);
    let crop = Crop { rect: Rect::from_xywh(0, 0, w, h), frame: around, ratio, send: send_size(fw, fh), rgb: page, hole: Vec::new(), marker: MARKERS.len() };
    let (sw, sh) = crop.send;
    let failed = |e: photocraft_codecs::CodecError| MlError::BadInput(format!("couldn't make the image to send ({e})"));
    let img = photocraft_codecs::Image::from_normalized(sw, sh, photocraft_codecs::ChannelLayout::Rgb, photocraft_codecs::SampleType::U8, &crop.picture())
        .map_err(failed)?;
    let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).map_err(failed)?;
    let mut pngs = vec![base64::engine::general_purpose::STANDARD.encode(&png)];
    if let Some(e) = earlier {
        if e.rgb.len() != 3 * e.size.0 * e.size.1 {
            return Err(MlError::BadInput("the earlier answer doesn't match its size".into()));
        }
        let rgb = super::resize(&e.rgb, e.size.0, e.size.1, sw as usize, sh as usize);
        let img = photocraft_codecs::Image::from_normalized(sw, sh, photocraft_codecs::ChannelLayout::Rgb, photocraft_codecs::SampleType::U8, &rgb).map_err(failed)?;
        let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).map_err(failed)?;
        pngs.push(base64::engine::general_purpose::STANDARD.encode(&png));
    }
    // Always 2K: the shapes' edges are what counts, however small the page.
    let asked = body(Version::V3, &pngs, false, asked, ratio, (super::MAX_SEND, super::MAX_SEND));
    let started = std::time::Instant::now();
    let (rgb, aw, ah) = send(&asked, ctl).and_then(|a| decode_answer(&answer_image(&a)?)).inspect_err(|e| {
        if *e != MlError::Cancelled {
            log::warn!("[ml] {what}: {e}")
        }
    })?;
    log::info!("[ml] {what}: sent {sw} x {sh} ({ratio}), answered {aw} x {ah} in {:.1} s", started.elapsed().as_secs_f32());
    Ok(placed(rgb, (aw, ah), (fw, fh), (ox, oy)))
}

/// The answer covers the frame, evenly scaled and centred.
fn placed(rgb: Vec<f32>, (aw, ah): (usize, usize), (fw, fh): (u32, u32), (ox, oy): (u32, u32)) -> Flats {
    let scale = (aw as f64 / f64::from(fw)).max(ah as f64 / f64::from(fh));
    let at = |o: u32, f: u32, a: usize| (f64::from(o) + 0.5 - f64::from(f) / 2.0) * scale + a as f64 / 2.0 - 0.5;
    Flats { rgb, size: (aw, ah), scale, dx: at(ox, fw, aw), dy: at(oy, fh, ah) }
}

/// An earlier answer's image file for a `w` × `h` page, as [`flats`] would give it (free): for
/// trying the separation on saved answers.
#[doc(hidden)]
pub fn saved_flats(answer: &[u8], (w, h): (u32, u32)) -> Result<Flats, MlError> {
    let (rgb, aw, ah) = decode_answer(answer)?;
    let (_, fw, fh) = frame(w, h);
    Ok(placed(rgb, (aw, ah), (fw, fh), ((fw - w) / 2, (fh - h) / 2)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_page_goes_whole_with_the_words_and_comes_back_placed() {
        use base64::Engine as _;
        let mut asked = Value::Null;
        // A 100 × 160 page goes in a frame of a ratio the model makes; the answer is twice as large.
        let got = flats_via(vec![1.0; 3 * 100 * 160], (100, 160), false, " blue hair ", &Interrupt::NONE, &mut |b, _| {
            asked = serde_json::from_str(b).unwrap();
            let png = base64::engine::general_purpose::STANDARD.decode(asked["input"][1]["data"].as_str().unwrap()).unwrap();
            let sent = photocraft_codecs::decode(&png).unwrap();
            let (w, h) = (2 * sent.width(), 2 * sent.height());
            let px = vec![0.5; 3 * w as usize * h as usize];
            let img = photocraft_codecs::Image::from_normalized(w, h, photocraft_codecs::ChannelLayout::Rgb, photocraft_codecs::SampleType::U8, &px).unwrap();
            let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).unwrap();
            let data = base64::engine::general_purpose::STANDARD.encode(png);
            Ok(json!({"steps": [{"type": "model_output", "content": [{"type": "image", "data": data}]}]}).to_string())
        })
        .unwrap();
        assert_eq!((&asked["model"], &asked["response_format"]["image_size"]), (&json!("gemini-nano-banana-3"), &json!("2K")));
        assert_eq!(asked["input"].as_array().unwrap().len(), 2, "no mask");
        let text = asked["input"][0]["text"].as_str().unwrap();
        assert!(text.contains(DISTINCT) && !text.contains(NATURAL) && text.ends_with("About this drawing: blue hair"), "{text}");
        assert!(words(true, "").contains(NATURAL) && !words(true, " ").contains("About this drawing"));
        assert!((got.scale - 2.0).abs() < 0.02, "{}", got.scale);
        // The page's middle is the answer's.
        assert!((49.5 * got.scale + got.dx - (got.size.0 as f64 - 1.0) / 2.0).abs() < 1.1);
        assert!((79.5 * got.scale + got.dy - (got.size.1 as f64 - 1.0) / 2.0).abs() < 1.1);
        assert!(flats_via(vec![1.0; 5], (100, 160), false, "", &Interrupt::NONE, &mut |_, _| Err(MlError::Cancelled)).is_err());
        // The second look sends the page and the first answer, scaled to the page as sent.
        let mut second = Value::Null;
        drawn_with(vec![1.0; 3 * 100 * 160], (100, 160), Some(&got), &review_words(false, ""), "second look", &Interrupt::NONE, &mut |b, _| {
            second = serde_json::from_str(b).unwrap();
            Err(MlError::Cancelled)
        })
        .unwrap_err();
        let images: Vec<_> = second["input"].as_array().unwrap().iter().skip(1).map(|i| i["data"].as_str().unwrap()).collect();
        let size = |d: &str| {
            let i = photocraft_codecs::decode(&base64::engine::general_purpose::STANDARD.decode(d).unwrap()).unwrap();
            (i.width(), i.height())
        };
        assert_eq!(images.len(), 2);
        assert_eq!(size(images[0]), size(images[1]));
        let text = second["input"][0]["text"].as_str().unwrap();
        assert!(text.starts_with(REVIEW) && text.contains(DISTINCT), "{text}");
    }
}
