//! Layer › Split into Layers (user request, 2026-12-09: "the thing that lets you split an image
//! into multiple layers"): a flat picture becomes a group of layers, the background and the
//! figures and objects in front of it, with the background filled in behind them so a figure can
//! be moved.
//!
//! Nano Banana 3 redraws everything it is sent, so its drawing is used only where nothing of the
//! user's exists. Two ways (`method`):
//!
//! - `"complete"` (the default; user request, 2026-12-09: "move layers around a little without
//!   it just being cut off behind"): Nano Banana 3's own layer decomposition
//!   (`photocraft_ml::gemini::split::decompose`), each figure and object drawn whole, the parts
//!   hidden behind others too. Where a layer is seen it is the user's pixels (its outline fitted
//!   to the drawing's lines, `photocraft_algo::layer_split`); Google's drawing fills only what is
//!   hidden, behind the layers in front and behind everything on the background. 3 to 6 pictures
//!   in one request, a few minutes.
//! - `"map"`: a map of the layers (`photocraft_ml::gemini::split::split`) becomes masks on copies
//!   of the user's own pixels, and only the background is drawn behind the figures (a real-mask
//!   fill of the whole page). Two pictures (up to five on a page over 2048 px), a minute or two.

use std::sync::Arc;

use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_color::{ColorMode, PixelFormat, SampleType};
use photocraft_doc::{Layer, LayerMask};
use photocraft_geom::Rect;
use photocraft_ml::MlError;
use photocraft_ml::gemini::flats::Flats;
use photocraft_ml::gemini::split::Decomposed;
use photocraft_ml::inpaint::{Colours, Request};
use photocraft_raster::Interrupt;
use serde_json::{Value, json};

use crate::cmd::retouch_cmds::{SampleLayers, composite_region};
use crate::commands::CommandSpec;
use crate::timings::{Step, Times};
use crate::{EngineError, Result, Session, allocation};

pub const SPLIT_INTO_LAYERS: &str = "layer.splitIntoLayers";

const LABEL: &str = "Split into Layers";
const GROUP: &str = "Split Layers";
/// Largest page, in pixels.
const MAX_PIXELS: u64 = 64 << 20;
/// Pixels of a layer in the model's map within this share of the page's long side of a border
/// are fitted to the drawing again (at least [`MIN_REACH`] px).
const REACH: f64 = 0.004;
const MIN_REACH: usize = 3;
/// Parts of the map smaller than this share of the page are specks.
const SPECK: f64 = 0.0005;
/// How far (px) the area filled behind the figures reaches past them, how much of that fill the
/// background keeps (the rest is the page's own paper), and how far a layer's mask reaches under
/// the layers in front of it.
const BEHIND: f32 = 3.0;
const TAKEN: f32 = 2.0;
const UNDER: f32 = 2.0;
/// The masks' soft edge (a Gaussian's radius, px), outside the layer's own pixels.
const EDGE: f32 = 0.6;

/// Asks for the layer map of a page (interleaved sRGB) with the user's notes.
pub type AskMap = dyn Fn(Vec<f32>, (u32, u32), &str, &Interrupt) -> std::result::Result<Flats, MlError> + Send;
/// Fills the request's hole (what lies behind the figures).
pub type AskFill = dyn Fn(&Request, &mut dyn FnMut(Rect) -> Vec<f32>, &Interrupt) -> std::result::Result<Vec<f32>, MlError> + Send;
/// Asks for the layers of a page (interleaved sRGB) with the user's notes, each drawn whole.
pub type AskLayers = dyn Fn(Vec<f32>, (u32, u32), &str, &Interrupt) -> std::result::Result<Decomposed, MlError> + Send;

/// What the job asks Google, one way or the other (public for the live-try example, which keeps
/// Google's answer to try again on for free).
#[doc(hidden)]
pub struct Ask {
    pub map: Box<AskMap>,
    pub fill: Box<AskFill>,
    pub layers: Box<AskLayers>,
}

