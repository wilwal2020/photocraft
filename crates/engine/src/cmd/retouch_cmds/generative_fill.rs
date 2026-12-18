//! Edit › Generative Fill: the selection filled by a local generative model, on a new layer.
//!
//! As in Photoshop, the fill sees every visible layer (the composite) and lands on a new layer
//! above the active one ("Generative Layer"), shaped by the selection, so the picture under it is
//! untouched and the fill can be masked, moved or deleted. The default model is LaMa
//! (`photocraft_ml::lama`), fast; `model: "osor"` removes what is selected and continues the
//! background behind it (`photocraft_ml::osor`); `model: "nanoBanana"` sends Google's model the
//! picture and the prompt exactly as typed (a plain editor: AI Remove and AI Outpaint have the
//! worded requests); `model: "nanoBanana3"` is also given the selection as its mask. The local models take no prompt.
//!
//! With Nano Banana 3, `object: true` asks for what the prompt names as a new object cut out on a
//! transparent layer (`photocraft_ml::gemini::object`), ready to move and resize; the area around the
//! selection still goes along, so it is drawn in the page's style. With either Nano Banana, an edit of
//! the whole page (`onlyChanged`, on by itself when the selection covers nearly all of the canvas)
//! keeps the original wherever nothing changed: the model redraws all it is sent at its own, lower
//! resolution, so its layer gets a mask of what actually changed (`photocraft_algo::changed`) and the
//! page's own pixels show everywhere else (user requests, 2026-12-09).
//!
//! It is also how a panel is extended past its edge (outpainting): enlarge the canvas (Image ›
//! Canvas Size or the Crop tool), select the new, empty area and Generative Fill. Transparent
//! pixels around the selection are unknown to the model rather than a reason to refuse.

use super::remove::{AiModel, fill_with_model, nano_options};
use crate::timings::{Step, Times};
use super::{
    EngineError, LayerId, PixelFormat, Rect, Region, Result, SampleLayers, SampleType, Session, Value, alpha_index, bad, clamp_samples, composite_region,
    damage_json, json,
};
use photocraft_color::ColorMode;
use photocraft_color::convert::linear_to_srgb;
use photocraft_doc::{Layer, LayerMask};
use photocraft_ml::MlError;
use photocraft_ml::inpaint::{Colours, Request};

const CMD: &str = "edit.generativeFill";

/// Largest selection, in pixels of its bounding box.
const MAX_PIXELS: u64 = 64 << 20;

/// Selected at least this much counts as filled.
const SELECTED: f32 = 0.5;

/// A selection whose bounds cover at least this share of the canvas is a whole-page edit: only
/// what changed is shown unless `onlyChanged` says otherwise.
const WHOLE_PAGE: f64 = 0.9;

/// Less of the selection than this drawn as object (the rest left the key colour) means the
/// model drew nothing there.
const LEAST_OBJECT: f64 = 0.003;

pub(super) fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.doc.selection.is_none() {
        return Err("make a selection first".into());
    }
    match d.doc.mode {
        ColorMode::Rgb | ColorMode::Indexed | ColorMode::Grayscale | ColorMode::Bitmap | ColorMode::Duotone => Ok(()),
        _ => Err("Generative Fill works on RGB and Grayscale images".into()),
    }
}

/// What the fill works on, checked before the job starts.
struct Plan {
    window: Rect,
    hole: Vec<bool>,
    alpha: Vec<f32>,
    model: AiModel,
    /// LaMa's Quality mode (`quality: "high"`).
    high: bool,
    /// How Nano Banana is asked (`mark`, `area`, as `paint.remove`'s).
    nano: photocraft_ml::gemini::Options,
    prompt: String,
    above: Option<LayerId>,
    name: String,
    /// A new object cut out on its own layer (`object`, Nano Banana 3).
    object: bool,
    /// Show only what changed (`onlyChanged`; Nano Banana).
    only_changed: bool,
}

