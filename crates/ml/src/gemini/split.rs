//! A flat drawing split into layers by Nano Banana 3 (user request, 2026-12-09: "split an image
//! into multiple layers"), two ways:
//!
//! - [`decompose`]: Nano Banana 3's own layer decomposition (Google's image-generation docs, read
//!   2026-12-09): the page and words in, 3 to 6 full-canvas PNG layers out, the first the
//!   background with everything in front removed and drawn in, the others each a figure or object
//!   on transparency. The words also ask for each layer's element to be drawn whole where
//!   another covers it (the docs promise that only for the background), so a layer can be moved
//!   without leaving a hole in the one behind (user request: "move layers around a little
//!   without it just being cut off behind"). The layers are placed on the page as one (scale and
//!   shift found from all of them together) and their colours matched to the page.
//! - [`split`]: a map with each layer one flat colour of [`PALETTE`], from the background to the
//!   nearest; only the background is filled behind (a removal, [`super::fill`]). Cheaper.
//!
//! The model redraws everything it is sent, so either way its pixels are used only where the
//! user's are hidden; where a layer is seen, it is the user's own pixels.

use photocraft_geom::Rect;
use photocraft_raster::Interrupt;

use super::flats::{Flats, drawn_via};
use super::{Crop, MARKERS, Placement, Transport, Version, answer_images, availability, decode_rgba, frame, key, levels, place, post, post_for, resize, send_size};
use crate::MlError;

/// How long a layer decomposition may take (Google: "several minutes"; its docs ask for at
/// least 300 s).
const DECOMPOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(480);
/// Least match of the layers, all together, to the page.
const MIN_LAYER_MATCH: f64 = 0.5;

/// The words of a decomposition; `extra` is what the user added about the picture.
pub(crate) fn layer_words(extra: &str) -> String {
    let extra = super::typed(extra);
    let base = "Decompose this image into separate full-canvas registered layers, between 3 and 6 in all, keeping every element at \
its EXACT original pixel coordinates and scale (do not re-center, enlarge, or crop any layer): (1) the clean, fully inpainted \
background, with every character, figure and object in front of it removed and the scenery, ground and sky behind them drawn in; \
then, from the farthest to the nearest, each character or figure (with its hair, clothes and everything it holds or wears) and \
each large object or prop that stands apart from them or in front of them, isolated at its exact original position and size on a \
transparent background. Draw every layer's element whole: where another element in front of it covers part of it, draw that \
hidden part as well, as it would look if the element in front were not there, in exactly the same style, line work and colours. \
Everything of an element that can be seen in the image stays exactly as it is.";
    if extra.is_empty() { base.to_string() } else { format!("{base}\nAbout this picture: {extra}") }
}

/// Nano Banana 3's layers of a page: each `w` × `h`, interleaved straight RGBA (sRGB), the
/// background first and opaque, then from back to front; and how well they line up with the page.
#[derive(Clone, Debug)]
pub struct Decomposed {
    pub layers: Vec<Vec<f32>>,
    pub matched: f64,
}

/// Ask Nano Banana 3 for the layers of `page` (interleaved sRGB, `size` large). Billed: each
/// layer is a 2K picture, and the model thinks hard first.
pub fn decompose(page: Vec<f32>, size: (u32, u32), extra: &str, ctl: &Interrupt) -> Result<Decomposed, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    decompose_via(page, size, extra, ctl, &mut |body, ctl| post_for(&key, body, ctl, DECOMPOSE_WAIT))
}

/// The request's body: the picture first, then the words, PNG answers (so the layers keep their
/// transparency; the docs: leave `background` unset), high thinking (the docs: for complex
/// occlusions).
pub(crate) fn layer_body(png_base64: &str, words: &str, ratio: &str) -> String {
    serde_json::json!({
        "model": Version::V3.id(),
        "store": false,
        "input": [
            {"type": "image", "mime_type": "image/png", "data": png_base64},
            {"type": "text", "text": words},
        ],
        "generation_config": {"thinking_level": "high"},
        "response_format": {"type": "image", "aspect_ratio": ratio, "mime_type": "image/png", "image_size": "2K"},
    })
    .to_string()
}