/// The most layers in front of the background kept from Google's answer (it gives 2 to 5).
const MOST_LAYERS: usize = 8;
/// A layer of Google's is there where it is at least this opaque.
const THERE: f32 = 0.5;
/// Where layers of Google's overlap, the one seen is the nearest whose colours are within this
/// much (mean per channel, 0 to 1) of the best match to the page, over a [`MATCH_RADIUS`] px blur.
const MATCH_MARGIN: f32 = 0.06;
const MATCH_RADIUS: f32 = 2.0;

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: SPLIT_INTO_LAYERS.into(), msg: msg.into() }
}

/// What Google billed for one 2K picture with the page sent along (live, 2026-12-09: $0.061 to
/// $0.066; the list price of the picture alone is `gemini::PRICE_2K`, $0.050).
const PER_PICTURE: f64 = 0.065;

/// What a split of a `w` × `h` page is expected to cost (USD), least and most: the map, and the
/// fill behind the figures, one 2K picture each; on a page larger than 2048 px the fill goes in
/// up to four parts (each figure or object far from the others its own, sharper).
/// What complete layers are expected to cost (USD), least and most: 3 to 6 pictures of 2K at
/// the list price ($0.0504 each, `gemini::PRICE_2K`), and the model's thinking.
pub fn price_layers() -> (f64, f64) {
    const THINKING: f64 = 0.03;
    (3.0 * photocraft_ml::gemini::PRICE_2K + THINKING, 6.0 * photocraft_ml::gemini::PRICE_2K + THINKING)
}

pub fn price(fill_behind: bool, (w, h): (u32, u32)) -> (f64, f64) {
    let one = PER_PICTURE;
    match (fill_behind, w.max(h) > photocraft_ml::gemini::MAX_SEND) {
        (false, _) => (one, one),
        (true, false) => (2.0 * one, 2.0 * one),
        (true, true) => (2.0 * one, 5.0 * one),
    }
}

fn split_into_layers(s: &mut Session, p: &Value) -> Result<Value> {
    photocraft_ml::gemini::availability().map_err(|e| bad(e.to_string()))?;
    split_with(s, p, google())
}

/// The real requests to Google.
#[doc(hidden)]
pub fn google() -> Ask {
    let fill: Box<AskFill> = Box::new(|req, read, ctl| {
        use photocraft_ml::gemini::{Area, Intent, Mark, Options, Version};
        photocraft_ml::gemini::fill(req, read, "", Options { version: Version::V3, mark: Mark::Mask, area: Area::Page, intent: Intent::Remove }, ctl)
    });
    Ask {
        map: Box::new(photocraft_ml::gemini::split::split),
        fill,
        layers: Box::new(photocraft_ml::gemini::split::decompose),
    }
}

/// One layer made: its name, where its pixels go and they (the document's format), its mask.
struct Made {
    name: String,
    rect: Rect,
    data: Vec<f32>,
    mask: Option<LayerMask>,
}