fn plan(s: &Session, p: &Value) -> Result<Plan> {
    let model = AiModel::parse(p, CMD)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let sel = d.doc.selection.as_ref().ok_or_else(|| bad(CMD, "make a selection first"))?;
    let canvas = d.doc.bounds();
    let bounds = sel.content_bounds().intersect(&canvas);
    if bounds.is_empty() {
        return Err(bad(CMD, "the selection is outside the canvas"));
    }
    let pixels = u64::from(bounds.width()) * u64::from(bounds.height());
    if pixels > MAX_PIXELS {
        return Err(bad(CMD, format!("the selection is too large ({pixels} pixels, at most {MAX_PIXELS})")));
    }
    let alpha = super::patch::coverage(sel, bounds);
    let hole: Vec<bool> = alpha.iter().map(|c| *c >= SELECTED).collect();
    if !hole.iter().any(|h| *h) {
        return Err(bad(CMD, "nothing is selected enough to fill (the selection is under 50 %)"));
    }
    let whole = (u64::from(bounds.width()) * u64::from(bounds.height())) as f64 >= WHOLE_PAGE * (u64::from(canvas.width()) * u64::from(canvas.height())) as f64;
    let (nano, object, only_changed) = options(p, model, whole)?;
    if let Err(e) = model.availability() {
        return Err(bad(CMD, format!("Generative Fill can't use that model: {e}")));
    }
    let prompt = p.get("prompt").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if model == AiModel::NanoBanana && prompt.is_empty() {
        return Err(bad(CMD, "Nano Banana needs a prompt: type what it should do"));
    }
    let name = if prompt.is_empty() { d.doc.next_layer_name("Generative Layer") } else { prompt.chars().take(60).collect() };
    Ok(Plan {
        window: bounds,
        hole,
        alpha,
        model,
        high: super::remove::high_quality(p, CMD)?,
        nano,
        prompt: super::remove::prompt(p),
        above: d.active_layer,
        name,
        object,
        only_changed,
    })
}

/// How Nano Banana is asked, whether for a new object (`object`), and whether only what changed
/// is shown (`onlyChanged`, by itself for a `whole`-page edit).
fn options(p: &Value, model: AiModel, whole: bool) -> Result<(photocraft_ml::gemini::Options, bool, bool)> {
    use photocraft_ml::gemini::{Intent, Mark};
    let flag = |key: &str| -> Result<Option<bool>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(v) => Err(bad(CMD, format!("`{key}` is true or false, not {v}"))),
        }
    };
    let object = flag("object")?.unwrap_or(false);
    if object && p.get("model").and_then(Value::as_str) != Some("nanoBanana3") {
        return Err(bad(CMD, "a new object on its own layer needs Nano Banana 3 (`model: \"nanoBanana3\"`)"));
    }
    // `true`/"always", `false`/"never", or absent/"auto" (the dialog's dropdown).
    let asked = match p.get("onlyChanged") {
        Some(Value::String(v)) if v == "auto" => None,
        Some(Value::String(v)) if v == "always" => Some(true),
        Some(Value::String(v)) if v == "never" => Some(false),
        Some(Value::String(v)) => return Err(bad(CMD, format!("`onlyChanged` is true, false, \"auto\", \"always\" or \"never\", not {v}"))),
        _ => flag("onlyChanged")?,
    };
    let only_changed = match asked {
        Some(true) if model != AiModel::NanoBanana => return Err(bad(CMD, "`onlyChanged` is for Nano Banana")),
        Some(on) => on && !object,
        None => model == AiModel::NanoBanana && !object && whole,
    };
    let mut nano = nano_options(p, CMD)?;
    // Nano Banana gets the picture and the prompt as typed, nothing added (user request: a
    // plain editor; AI Remove and AI Outpaint have the worded requests); a new object is asked
    // for on a key colour.
    nano.intent = if object { Intent::Object } else { Intent::Prompt };
    if object && nano.mark != Mark::Mask {
        return Err(bad(CMD, "a new object on its own layer needs Nano Banana 3's mask (`mark: \"mask\"`)"));
    }
    Ok((nano, object, only_changed))
}

/// Whether Generative Fill with `p` would show only what changed, for the selection's share of
/// the canvas (a test hook: the model's key or files decide whether it runs at all).
#[cfg(test)]
pub(super) fn only_changed(s: &Session, p: &Value) -> Option<bool> {
    let d = s.active()?;
    let (canvas, sel) = (d.doc.bounds(), d.doc.selection.as_ref()?);
    let b = sel.content_bounds().intersect(&canvas);
    let whole = (u64::from(b.width()) * u64::from(b.height())) as f64 >= WHOLE_PAGE * (u64::from(canvas.width()) * u64::from(canvas.height())) as f64;
    options(p, AiModel::parse(p, CMD).ok()?, whole).ok().map(|o| o.2)
}