pub(crate) fn decompose_via(page: Vec<f32>, (w, h): (u32, u32), extra: &str, ctl: &Interrupt, send: &mut Transport<'_>) -> Result<Decomposed, MlError> {
    use base64::Engine as _;
    let n = w as usize * h as usize;
    if w == 0 || h == 0 || page.len() != 3 * n {
        return Err(MlError::BadInput("the page doesn't match its size".into()));
    }
    ctl.check()?;
    let (ratio, fw, fh) = frame(w, h);
    let (ox, oy) = ((fw - w) / 2, (fh - h) / 2);
    let around = Rect::from_xywh(-i32::try_from(ox).unwrap_or(0), -i32::try_from(oy).unwrap_or(0), fw, fh);
    let crop = Crop { rect: Rect::from_xywh(0, 0, w, h), frame: around, ratio, send: send_size(fw, fh), rgb: page, hole: vec![false; n], marker: MARKERS.len() };
    let (sw, sh) = crop.send;
    let failed = |e: photocraft_codecs::CodecError| MlError::BadInput(format!("couldn't make the image to send ({e})"));
    let img = photocraft_codecs::Image::from_normalized(sw, sh, photocraft_codecs::ChannelLayout::Rgb, photocraft_codecs::SampleType::U8, &crop.picture())
        .map_err(failed)?;
    let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).map_err(failed)?;
    let body = layer_body(&base64::engine::general_purpose::STANDARD.encode(&png), &layer_words(extra), ratio);
    let started = std::time::Instant::now();
    let answer = send(&body, ctl).inspect_err(|e| {
        if *e != MlError::Cancelled {
            log::warn!("[ml] layers: {e}")
        }
    })?;
    ctl.check()?;
    let mut images = Vec::new();
    for bytes in answer_images(&answer)? {
        images.push(decode_rgba(&bytes)?);
    }
    log::info!(
        "[ml] layers: sent {sw} x {sh} ({ratio}), answered {} images ({}) in {:.1} s",
        images.len(),
        images.iter().map(|(_, w, h)| format!("{w} x {h}")).collect::<Vec<_>>().join(", "),
        started.elapsed().as_secs_f32()
    );
    if images.len() < 2 {
        return Err(MlError::Inference(format!("Google sent {} layer(s), not a background and the layers in front of it: try again (each try is billed)", images.len())));
    }
    // All at the first one's size.
    let (_, aw, ah) = images[0];
    let mut layers: Vec<Vec<f32>> = images.into_iter().map(|(px, iw, ih)| if (iw, ih) == (aw, ah) { px } else { resize_rgba(&px, (iw, ih), (aw, ah)) }).collect();
    // The background is the opaque one (the first, as the docs say, unless it isn't).
    let opacity = |l: &[f32]| l.iter().skip(3).step_by(4).map(|a| f64::from(*a)).sum::<f64>() / (aw * ah) as f64;
    if opacity(&layers[0]) < 0.95
        && let Some(i) = (1..layers.len()).max_by(|a, b| opacity(&layers[*a]).total_cmp(&opacity(&layers[*b])))
        && opacity(&layers[i]) > opacity(&layers[0])
    {
        let bg = layers.remove(i);
        layers.insert(0, bg);
    }
    // Where they lie on the page: found from all of them together, over white.
    let mut together = vec![1.0f32; aw * ah * 3];
    for l in &layers {
        for (to, px) in together.as_chunks_mut::<3>().0.iter_mut().zip(l.as_chunks::<4>().0.iter()) {
            let a = px[3].clamp(0.0, 1.0);
            for c in 0..3 {
                to[c] = to[c] * (1.0 - a) + px[c] * a;
            }
        }
    }
    let (_, placed, matched) = crop.framed_answer(&together, aw, ah);
    log::info!("[ml] layers: placed at scale {:.4}, shift {:.2}, {:.2}, match {matched:.2}", placed.scale, placed.dx, placed.dy);
    if matched < MIN_LAYER_MATCH {
        return Err(MlError::Inference(format!(
            "Google's layers don't line up with the page (it changed the framing; {:.0} % match): try again (each try is billed)",
            matched.max(0.0) * 100.0
        )));
    }
    let mut out: Vec<Vec<f32>> = layers.iter().map(|l| on_page(&crop, l, (aw, ah), placed)).collect();
    match_colours(&mut out, &crop.rgb);
    Ok(Decomposed { layers: out, matched })
}