#[doc(hidden)]
pub fn split_with(s: &mut Session, p: &Value, ask: Ask) -> Result<Value> {
    enabled(s).map_err(bad)?;
    let Ask { map: ask_map, fill: ask_fill, layers: ask_layers } = ask;
    let extra = p.get("prompt").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let complete = match p.get("method") {
        None | Some(Value::Null) => true,
        Some(Value::String(m)) if m == "complete" => true,
        Some(Value::String(m)) if m == "map" => false,
        Some(v) => return Err(bad(format!("`method` is \"complete\" or \"map\", not {v}"))),
    };
    let fill_behind = match p.get("fillBehind") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(v) => return Err(bad(format!("`fillBehind` is true or false, not {v}"))),
    };
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    let canvas = doc.bounds();
    if u64::from(canvas.width()) * u64::from(canvas.height()) > MAX_PIXELS {
        return Err(bad("the picture is too large (at most 67 megapixels)"));
    }
    let of = (canvas.width(), canvas.height());
    let request = |what| Step::request(what, photocraft_ml::gemini::Version::V3.name(), of, &extra);
    let mut steps = vec![Step::local("split.look", "", of)];
    if complete {
        steps.extend([request("split.layers"), Step::local("split.fit", "", of)]);
    } else {
        steps.extend([request("split.map"), Step::local("split.cut", "", of)]);
        if fill_behind {
            steps.extend([request("split.behind"), Step::local("split.make", "", of)]);
        }
    }
    let plan = Times::of(s).plan(steps);
    crate::jobs::run(
        s,
        LABEL,
        true,
        move |ctx| {
            ctx.plan(plan);
            ctx.begin("split.look", LABEL);
            let (w, h) = (canvas.width() as usize, canvas.height() as usize);
            let base = doc.pixel_format();
            let fmt = PixelFormat::new(base.mode, base.sample, true);
            let page = composite_region(&doc, None, SampleLayers::All, canvas, fmt);
            ctx.check()?;
            let rgb = srgb(&page.data, page.ch, fmt.sample == SampleType::F32)?;
            let failed = |e| match e {
                MlError::Cancelled => EngineError::Cancelled,
                e => bad(format!("Split into Layers failed: {e}")),
            };
            let ink: Vec<u8> =
                rgb.as_chunks::<3>().0.iter().map(|c| ((1.0 - (0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2])).clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            let reach = ((w.max(h) as f64 * REACH).round() as usize).max(MIN_REACH);
            let speck = ((w * h) as f64 * SPECK).ceil() as usize;
            let linear = fmt.sample == SampleType::F32;
            if complete {
                let got = ctx
                    .timed("split.layers", "Nano Banana 3 is drawing each layer whole (a few minutes)…", |ctl| {
                        ask_layers(rgb.clone(), (w as u32, h as u32), &extra, ctl)
                    })
                    .map_err(failed)?;
                ctx.begin("split.fit", "Fitting the layers to the drawing…");
                let made = from_layers(&got, &rgb, &ink, (w, h), reach, speck, canvas, &page.data, page.ch, linear, doc.depth)?;
                return Ok((made, fmt));
            }
            let map = ctx
                .timed("split.map", "Nano Banana 3 is finding the layers…", |ctl| ask_map(rgb.clone(), (w as u32, h as u32), &extra, ctl))
                .map_err(failed)?;
            ctx.begin("split.cut", "Fitting the layers to the drawing…");
            let mut labels = photocraft_ml::gemini::split::labels(&map, (w, h));
            photocraft_algo::layer_split::fit(&mut labels, &ink, (w, h), reach, speck);
            let present: Vec<u8> = (1..photocraft_ml::gemini::split::PALETTE.len() as u8).filter(|l| labels.contains(l)).collect();
            if present.is_empty() {
                return Err(bad("Nano Banana 3 found nothing in front of the background to split off: try again, or say in Notes what to separate (each try is billed)"));
            }
            // The background, filled in behind everything in front of it.
            let mut background = page.data.clone();
            if fill_behind {
                let front: Vec<f32> = labels.iter().map(|l| if *l > 0 { 1.0 } else { 0.0 }).collect();
                let hole: Vec<bool> = photocraft_algo::selection::expand(&front, w, h, BEHIND).iter().map(|v| *v > 0.5).collect();
                let req = Request {
                    canvas,
                    window: canvas,
                    hole: &hole,
                    pixels: &page.data,
                    ch: page.ch,
                    colours: Colours::Rgb,
                    alpha: photocraft_paint::retouch::alpha_index(&fmt),
                    linear: fmt.sample == SampleType::F32,
                    transparent_unknown: true,
                };
                let filled = ctx
                    .timed("split.behind", "Nano Banana 3 is drawing what is behind…", |ctl| {
                        ask_fill(&req, &mut |r| composite_region(&doc, None, SampleLayers::All, r, fmt).data, ctl)
                    })
                    .map_err(failed)?;
                // The model's fill just behind the layers in front; the page's own pixels elsewhere.
                let taken = photocraft_algo::selection::expand(&front, w, h, TAKEN);
                for ((to, from), t) in background.chunks_exact_mut(page.ch).zip(filled.chunks_exact(page.ch)).zip(&taken) {
                    if *t > 0.5 {
                        to.copy_from_slice(from);
                    }
                }
                if fmt.sample != SampleType::F32 {
                    background.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
                }
            }
            if fill_behind {
                ctx.begin("split.make", "Making the layers…");
            }
            let mut made = vec![Made { name: "Background".into(), rect: canvas, data: background, mask: None }];
            let count = present.len();
            for (i, l) in present.iter().enumerate() {
                ctx.check()?;
                let name = match (count, i) {
                    (1, _) => "Figure".to_string(),
                    (_, 0) => "Layer 1 (back)".to_string(),
                    (n, i) if i + 1 == n => format!("Layer {n} (front)"),
                    (_, i) => format!("Layer {}", i + 1),
                };
                made.push(part(&labels, *l, (w, h), canvas, &page.data, page.ch, doc.depth, name, None)?);
            }
            Ok((made, fmt))
        },
        move |s, (made, fmt)| {
            let count = made.len() - 1;
            let id = s.edit(LABEL, |doc, active| {
                for l in doc.layers.iter_mut() {
                    l.visible = false;
                }
                let mut children = Vec::with_capacity(made.len());
                for m in made {
                    let mut l = Layer::raster(m.name, fmt);
                    crate::pixels_mut(&mut l)?.write_region(m.rect, &m.data);
                    l.mask = m.mask;
                    children.push(l);
                }
                let name = if doc.layers.iter().any(|l| l.name == GROUP) { doc.next_layer_name(GROUP) } else { GROUP.into() };
                let group = Layer::group(name, children);
                let id = group.id;
                doc.layers.push(group);
                *active = Some(id);
                Ok(id)
            })?;
            // The device makes the shell count what Google billed.
            Ok(json!({"layer": id.0, "layers": count, "device": photocraft_ml::Device::Google.name()}))
        },
    )
}