pub(super) fn generative_fill(s: &mut Session, p: &Value) -> Result<Value> {
    let plan = plan(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let doc = d.doc.clone();
    let label = "Generative Fill";
    let of = (plan.window.width(), plan.window.height());
    let what = if plan.object { "object" } else { "fill" };
    let mut steps = vec![super::remove::fill_step(what, plan.model, plan.high, plan.nano, &plan.prompt, doc.bounds(), plan.window, &plan.hole)];
    steps.push(Step::local(if plan.only_changed { "fill.changed" } else { "fill.finish" }, "", of));
    let what = steps[0].what;
    let times = Times::of(s).plan(steps);
    crate::jobs::run(
        s,
        label,
        true,
        move |ctx| {
            ctx.plan(times);
            ctx.progress(0.0, label);
            let base = doc.pixel_format();
            // RGB or grey with alpha: the composite, transparent where nothing is.
            let fmt = PixelFormat::new(base.mode, base.sample, true);
            let colours = match base.mode {
                ColorMode::Grayscale | ColorMode::Bitmap | ColorMode::Duotone => Colours::Gray,
                _ => Colours::Rgb,
            };
            let img = composite_region(&doc, None, SampleLayers::All, plan.window, fmt);
            let req = Request {
                canvas: doc.bounds(),
                window: plan.window,
                hole: &plan.hole,
                pixels: &img.data,
                ch: img.ch,
                colours,
                alpha: alpha_index(&fmt),
                linear: fmt.sample == SampleType::F32,
                transparent_unknown: true,
            };
            let message = if plan.model.ready() { label } else { "Generative Fill: loading the model (the first time takes up to a minute)" };
            let mut device = None;
            let failed = |e| match e {
                MlError::Cancelled => EngineError::Cancelled,
                e => bad(CMD, format!("Generative Fill failed: {e}")),
            };
            if plan.object {
                let pieces = ctx
                    .timed(what, "Nano Banana 3 is drawing the object…", |ctl| {
                        photocraft_ml::gemini::generate(&req, &mut |r| composite_region(&doc, None, SampleLayers::All, r, fmt).data, &plan.prompt, plan.nano, ctl)
                    })
                    .map_err(failed)?;
                ctx.begin("fill.finish", "");
                let (mut data, share) = object_layer(&req, &pieces, &plan.alpha);
                if share < LEAST_OBJECT {
                    return Err(bad(CMD, "Nano Banana 3 drew nothing in the selection (it left it all the key color): try again or reword the prompt (each try is billed)"));
                }
                clamp_samples(&fmt, &mut data);
                return Ok((Region { rect: plan.window, ch: img.ch, data }, fmt, plan.above, plan.name, Some(photocraft_ml::Device::Google), None, Some(share)));
            }
            let out = ctx.timed(what, message, |ctl| {
                fill_with_model(
                    plan.model,
                    plan.high,
                    true,
                    plan.nano,
                    &plan.prompt,
                    &req,
                    &mut |r| composite_region(&doc, None, SampleLayers::All, r, fmt).data,
                    ctl,
                    &mut device,
                )
            });
            let mut data = out.map_err(failed)?;
            clamp_samples(&fmt, &mut data);
            // A whole-page edit: a mask of what changed, so the rest keeps the page's own pixels.
            let changed = if plan.only_changed {
                ctx.begin("fill.changed", "Finding what changed…");
                let size = (plan.window.width() as usize, plan.window.height() as usize);
                let (m, share) = photocraft_algo::changed::changed(&srgb(&req, &img.data), &srgb(&req, &data), size);
                let mut mask = LayerMask::hide_all();
                mask.surface = mask.surface.try_convert(mask.surface.format().with_sample(doc.depth))?;
                mask.surface.write_region(plan.window, &m);
                Some((mask, share))
            } else {
                ctx.begin("fill.finish", "");
                None
            };
            // The layer: the fill where selected, faded by a soft selection's edge.
            let ch = img.ch;
            for ((px, a), h) in data.chunks_exact_mut(ch).zip(&plan.alpha).zip(&plan.hole) {
                if let Some(last) = px.last_mut() {
                    *last = if *h || *a > 0.0 { a.clamp(0.0, 1.0) } else { 0.0 };
                }
            }
            let (mask, share) = changed.map_or((None, None), |(m, s)| (Some(m), Some(s)));
            Ok((Region { rect: plan.window, ch, data }, fmt, plan.above, plan.name, device, mask, share))
        },
        move |s, (region, fmt, above, name, device, mask, share)| {
            let object = mask.is_none() && share.is_some();
            let (damage, id) = s.edit(label, |doc, active| {
                let mut l = Layer::raster(name.clone(), fmt);
                crate::pixels_mut(&mut l)?.write_region(region.rect, &region.data);
                l.mask = mask;
                // Made from the composite: above the active layer where it shows as drawn.
                let id = super::remove::insert_composite_layer(doc, above, l);
                *active = Some(id);
                Ok((region.rect, id))
            })?;
            if let Some(st) = s.active_mut() {
                st.last_damage = Some(damage);
            }
            let mut out = json!({ "damage": damage_json(damage), "layer": id.0, "device": device.map(|d| d.name()) });
            // How much of the selection is object, or of the page changed.
            if let Some(share) = share {
                out[if object { "object" } else { "changed" }] = json!((share * 1000.0).round() / 1000.0);
            }
            Ok(out)
        },
    )
}

/// The window's pixels (`req.ch` samples each) as interleaved sRGB over white.
fn srgb(req: &Request, px: &[f32]) -> Vec<f32> {
    let enc = |v: f32| if req.linear { linear_to_srgb(v.max(0.0)) } else { v };
    px.chunks_exact(req.ch.max(1))
        .flat_map(|p| {
            let a = req.alpha.and_then(|i| p.get(i)).copied().unwrap_or(1.0).clamp(0.0, 1.0);
            let c = match req.colours {
                Colours::Rgb => [0, 1, 2].map(|i| p.get(i).copied().unwrap_or(0.0)),
                Colours::Gray => [p.first().copied().unwrap_or(0.0); 3],
            };
            c.map(|v| enc(v).clamp(0.0, 1.0) * a + 1.0 - a)
        })
        .collect()
}

/// A new object's layer over the window: the window's pixels with the objects drawn in `pieces`
/// keyed out of them, opaque where they are object (times the selection's `alpha`), and the
/// share of the selection that is object.
fn object_layer(req: &Request, pieces: &[photocraft_ml::gemini::Piece], alpha: &[f32]) -> (Vec<f32>, f64) {
    let ch = req.ch.max(1);
    let mut data = req.pixels.to_vec();
    let mut opaque = vec![0.0f32; alpha.len()];
    let (mut drawn, mut area) = (0.0f64, 0.0f64);
    for piece in pieces {
        let (rgb, a, share) = photocraft_ml::gemini::object::cut_out(piece);
        let held = piece.hole.iter().filter(|h| **h).count() as f64;
        drawn += share * held;
        area += held;
        let samples = photocraft_ml::gemini::samples(req, &photocraft_ml::gemini::Piece { rgb, ..piece.clone() });
        let pw = piece.rect.width() as usize;
        for (k, a) in a.iter().enumerate().filter(|(_, a)| **a > 0.0) {
            let (x, y) = (piece.rect.x0 + (k % pw) as i32, piece.rect.y0 + (k / pw) as i32);
            if !req.window.contains(x, y) {
                continue;
            }
            let j = (y - req.window.y0) as usize * req.window.width() as usize + (x - req.window.x0) as usize;
            if let (Some(to), Some(from)) = (data.get_mut(j * ch..(j + 1) * ch), samples.get(k * ch..(k + 1) * ch)) {
                to.copy_from_slice(from);
            }
            if let Some(o) = opaque.get_mut(j) {
                *o = *a;
            }
        }
    }
    if let Some(ai) = req.alpha {
        for ((px, o), s) in data.chunks_exact_mut(ch).zip(&opaque).zip(alpha) {
            if let Some(v) = px.get_mut(ai) {
                *v = (o * s).clamp(0.0, 1.0);
            }
        }
    }
    (data, if area > 0.0 { drawn / area } else { 0.0 })
}

#[cfg(test)]
mod object_tests {
    use super::*;
    use photocraft_ml::gemini::Piece;

    /// The object's pixels come over, opaque times the selection; everything else is clear.
    #[test]
    fn the_object_layer_is_clear_but_for_the_object() {
        let window = Rect::new(10, 10, 30, 30);
        let px = vec![0.5f32; 20 * 20 * 4];
        let hole = vec![true; 400];
        let req = Request {
            canvas: Rect::new(0, 0, 40, 40),
            window,
            hole: &hole,
            pixels: &px,
            ch: 4,
            colours: Colours::Rgb,
            alpha: Some(3),
            linear: false,
            transparent_unknown: true,
        };
        // A piece larger than the window: green with a red box at 15..25.
        let rect = Rect::new(0, 0, 40, 40);
        let rgb: Vec<f32> = (0..1600).flat_map(|k| if (15..25).contains(&(k % 40)) && (15..25).contains(&(k / 40)) { [0.9, 0.1, 0.1] } else { [0.0, 1.0, 0.0] }).collect();
        let piece_hole: Vec<bool> = (0..1600).map(|k| window.contains(k % 40, k / 40)).collect();
        let mut sel = vec![1.0f32; 400];
        sel[(20 - 10) * 20 + (20 - 10)] = 0.5;
        let (data, share) = object_layer(&req, &[Piece { rect, rgb, hole: piece_hole }], &sel);
        let at = |x: usize, y: usize| &data[((y - 10) * 20 + x - 10) * 4..((y - 10) * 20 + x - 10) * 4 + 4];
        assert!(at(18, 18).iter().zip([0.9, 0.1, 0.1, 1.0]).all(|(a, b)| (a - b).abs() < 1e-5), "{:?}", at(18, 18));
        assert_eq!(at(20, 20)[3], 0.5, "times the selection");
        assert_eq!(at(12, 12)[3], 0.0);
        assert!((0.2..0.3).contains(&share), "{share}");
        // sRGB over white for comparing: a clear pixel is white.
        let clear = vec![0.2f32, 0.4, 0.6, 0.0];
        assert_eq!(srgb(&req, &clear), [1.0, 1.0, 1.0]);
    }
}