/// Straight RGBA `px` (`from`) at `to`, resampled premultiplied (so a transparent edge doesn't
/// darken).
fn resize_rgba(px: &[f32], (fw, fh): (usize, usize), (tw, th): (usize, usize)) -> Vec<f32> {
    let (rgb, alpha) = premultiplied(px);
    let (rgb, alpha) = (resize(&rgb, fw, fh, tw, th), resize(&alpha, fw, fh, tw, th));
    straight(&rgb, &alpha)
}

/// Premultiplied RGB, and the alpha as a grey RGB picture (for the 3-channel resamplers).
fn premultiplied(px: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut rgb = Vec::with_capacity(px.len() / 4 * 3);
    let mut alpha = Vec::with_capacity(px.len() / 4 * 3);
    for p in px.as_chunks::<4>().0 {
        let a = p[3].clamp(0.0, 1.0);
        rgb.extend([p[0] * a, p[1] * a, p[2] * a]);
        alpha.extend([a; 3]);
    }
    (rgb, alpha)
}

fn straight(rgb: &[f32], alpha: &[f32]) -> Vec<f32> {
    rgb.as_chunks::<3>().0.iter()
        .zip(alpha.as_chunks::<3>().0.iter())
        .flat_map(|(c, a)| {
            let a = a[0].clamp(0.0, 1.0);
            let un = |v: f32| if a > 1e-4 { (v / a).clamp(0.0, 1.0) } else { 0.0 };
            [un(c[0]), un(c[1]), un(c[2]), a]
        })
        .collect()
}

/// A layer (`aw` × `ah`) on the page: scaled back to the frame, placed by `p`, cut to the page.
fn on_page(crop: &Crop, layer: &[f32], (aw, ah): (usize, usize), p: Placement) -> Vec<f32> {
    let (fw, fh) = (crop.frame.width() as usize, crop.frame.height() as usize);
    let (w, h) = (crop.rect.width() as usize, crop.rect.height() as usize);
    let cover = (aw as f64 / fw as f64).max(ah as f64 / fh as f64);
    let (rw, rh) = (((aw as f64 / cover).round() as usize).max(1), ((ah as f64 / cover).round() as usize).max(1));
    let (rgb, alpha) = premultiplied(layer);
    let rgb = place(&resize(&rgb, aw, ah, rw, rh), rw, rh, fw, fh, p);
    let alpha = place(&resize(&alpha, aw, ah, rw, rh), rw, rh, fw, fh, p);
    let framed = straight(&rgb, &alpha);
    let (ox, oy) = ((crop.rect.x0 - crop.frame.x0) as usize, (crop.rect.y0 - crop.frame.y0) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let start = ((y + oy) * fw + ox) * 4;
        out.extend_from_slice(framed.get(start..start + w * 4).unwrap_or(&vec![0.0; w * 4]));
    }
    out
}

/// Each layer's colours matched to the page's where it is the one seen (opaque, nothing in front).
fn match_colours(layers: &mut [Vec<f32>], page: &[f32]) {
    let n = page.len() / 3;
    for k in 0..layers.len() {
        let step = (n / 200_000).max(1);
        let seen: Vec<usize> = (0..n)
            .step_by(step)
            .filter(|&i| layers[k].get(4 * i + 3).is_some_and(|a| *a > 0.95) && layers[k + 1..].iter().all(|f| f.get(4 * i + 3).is_none_or(|a| *a < 0.05)))
            .collect();
        if seen.len() < 64 {
            continue;
        }
        let fit = [0, 1, 2].map(|c| {
            let (o, a): (Vec<f64>, Vec<f64>) = seen.iter().map(|&i| (f64::from(page[3 * i + c]), f64::from(layers[k][4 * i + c]))).unzip();
            levels(o, a)
        });
        for px in layers[k].as_chunks_mut::<4>().0 {
            for (v, (from, gain, to)) in px.iter_mut().take(3).zip(fit) {
                *v = (to + (*v - from) * gain).clamp(0.0, 1.0);
            }
        }
    }
}