/// Google's layer `drawn` (interleaved straight RGBA, sRGB) in the document's format (`ch`
/// samples, the last opaque alpha when there are four), at pixel `i`.
fn drawn_px(drawn: &[f32], i: usize, ch: usize, linear: bool) -> [f32; 4] {
    let g = |c: usize| drawn.get(4 * i + c).copied().unwrap_or(0.0).clamp(0.0, 1.0);
    let v = |c: usize| if linear { srgb_to_linear(g(c)) } else { g(c) };
    let mut out = [v(0), v(1), v(2), 1.0];
    if ch < 4 {
        out[3] = 0.0;
    }
    out
}

/// The layers of Google's decomposition made: which layer is seen where (the nearest that is
/// there) fitted to the drawing's lines, then each layer from the page's pixels where it is seen
/// and Google's where it is hidden; the background Google's just behind the layers in front.
#[allow(clippy::too_many_arguments)]
fn from_layers(
    got: &Decomposed,
    rgb: &[f32],
    ink: &[u8],
    (w, h): (usize, usize),
    reach: usize,
    speck: usize,
    canvas: Rect,
    page: &[f32],
    ch: usize,
    linear: bool,
    depth: SampleType,
) -> Result<Vec<Made>> {
    let n = w * h;
    let Some((background, front)) = got.layers.split_first() else {
        return Err(bad("Google sent no layers: try again (each try is billed)"));
    };
    if got.layers.iter().any(|l| l.len() != 4 * n) {
        return Err(bad("Google's layers don't match the page"));
    }
    // Layers hardly there are dropped (their bits go to the background or to what is around them).
    let front: Vec<&Vec<f32>> = front.iter().filter(|l| l.iter().skip(3).step_by(4).filter(|a| **a > THERE).count() >= speck).take(MOST_LAYERS).collect();
    if front.is_empty() {
        return Err(bad("Nano Banana 3 found nothing in front of the background to split off: try again, or say in Notes what to separate (each try is billed)"));
    }
    let mut all = vec![background];
    all.extend(front.iter().copied());
    let mut labels = seen(&all, rgb, (w, h))?;
    photocraft_algo::layer_split::fit(&mut labels, ink, (w, h), reach, speck);
    // The background: Google's just behind the layers in front, the page's own pixels elsewhere.
    let mut bg = page.to_vec();
    let behind: Vec<f32> = labels.iter().map(|l| if *l > 0 { 1.0 } else { 0.0 }).collect();
    let taken = photocraft_algo::selection::expand(&behind, w, h, TAKEN);
    for (i, (to, t)) in bg.chunks_exact_mut(ch.max(1)).zip(&taken).enumerate() {
        if *t > 0.5 {
            let d = drawn_px(background, i, ch, linear);
            let k = to.len().min(4);
            to[..k].copy_from_slice(&d[..k]);
        }
    }
    let mut made = vec![Made { name: "Background".into(), rect: canvas, data: bg, mask: None }];
    let count = front.len();
    for (i, layer) in front.iter().enumerate() {
        let name = match (count, i) {
            (1, _) => "Figure".to_string(),
            (_, 0) => "Layer 1 (back)".to_string(),
            (n, i) if i + 1 == n => format!("Layer {n} (front)"),
            (_, i) => format!("Layer {}", i + 1),
        };
        let l = i as u8 + 1;
        // Neither seen nor hidden behind another: nothing of it is left after fitting.
        if !labels.iter().enumerate().any(|(k, v)| *v == l || (*v > l && layer[4 * k + 3] > THERE)) {
            continue;
        }
        made.push(part(&labels, l, (w, h), canvas, page, ch, depth, name, Some((layer.as_slice(), linear)))?);
    }
    if made.len() < 2 {
        return Err(bad("Nano Banana 3 found nothing in front of the background to split off: try again, or say in Notes what to separate (each try is billed)"));
    }
    Ok(made)
}

/// Which of Google's layers (`all`, the background first, each straight RGBA sRGB) is seen at each
/// pixel of the page (`rgb`, sRGB). Each layer is drawn whole, hidden parts too, so where several
/// are there the nearest is not always the one seen (a figure drawn whole behind a bag): the one
/// seen is the one whose colours match the page's, the nearest of those within [`MATCH_MARGIN`] of
/// the best. The background is there everywhere.
fn seen(all: &[&Vec<f32>], rgb: &[f32], (w, h): (usize, usize)) -> Result<Vec<u8>> {
    let n = w * h;
    let there = |l: &[f32], i: usize| l.get(4 * i + 3).copied().unwrap_or(0.0) > THERE;
    // Each layer's distance from the page where it is there, blurred among its own pixels, as
    // 0 to 255 (255 where it is not there).
    let mut far: Vec<Vec<u8>> = Vec::with_capacity(all.len());
    for (k, l) in all.iter().enumerate() {
        let mut d = allocation::capacity(n, "the split layers")?;
        let mut on = allocation::capacity(n, "the split layers")?;
        for i in 0..n {
            let here = k == 0 || there(l, i);
            on.push(if here { 1.0f32 } else { 0.0 });
            d.push(if here { (0..3).map(|c| (l[4 * i + c] - rgb.get(3 * i + c).copied().unwrap_or(0.0)).abs()).sum::<f32>() / 3.0 } else { 0.0 });
        }
        let (d, on2) = (photocraft_algo::selection::feather(&d, w, h, MATCH_RADIUS), photocraft_algo::selection::feather(&on, w, h, MATCH_RADIUS));
        far.push(
            (0..n)
                .map(|i| if on[i] > 0.5 && on2[i] > 1e-3 { ((d[i] / on2[i]).clamp(0.0, 1.0) * 254.0).round() as u8 } else { 255 })
                .collect(),
        );
    }
    let margin = (MATCH_MARGIN * 254.0).round() as u8;
    Ok((0..n)
        .map(|i| {
            let best = far.iter().map(|f| f[i]).min().unwrap_or(255);
            far.iter().rposition(|f| f[i] < 255 && f[i] <= best.saturating_add(margin)).map_or(0, |k| k as u8)
        })
        .collect())
}