/// The layers' colours, back to front, and their names in the request. Index 0 is the background.
pub const PALETTE: [([f32; 3], &str); 6] = [
    ([0.0, 0.0, 1.0], "pure blue (#0000FF)"),
    ([1.0, 0.0, 0.0], "pure red (#FF0000)"),
    ([1.0, 1.0, 0.0], "pure yellow (#FFFF00)"),
    ([0.0, 1.0, 0.0], "pure green (#00FF00)"),
    ([1.0, 0.0, 1.0], "pure magenta (#FF00FF)"),
    ([0.0, 1.0, 1.0], "pure cyan (#00FFFF)"),
];
/// A colour of the answer farther than this from every palette colour is background.
const UNKNOWN: f32 = 0.6;

/// The request's words; `extra` is what the user added about the picture.
pub(crate) fn words(extra: &str) -> String {
    let order: Vec<&str> = PALETTE.iter().skip(1).map(|(_, n)| *n).collect();
    let extra = super::typed(extra);
    let base = format!(
        "Split this picture into depth layers, as for a parallax animation or a cut-out puppet show. The background is everything \
behind the figures: sky, scenery, walls, floor and the paper itself. In front of it are between 2 and 5 separate layers: each \
character or figure is one layer, with its hair, clothes and everything it holds or wears, and each large object standing in front \
of a character or apart from them is one layer. Remake the picture as a flat map in which every layer is one solid colour that \
covers exactly its silhouette, including its outline. The background is {}. The layers in front of it are coloured, from the \
farthest to the nearest, {}, using as many of these colours as there are layers, in that order. No lines, outlines, shading, \
text or other colours. Exactly the same framing, positions and silhouettes as the picture.",
        PALETTE[0].1,
        order.join(", then ")
    );
    if extra.is_empty() { base } else { format!("{base}\nAbout this picture: {extra}") }
}

/// Ask for the layer map of `page` (interleaved sRGB, `size` large). Billed: one 2K picture.
pub fn split(page: Vec<f32>, size: (u32, u32), extra: &str, ctl: &Interrupt) -> Result<Flats, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    split_via(page, size, extra, ctl, &mut |body, ctl| post(&key, body, ctl))
}

pub(crate) fn split_via(page: Vec<f32>, size: (u32, u32), extra: &str, ctl: &Interrupt, send: &mut Transport<'_>) -> Result<Flats, MlError> {
    drawn_via(page, size, &words(extra), "layer map", ctl, send)
}