/// The layer of label `l`: the page's pixels where it is, reaching [`UNDER`] px under the layers
/// in front, its mask soft by [`EDGE`]; only the part of the page around it. With `drawn` (Google's
/// layer, straight RGBA sRGB, and whether the document is linear), where the layer is hidden behind
/// one in front it is Google's drawing of it, its mask Google's transparency.
#[allow(clippy::too_many_arguments)]
fn part(
    labels: &[u8],
    l: u8,
    (w, h): (usize, usize),
    canvas: Rect,
    page: &[f32],
    ch: usize,
    depth: SampleType,
    name: String,
    drawn: Option<(&[f32], bool)>,
) -> Result<Made> {
    let own: Vec<f32> = labels.iter().map(|v| if *v == l { 1.0 } else { 0.0 }).collect();
    let grown = photocraft_algo::selection::expand(&own, w, h, UNDER);
    let reach: Vec<f32> = grown.iter().zip(labels).map(|(g, v)| if *v >= l { *g } else { 0.0 }).collect();
    let mut mask = photocraft_algo::selection::feather(&photocraft_algo::selection::expand(&reach, w, h, 1.0), w, h, EDGE);
    // Where Google's drawing of the layer is used: hidden behind a layer in front.
    let mut google = vec![false; if drawn.is_some() { w * h } else { 0 }];
    if let Some((d, _)) = drawn {
        for (k, (m, v)) in mask.iter_mut().zip(labels).enumerate() {
            let a = d.get(4 * k + 3).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            if *v > l && a > 0.0 && (a > THERE || a > *m) {
                *m = m.max(a);
                google[k] = true;
            }
        }
    }
    // The part's bounds, a pixel past its soft edge.
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for (k, v) in mask.iter().enumerate() {
        if *v > 0.0 {
            let (x, y) = (k % w, k / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return Err(bad("a layer came out empty"));
    }
    let rect = Rect::new(canvas.x0 + x0 as i32, canvas.y0 + y0 as i32, canvas.x0 + x1 as i32, canvas.y0 + y1 as i32);
    let (rw, rh) = (x1 - x0, y1 - y0);
    let mut data = allocation::capacity(rw * rh * ch, "the split layers")?;
    let mut values = allocation::capacity(rw * rh, "the split layers")?;
    for y in y0..y1 {
        data.extend_from_slice(page.get((y * w + x0) * ch..(y * w + x1) * ch).unwrap_or(&[]));
        values.extend_from_slice(mask.get(y * w + x0..y * w + x1).unwrap_or(&[]));
    }
    if let Some((d, linear)) = drawn {
        for y in y0..y1 {
            for x in x0..x1 {
                let k = y * w + x;
                if google.get(k).copied().unwrap_or(false) {
                    let px = drawn_px(d, k, ch, linear);
                    let at = ((y - y0) * rw + (x - x0)) * ch;
                    if let Some(to) = data.get_mut(at..at + ch) {
                        let c = ch.min(4);
                        to[..c].copy_from_slice(&px[..c]);
                    }
                }
            }
        }
    }
    let mut m = LayerMask::hide_all();
    m.surface = m.surface.try_convert(m.surface.format().with_sample(depth))?;
    m.surface.write_region(rect, &values);
    Ok(Made { name, rect, data, mask: Some(m) })
}

/// The page's samples (RGB and alpha) as interleaved sRGB over white.
fn srgb(px: &[f32], ch: usize, linear: bool) -> Result<Vec<f32>> {
    let mut out = allocation::capacity(px.len() / ch.max(1) * 3, "the split layers")?;
    for p in px.chunks_exact(ch.max(1)) {
        let a = if ch >= 4 { p.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0) } else { 1.0 };
        out.extend([0, 1, 2].map(|c| {
            let v = p.get(c).copied().unwrap_or(0.0);
            let v = if linear { linear_to_srgb(v.max(0.0)) } else { v };
            v.clamp(0.0, 1.0) * a + 1.0 - a
        }));
    }
    Ok(out)
}

fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.doc.mode == ColorMode::Rgb { Ok(()) } else { Err("Split into Layers works on RGB images: use Image › Mode › RGB Color first".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: SPLIT_INTO_LAYERS,
        label: "Split into Layers…",
        menu: &["Layer"],
        shortcut: None,
        params: r##"{"prompt":text? (notes on what to separate),"method":"complete"|"map"="complete" (complete: Google's own layers, each figure and object drawn whole behind the ones in front, 3 to 6 2K images in one request, a few minutes; map: a colour map of the layers, only the background drawn behind, two images),"fillBehind":bool=true (map only: also draw what is behind the figures)} → {layer, layers, device} — the visible picture split into a "Split Layers" group by Google's Nano Banana 3 (online, paid): a Background layer, filled in behind the figures, and one layer per figure or object in front of it, the page's own pixels where it is seen under a mask; the layers that were shown are hidden, in one undo step"##,
        enabled,
        run: split_into_layers,
        journal: true,
    }]
}

#[cfg(test)]
mod tests;