/// The palette index (0 the background, higher nearer) of each pixel of a `w` × `h` page in the
/// model's map: its colour where the page pixel lies on it, the nearest palette colour (an
/// unknown colour, such as a speech bubble left white, is background).
pub fn labels(map: &Flats, (w, h): (usize, usize)) -> Vec<u8> {
    let (aw, ah) = map.size;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f64 * map.scale + map.dx).round().clamp(0.0, aw.saturating_sub(1) as f64) as usize;
            let v = (y as f64 * map.scale + map.dy).round().clamp(0.0, ah.saturating_sub(1) as f64) as usize;
            let k = 3 * (v * aw + u);
            let c = [0, 1, 2].map(|i| map.rgb.get(k + i).copied().unwrap_or(0.0));
            let (best, d) = PALETTE
                .iter()
                .enumerate()
                .map(|(i, (p, _))| (i, c.iter().zip(p).map(|(a, b)| (a - b).powi(2)).sum::<f32>().sqrt()))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((0, 0.0));
            out.push(if d > UNKNOWN { 0 } else { best as u8 });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_give_the_colours_back_to_front() {
        let w = words(" the cat too ");
        assert!(w.contains("The background is pure blue (#0000FF)"), "{w}");
        assert!(w.contains("pure red (#FF0000), then pure yellow (#FFFF00), then pure green"), "{w}");
        assert!(w.ends_with("About this picture: the cat too"));
        assert!(!words("").contains("About this picture"));
    }

    /// A white page with a grey square partly behind a red bar. Google's answer (stand-in): three
    /// layers at twice the size, the background a little grey, the square whole. They come back
    /// on the page, in order, the square's hidden part kept, the background's tone matched.
    #[test]
    fn google_layers_come_back_placed_on_the_page_with_the_hidden_parts() {
        use base64::Engine as _;
        let (w, h) = (120usize, 80usize);
        let at = |x: usize, y: usize| -> [f32; 3] {
            if (50..90).contains(&x) && (40..70).contains(&y) {
                [0.9, 0.1, 0.1]
            } else if (30..70).contains(&x) && (20..60).contains(&y) {
                [0.5, 0.5, 0.5]
            } else {
                [1.0, 1.0, 1.0]
            }
        };
        let page: Vec<f32> = (0..w * h).flat_map(|k| at(k % w, k / w)).collect();
        let png = |px: &[f32], w: usize, h: usize| {
            let img = photocraft_codecs::Image::from_normalized(w as u32, h as u32, photocraft_codecs::ChannelLayout::Rgba, photocraft_codecs::SampleType::U8, px).unwrap();
            base64::engine::general_purpose::STANDARD.encode(photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &photocraft_codecs::EncodeOptions::default()).unwrap())
        };
        let mut asked = serde_json::Value::Null;
        let got = decompose_via(page, (w as u32, h as u32), "the bar", &Interrupt::NONE, &mut |body, _| {
            asked = serde_json::from_str(body).unwrap();
            let layer = |f: &dyn Fn(usize, usize) -> [f32; 4]| -> Vec<f32> { (0..4 * w * h).flat_map(|k| f(k % (2 * w) / 2, k / (2 * w) / 2)).collect() };
            let bg = layer(&|_, _| [0.9, 0.9, 0.9, 1.0]);
            let square = layer(&|x, y| if (30..70).contains(&x) && (20..60).contains(&y) { [0.5, 0.5, 0.5, 1.0] } else { [0.0; 4] });
            let bar = layer(&|x, y| if (50..90).contains(&x) && (40..70).contains(&y) { [0.9, 0.1, 0.1, 1.0] } else { [0.0; 4] });
            let content: Vec<serde_json::Value> =
                [bg, square, bar].iter().map(|l| serde_json::json!({"type": "image", "mime_type": "image/png", "data": png(l, 2 * w, 2 * h)})).collect();
            Ok(serde_json::json!({"steps": [{"type": "model_output", "content": content}]}).to_string())
        })
        .unwrap();
        assert_eq!(asked["input"][0]["type"], "image", "the picture first");
        assert!(asked["input"][1]["text"].as_str().unwrap().contains("draw that hidden part as well") && asked["input"][1]["text"].as_str().unwrap().ends_with("About this picture: the bar"));
        assert_eq!((&asked["generation_config"]["thinking_level"], &asked["response_format"]["mime_type"]), (&serde_json::json!("high"), &serde_json::json!("image/png")));
        assert!(asked["response_format"].get("background").is_none());
        assert_eq!(got.layers.len(), 3);
        assert!(got.matched > 0.9, "{}", got.matched);
        let px = |l: usize, x: usize, y: usize| &got.layers[l][4 * (y * w + x)..4 * (y * w + x) + 4];
        assert!(px(0, 5, 5)[0] > 0.97, "the background's tone matched to the paper: {:?}", px(0, 5, 5));
        assert!(px(1, 60, 50)[3] > 0.95 && (px(1, 60, 50)[0] - 0.5).abs() < 0.05, "the square behind the bar: {:?}", px(1, 60, 50));
        assert!(px(1, 10, 10)[3] < 0.05);
        assert!(px(2, 80, 60)[3] > 0.95 && px(2, 80, 60)[0] > 0.8);
        let e = decompose_via(vec![1.0; 3 * w * h], (w as u32, h as u32), "", &Interrupt::NONE, &mut |_, _| {
            Ok(serde_json::json!({"steps": [{"type": "model_output", "content": [{"type": "image", "data": png(&[1.0; 4], 1, 1)}]}]}).to_string())
        })
        .unwrap_err();
        assert!(e.to_string().contains("sent 1 layer"), "{e}");
    }

    /// A map twice the page's size: each page pixel takes the colour where it lies, white is background.
    #[test]
    fn each_pixel_takes_the_nearest_colour_of_the_map() {
        let (aw, ah) = (8usize, 4usize);
        let rgb: Vec<f32> = (0..aw * ah)
            .flat_map(|k| match k % aw {
                0..=1 => [0.1, 0.0, 0.9],
                2..=3 => [0.95, 0.05, 0.0],
                4..=5 => [0.9, 0.9, 0.1],
                _ => [1.0, 1.0, 1.0],
            })
            .collect();
        let map = Flats { rgb, size: (aw, ah), scale: 2.0, dx: 0.5, dy: 0.5 };
        assert_eq!(labels(&map, (4, 2)), [0, 1, 2, 0, 0, 1, 2, 0]);
    }
}
