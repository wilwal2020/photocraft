//! The Remove Tool as a command: paint over something and it is replaced by its surroundings.
//!
//! The stroke's footprint is the hole. A stroke that closes around an object also removes what it
//! encloses (`closeLoops`). The footprint is the Remove Tool's hard round brush
//! ([`super::remove_brush`]): every pixel its dabs cover at least half, and nothing past that
//! (user request: "only brush where the preview is"; the hole used to take any pixel a dab
//! touched and then grow by 2 px, past the brush and its tint). The hole is completed from a window around the stroke by patch-based
//! completion with texture features (`photocraft_algo::remove`, `photocraft_algo::nonlocal`). The
//! selection, when there is one, limits what changes. Large holes take seconds, so the command
//! runs as a background job (#210): with progress, cancellable, and the document unchanged until
//! it applies, in one undo step.
//!
//! Several strokes can go in one removal (`strokes`): Photoshop's *Remove after each stroke*
//! off, where the strokes collect and are applied together, so the fill sees every hole at once
//! instead of sampling from an area the next stroke is about to remove. With `newLayer` the fill
//! lands on a new layer above the target, only where the hole is, and the target stays as it was
//! (Photoshop's *Create a new layer*; with Sample All Layers it fills from the composite).
//!
//! `generative` is Photoshop's *Mode*. The generative fill is LaMa (`photocraft_ml`), a local
//! inpainting network that makes up new detail where the patch fill can only copy what is
//! around: *Auto* uses it when it is installed and the stroke suits it (layer pixels of an RGB or
//! Grayscale image with opaque surroundings) and the patch fill otherwise, *On* uses it or fails
//! saying why, *Off* always uses the patch fill. Masks and channels always get the patch fill.
//!
//! `model` picks the generative model: `lama` (fast, a fraction of a second on a GPU),
//! `mangaLama` (LaMa trained on manga, as fast) or `osor` (OSOR, `photocraft_ml::osor`: a second or
//! so, and it sees what is under the stroke and removes it, continuing the background behind it
//! where LaMa smudges). When the chosen model isn't installed, Auto uses LaMa and says so.
//! `diffusion`, the Stable Diffusion inpainting model this replaced (slow, and weaker at
//! removing), is read as `osor`, so saved options and recorded actions keep working. `nanoBanana` is Google's Nano Banana 2.1 and `nanoBanana3` Nano Banana 3 (`photocraft_ml::gemini`): online and
//! paid with the user's own API key, and the best at what lies behind; without a key Auto uses
//! LaMa and says so. It is sent the area near the hole (`area: "near"`, sharper) or the whole page
//! (`"page"`). Its result always goes to a new layer above the target: everything the model drew,
//! with a layer mask showing only the hole, so painting the mask shows more of it where the edge
//! doesn't meet; `creative: true` shows all of it (fading out at the edges of the area sent), the
//! model's changes around the hole too. Otherwise `maskExpand` (pixels) grows the mask past the
//! hole and `maskFeather` (pixels, a Gaussian's radius as Select › Modify › Feather) softens its
//! edge, so the picture blends into the original instead of meeting it at a hard edge.
//!
//! `selection: true` removes the selection itself instead of strokes: what is selected is the
//! hole (Photoshop's way of asking Generative Fill to remove something, without a prompt).

use super::content_aware_move::{Target, replace};
use crate::timings::{Step, Times};
use super::patch::coverage;
use super::{
    Document, EngineError, LayerId, PixelFormat, Rect, Region, Result, SampleLayers, Session, Stroke, Surface, Value, alpha_index, bad, clamp_samples,
    composite_region, damage_json, flag, json, parse_brush, reject_huge_stroke, targets_pixels,
};
use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::Layer;
use photocraft_ml::inpaint::{Colours, Request};
use photocraft_ml::{Device, MlError};
use photocraft_raster::Interrupt;

const CMD: &str = "paint.remove";

/// The History step of an applied removal, as Photoshop names it (#12541). The job and its
/// progress keep the command's label.
const HISTORY: &str = "Remove Tool";

/// Largest stroke, in pixels of its bounding box (as the Patch Tool's and Content-Aware Move's).
/// Checked before the stroke's coverage is rendered, which allocates its whole bounding box, also
/// where it leaves the canvas.
const MAX_PIXELS: u64 = 16 << 20;

/// Cap on the sampling margin around the stroke (the window grows with the stroke).
const MAX_MARGIN: i32 = 512;

/// Seed of the completion, so a removal is reproducible.
const SEED: u64 = 0x0052_e30e;

/// Photoshop's Mode: whether the generative model fills the hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Generative {
    /// The model when it is installed and suits the stroke, else the patch fill.
    Auto,
    /// The model, or an error saying why it can't.
    On,
    /// The patch fill.
    Off,
}

/// `generative`: "auto" (the default), "on" or "off"; true and false mean on and off.
fn generative(p: &Value) -> Result<Generative> {
    let why = |v: &dyn std::fmt::Display| bad(CMD, format!("`generative` is \"auto\", \"on\" or \"off\", not {v}"));
    match p.get("generative") {
        None | Some(Value::Null) => Ok(Generative::Auto),
        Some(Value::Bool(on)) => Ok(if *on { Generative::On } else { Generative::Off }),
        Some(Value::String(v)) => match v.as_str() {
            "auto" => Ok(Generative::Auto),
            "on" => Ok(Generative::On),
            "off" => Ok(Generative::Off),
            _ => Err(why(&format!("\"{v}\""))),
        },
        Some(v) => Err(why(v)),
    }
}

/// Which generative model fills the hole (`model`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiModel {
    /// LaMa: fast.
    Lama,
    /// LaMa trained further on manga and anime: as fast, better on line art and screentones.
    MangaLama,
    /// OSOR: sees the object under the stroke and removes it, about a second.
    Osor,
    /// Google's Nano Banana, online: seconds, paid per image ([`nano_options`] has its version).
    NanoBanana,
}

impl AiModel {
    /// `model`: "lama" (the default), "mangaLama", "osor", "nanoBanana" or "nanoBanana3"; "diffusion", the model
    /// OSOR replaced, is OSOR.
    pub(crate) fn parse(p: &Value, cmd: &str) -> Result<Self> {
        match p.get("model") {
            None | Some(Value::Null) => Ok(AiModel::Lama),
            Some(Value::String(v)) if v == "lama" => Ok(AiModel::Lama),
            Some(Value::String(v)) if v == "mangaLama" => Ok(AiModel::MangaLama),
            Some(Value::String(v)) if v == "osor" || v == "diffusion" => Ok(AiModel::Osor),
            Some(Value::String(v)) if v == "nanoBanana" || v == "nanoBanana3" => Ok(AiModel::NanoBanana),
            Some(v) => Err(bad(cmd, format!("`model` is \"lama\", \"mangaLama\", \"osor\", \"nanoBanana\" or \"nanoBanana3\", not {v}"))),
        }
    }

    /// The LaMa this model is, if it is one.
    pub(crate) fn lama(self) -> Option<photocraft_ml::lama::Variant> {
        match self {
            AiModel::Lama => Some(photocraft_ml::lama::Variant::Big),
            AiModel::MangaLama => Some(photocraft_ml::lama::Variant::Manga),
            _ => None,
        }
    }

    /// Whether this model can run (installed, loading or loaded), else why not.
    pub(crate) fn availability(self) -> std::result::Result<(), MlError> {
        match self {
            AiModel::Lama => photocraft_ml::lama::availability(),
            AiModel::MangaLama => photocraft_ml::lama::availability_of(photocraft_ml::lama::Variant::Manga),
            AiModel::Osor => photocraft_ml::osor::availability(),
            AiModel::NanoBanana => photocraft_ml::gemini::availability(),
        }
    }

    pub(crate) fn ready(self) -> bool {
        let state = match self {
            AiModel::Lama => photocraft_ml::lama::state(),
            AiModel::MangaLama => photocraft_ml::lama::state_of(photocraft_ml::lama::Variant::Manga),
            AiModel::Osor => photocraft_ml::osor::state(),
            // Nothing to load.
            AiModel::NanoBanana => return true,
        };
        matches!(state, photocraft_ml::lama::State::Ready(_))
    }
}

/// `prompt`, for Nano Banana: at most [`photocraft_ml::PROMPT_MAX_CHARS`] characters (the local
/// models take none).
pub(crate) fn prompt(p: &Value) -> String {
    p.get("prompt").and_then(Value::as_str).map(|s| s.chars().take(photocraft_ml::PROMPT_MAX_CHARS).collect::<String>()).unwrap_or_default()
}

/// How Nano Banana is asked: `mark`, how it is shown the hole, `"paint"` (the default: the hole
/// painted red, the Photoshop routine) or `"mask"` (the picture and a mask image); `area`, what it is
/// sent, `"near"` (the default: the area around the hole, sharper) or `"page"` (the whole page);
/// `intent`, `"remove"` (the default: what is behind) or `"outpaint"` (AI Outpaint: the picture
/// carried on into the hole, past a panel's frame).
pub(crate) fn nano_options(p: &Value, cmd: &str) -> Result<photocraft_ml::gemini::Options> {
    use photocraft_ml::gemini::{Area, Intent, Mark, Options, Version};
    let version = if p.get("model").and_then(Value::as_str) == Some("nanoBanana3") { Version::V3 } else { Version::V2_1 };
    let intent = match p.get("intent") {
        None | Some(Value::Null) => Intent::Remove,
        Some(Value::String(v)) if v == "remove" => Intent::Remove,
        Some(Value::String(v)) if v == "outpaint" => Intent::Extend,
        Some(v) => return Err(bad(cmd, format!("`intent` is \"remove\" or \"outpaint\", not {v}"))),
    };
    let mark = match p.get("mark") {
        // Nano Banana 3 takes a real mask, 2.1 does better with the area painted.
        None | Some(Value::Null) if version == Version::V3 => Mark::Mask,
        None | Some(Value::Null) => Mark::Paint,
        Some(Value::String(v)) if v == "mask" => Mark::Mask,
        Some(Value::String(v)) if v == "paint" => Mark::Paint,
        Some(v) => return Err(bad(cmd, format!("`mark` is \"mask\" or \"paint\", not {v}"))),
    };
    let area = match p.get("area") {
        None | Some(Value::Null) => Area::Near,
        Some(Value::String(v)) if v == "near" => Area::Near,
        Some(Value::String(v)) if v == "page" => Area::Page,
        Some(v) => return Err(bad(cmd, format!("`area` is \"near\" or \"page\", not {v}"))),
    };
    Ok(Options { version, mark, area, intent })
}

/// Most a Nano Banana mask may be expanded or feathered, in pixels.
const MAX_MASK_EDGE: f64 = 200.0;

/// How a Nano Banana layer's mask meets the original (`maskExpand`, `maskFeather`, pixels): the
/// hole grown by `expand`, then blurred with a Gaussian of radius `feather` (user request: the
/// hard edge of the hole showed where the picture met the original).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct MaskEdge {
    pub(crate) expand: f32,
    pub(crate) feather: f32,
}

impl MaskEdge {
    pub(crate) fn parse(p: &Value, cmd: &str) -> Result<Self> {
        let px = |key: &str| -> Result<f32> {
            match p.get(key) {
                None | Some(Value::Null) => Ok(0.0),
                Some(v) => match v.as_f64() {
                    Some(x) if (0.0..=MAX_MASK_EDGE).contains(&x) => Ok(x as f32),
                    _ => Err(bad(cmd, format!("`{key}` is a number of pixels from 0 to {MAX_MASK_EDGE}, not {v}"))),
                },
            }
        };
        Ok(MaskEdge { expand: px("maskExpand")?, feather: px("maskFeather")? })
    }

    /// How far past the hole the mask can reach.
    fn reach(self) -> i32 {
        (self.expand + 3.0 * self.feather).ceil() as i32 + 1
    }

    /// The mask's coverage over `area` for a `hole` given on `win` (inside `area`).
    fn coverage(self, area: Rect, win: Rect, hole: &[bool]) -> Vec<f32> {
        let (w, h) = (area.width() as usize, area.height() as usize);
        let ww = win.width() as usize;
        let mut m = vec![0f32; w * h];
        for (k, _) in hole.iter().enumerate().filter(|(_, h)| **h) {
            let (x, y) = (win.x0 + (k % ww.max(1)) as i32, win.y0 + (k / ww.max(1)) as i32);
            if area.contains(x, y)
                && let Some(v) = m.get_mut((y - area.y0) as usize * w + (x - area.x0) as usize)
            {
                *v = 1.0;
            }
        }
        if self.expand > 0.0 {
            m = photocraft_algo::selection::expand(&m, w, h, self.expand);
        }
        if self.feather > 0.0 {
            m = photocraft_algo::selection::feather(&m, w, h, self.feather);
        }
        m
    }
}

/// `quality`: `"standard"` (the default) or `"high"`, LaMa's Quality mode
/// ([`photocraft_ml::inpaint::LAMA_QUALITY`]: LaMa at 1024 instead of 512).
pub(crate) fn high_quality(p: &Value, cmd: &str) -> Result<bool> {
    match p.get("quality") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(v)) if v == "standard" => Ok(false),
        Some(Value::String(v)) if v == "high" => Ok(true),
        Some(v) => Err(bad(cmd, format!("`quality` is \"standard\" or \"high\", not {v}"))),
    }
}

/// A fill of `hole` (covering `window`) with `model` as a step of a job: `what` for Nano Banana,
/// one kind for the local models (the same work whatever asked for it).
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_step(
    what: &'static str,
    model: AiModel,
    high: bool,
    nano: photocraft_ml::gemini::Options,
    prompt: &str,
    canvas: Rect,
    window: Rect,
    hole: &[bool],
) -> Step {
    let name = match model {
        AiModel::NanoBanana => {
            let sends = photocraft_ml::gemini::sends(canvas, window, hole, nano);
            let size = sends.iter().copied().max_by_key(|(w, h)| u64::from(*w) * u64::from(*h)).unwrap_or((1, 1));
            return Step::request(what, nano.version.name(), size, prompt).times(sends.len());
        }
        AiModel::Lama if high => "LaMa (quality)",
        AiModel::Lama => "LaMa",
        AiModel::MangaLama if high => "Manga LaMa (quality)",
        AiModel::MangaLama => "Manga LaMa",
        AiModel::Osor => "OSOR",
    };
    Step::local("inpaint", crate::timings::model_name(name, model.ready()), (window.width(), window.height()))
}

/// Fill the hole of a [`Request`] with `model` (`read` gives the source's pixels), LaMa in its
/// Quality mode when `high`, and with its texture matched to the surroundings when `texture`
/// (`photocraft_algo::detail`; off, LaMa's own fill as it drew it); the device it ran on goes to
/// `device`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_with_model(
    model: AiModel,
    high: bool,
    texture: bool,
    nano: photocraft_ml::gemini::Options,
    prompt: &str,
    req: &Request,
    read: &mut dyn FnMut(Rect) -> Vec<f32>,
    ctl: &Interrupt,
    device: &mut Option<Device>,
) -> std::result::Result<Vec<f32>, MlError> {
    match model {
        AiModel::Lama | AiModel::MangaLama => photocraft_ml::inpaint::fill_with(
            req,
            read,
            &mut |rgb, mask, _hint| {
                let (out, d) = photocraft_ml::lama::inpaint_with(model.lama().unwrap_or(photocraft_ml::lama::Variant::Big), rgb, mask)?;
                *device = Some(d);
                Ok(out)
            },
            ctl,
            &photocraft_ml::inpaint::Options {
                detail: texture,
                ..if high { photocraft_ml::inpaint::LAMA_QUALITY } else { photocraft_ml::inpaint::LAMA }
            },
        ),
        AiModel::Osor => photocraft_ml::osor::fill(req, read, ctl).map(|(out, d)| {
            *device = Some(d);
            out
        }),
        AiModel::NanoBanana => photocraft_ml::gemini::fill(req, read, prompt, nano, ctl).inspect(|_| *device = Some(Device::Google)),
    }
}

/// Which fill made the result.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Filled {
    /// The patch fill; with Auto, `note` says why the model wasn't used when it is installed.
    Patch { note: Option<String> },
    /// The generative model, on this device.
    Generative(Device),
}

/// The sampling margin around the stroke: three quarters of its larger side, at least 32 pixels
/// (in u64, so a huge extent can't overflow; a margin beyond i32 saturates).
fn sampling_margin(area: Rect) -> i32 {
    let ext = u64::from(area.width().max(area.height()));
    i32::try_from(ext * 3 / 4).unwrap_or(i32::MAX).max(32)
}

/// What a removal does, checked before any work starts.
pub(super) struct Plan {
    pub(super) id: Option<LayerId>,
    /// One stroke (`points`), or several applied together (`strokes`); none with `selection`.
    strokes: Vec<Stroke>,
    /// The selection is the hole (`selection: true`).
    from_selection: bool,
    /// Where the fill samples from: the strokes plus a margin, on the canvas.
    pub(super) window: Rect,
    close_loops: bool,
    all_layers: bool,
    /// The fill goes to a new layer above the target instead of into it.
    new_layer: bool,
    /// The AI can't fill the target in place (a mask or channel, a layer without pixels, a locked
    /// or empty one): it fills from the composite onto a layer of its own ([`own_layer_needed`]).
    pub(super) composite_layer: bool,
    /// Whether the generative model fills the hole (Off for masks and channels, except LaMa).
    pub(super) generative: Generative,
    /// Which model.
    pub(super) model: AiModel,
    /// LaMa's Quality mode (`quality: "high"`).
    pub(super) high: bool,
    /// LaMa's fill gets its surroundings' texture (`texture`, default on; user report: it
    /// sometimes copied in a pattern that wasn't there).
    pub(super) texture: bool,
    /// How Nano Banana is asked (`mark`, `area`).
    nano: photocraft_ml::gemini::Options,
    /// Nano Banana's layer shows everything it drew, not only the hole (`creative`).
    creative: bool,
    /// How Nano Banana's layer mask meets the original when not `creative`.
    edge: MaskEdge,
    /// What Nano Banana is asked for (`prompt`).
    prompt: String,
}

/// The stroke's bounding box (points ± the brush radius), before any coverage is rendered.
fn stroke_bounds(stroke: &Stroke) -> Rect {
    let r = f64::from(stroke.brush.size) / 2.0 + 2.0;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for q in &stroke.points {
        (x0, y0, x1, y1) = (x0.min(q.x), y0.min(q.y), x1.max(q.x), y1.max(q.y));
    }
    // `check_coords` keeps points within ±MAX_COORD and sizes are capped, so these fit an i32.
    Rect::new((x0 - r).floor() as i32, (y0 - r).floor() as i32, (x1 + r).ceil() as i32, (y1 + r).ceil() as i32)
}

/// `stroke` with the Remove Tool's own brush ([`super::remove_brush`]) at its size: a hard round
/// tip, whatever the tool's brush is.
fn hard(stroke: Stroke) -> Stroke {
    Stroke { brush: super::remove_brush(stroke.brush.size), ..stroke }
}

/// The strokes of the request: `strokes` (several, each a list of points, sharing the brush
/// and the target) or the one in `points`.
fn parse_strokes(s: &Session, p: &Value) -> Result<(Vec<Stroke>, Option<LayerId>)> {
    let Some(list) = p.get("strokes") else {
        let (stroke, id) = parse_brush(s, p, CMD)?;
        let stroke = hard(stroke);
        reject_huge_stroke(CMD, &stroke)?;
        return Ok((vec![stroke], id));
    };
    const ENTRY: &str = "each `strokes` entry is a point list or {\"points\", \"size\"?, \"hardness\"?, \"spacing\"?}";
    let list = list.as_array().ok_or_else(|| bad(CMD, ENTRY))?;
    if list.is_empty() {
        return Err(bad(CMD, "`strokes` is empty"));
    }
    let mut strokes = Vec::with_capacity(list.len());
    let mut id = None;
    for entry in list {
        let mut one = p.clone();
        let Some(o) = one.as_object_mut() else { return Err(bad(CMD, "params must be an object")) };
        o.remove("strokes");
        match entry {
            // A stroke drawn with another brush than the rest (the waiting strokes of Remove after
            // each stroke off keep the size, hardness and spacing each was drawn with).
            Value::Object(e) => {
                let points = e.get("points").ok_or_else(|| bad(CMD, ENTRY))?;
                o.insert("points".into(), points.clone());
                for k in ["size", "hardness", "spacing"] {
                    if let Some(v) = e.get(k) {
                        o.insert(k.into(), v.clone());
                    }
                }
            }
            points => {
                o.insert("points".into(), points.clone());
            }
        }
        let (stroke, layer) = parse_brush(s, &one, CMD)?;
        let stroke = hard(stroke);
        reject_huge_stroke(CMD, &stroke)?;
        strokes.push(stroke);
        id = layer;
    }
    Ok((strokes, id))
}

/// The layer `selection: true` removes from: none for a mask or channel target, else `layer` or
/// the active one.
fn selection_target(s: &Session, p: &Value) -> Result<Option<LayerId>> {
    if crate::channel_cmds::is_channel_target(p) {
        return Ok(None);
    }
    match p.get("layer").and_then(Value::as_u64) {
        Some(id) => Ok(Some(LayerId(id))),
        None => s.active().and_then(|d| d.active_layer).map(Some).ok_or(EngineError::Other("no active layer".into())),
    }
}

pub(super) fn plan(s: &Session, p: &Value) -> Result<Plan> {
    let mode = generative(p)?;
    let model = AiModel::parse(p, CMD)?;
    let high = high_quality(p, CMD)?;
    let nano = nano_options(p, CMD)?;
    let creative = flag(p, "creative", false);
    let edge = MaskEdge::parse(p, CMD)?;
    let from_selection = flag(p, "selection", false);
    let (strokes, id) = if from_selection { (Vec::new(), selection_target(s, p)?) } else { parse_strokes(s, p)? };
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let canvas = d.doc.bounds();
    let bounds = if from_selection {
        d.doc.selection.as_ref().ok_or_else(|| bad(CMD, "`selection` needs a selection: make one first"))?.content_bounds()
    } else {
        strokes.iter().map(stroke_bounds).reduce(|a, b| a.union(&b)).ok_or_else(|| bad(CMD, "`strokes` is empty"))?
    };
    let pixels = u64::from(bounds.width()) * u64::from(bounds.height());
    let what = if from_selection { "selection" } else { "stroke" };
    if pixels > MAX_PIXELS {
        return Err(bad(CMD, format!("the {what} is too large to remove ({pixels} pixels, at most {MAX_PIXELS})")));
    }
    let area = bounds.intersect(&canvas);
    if area.is_empty() {
        return Err(bad(CMD, format!("the {what} is outside the canvas")));
    }
    let window = area.inflate(sampling_margin(area).min(MAX_MARGIN)).intersect(&canvas);
    let close_loops = flag(p, "closeLoops", true);
    let sample_all = flag(p, "sampleAllLayers", false) && targets_pixels(p);
    // The AI always works (user report: on a mask, or a layer without pixels, it refused or
    // patched the mask, until an empty layer was clicked): where it can't fill the target in
    // place, it fills what is visible onto a layer of its own.
    // LaMa fills a mask or channel in place, from its own greys (user request, 2026-11-30); the
    // models that draw a picture (OSOR, Nano Banana) put it on a layer of their own.
    let lama_in_place = !targets_pixels(p) && auto_fallback(mode, model).map_or(model, |_| AiModel::Lama).lama().is_some();
    let composite_layer =
        mode != Generative::Off && ai_usable(model, mode) && !lama_in_place && own_layer_needed(&d.doc, id, p, window, sample_all);
    let all_layers = sample_all || composite_layer;
    // A mask or channel has no "above": the patch fill goes where the stroke went.
    let new_layer = (flag(p, "newLayer", false) && targets_pixels(p)) || composite_layer;
    let generative = if targets_pixels(p) || composite_layer || lama_in_place { mode } else { Generative::Off };
    // On without a usable model fails now, before the job starts.
    if generative == Generative::On
        && let Err(e) = model.availability()
    {
        return Err(bad(CMD, format!("Generative AI is on, but {e}")));
    }
    Ok(Plan {
        id,
        strokes,
        from_selection,
        window,
        close_loops,
        all_layers,
        new_layer,
        composite_layer,
        generative,
        model,
        high,
        texture: flag(p, "texture", true),
        nano,
        creative,
        edge,
        prompt: prompt(p),
    })
}

/// Whether `paint.remove` with params `p` uses Generative AI (its Mode isn't Off and, for Auto, a
/// model is installed): then it works on any target, filling what is visible onto a layer of its
/// own where it can't fill the target in place. The UI lets such a stroke through where it would
/// refuse or ask to rasterize.
pub(super) fn ai_will_run(p: &Value) -> bool {
    match (generative(p), AiModel::parse(p, CMD)) {
        (Ok(mode), Ok(model)) => mode != Generative::Off && ai_usable(model, mode),
        _ => false,
    }
}

/// Why Auto falls back to LaMa: the chosen model (Manga LaMa, OSOR) is missing, or Nano Banana
/// has no key.
fn auto_fallback(mode: Generative, model: AiModel) -> Option<MlError> {
    if mode != Generative::Auto || model == AiModel::Lama {
        return None;
    }
    match model.availability() {
        Err(e @ (MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. } | MlError::Unsupported | MlError::NotConfigured(_))) => Some(e),
        _ => None,
    }
}

/// Whether a generative fill will run: On, or Auto with the model (or LaMa, Auto's stand-in)
/// installed.
fn ai_usable(model: AiModel, mode: Generative) -> bool {
    mode == Generative::On || model.availability().is_ok() || AiModel::Lama.availability().is_ok()
}

/// Whether the AI can't fill layer `id` in place and works from the composite onto a layer of its
/// own: a mask or channel is targeted, the layer is gone, has no pixels (adjustment, fill, type,
/// group), is locked, or (without Sample All Layers) has nothing in `window` to fill from.
pub(super) fn own_layer_needed(doc: &Document, id: Option<LayerId>, p: &Value, window: Rect, sample_all: bool) -> bool {
    if !targets_pixels(p) {
        return true;
    }
    let Some(l) = id.and_then(|id| doc.layer(id)) else { return true };
    let locks = doc.effective_locks(l.id);
    if locks.pixels || locks.all {
        return true;
    }
    let Some(surf) = l.surface() else { return true };
    if sample_all {
        return false;
    }
    let fmt = surf.format();
    let Some(a) = alpha_index(&fmt) else { return false };
    let img = Region::read(surf, window);
    img.data.chunks_exact(img.ch.max(1)).all(|px| px.get(a).is_none_or(|v| *v <= 0.0))
}

/// Insert `layer`, made from the composite, above `anchor` where it shows as drawn: never clipped,
/// above `anchor`'s whole clipping group (a layer slipped in under clipped ones would take their
/// clipping), and outside any hidden group. Returns its id.
pub(super) fn insert_composite_layer(doc: &mut Document, anchor: Option<LayerId>, mut layer: Layer) -> LayerId {
    layer.clipped = false;
    let id = layer.id;
    // The outermost hidden group around the anchor, else the anchor itself.
    let anchor = anchor.and_then(|a| {
        let path = doc.path_of(a)?;
        let hidden = (1..path.len()).find(|n| doc.layer_at(&path[..*n]).is_some_and(|g| !g.visible));
        Some(hidden.and_then(|n| doc.layer_at(&path[..n]).map(|g| g.id)).unwrap_or(a))
    });
    let Some(path) = anchor.and_then(|a| doc.path_of(a)) else {
        doc.layers.push(layer);
        return id;
    };
    let Some((&k, parent)) = path.split_last() else {
        doc.layers.push(layer);
        return id;
    };
    let sib = if parent.is_empty() { Some(&mut doc.layers) } else { doc.layer_at_mut(parent).and_then(Layer::children_mut) };
    match sib {
        Some(sib) => {
            let mut index = (k + 1).min(sib.len());
            while sib.get(index).is_some_and(|above| above.clipped) {
                index += 1;
            }
            sib.insert(index, layer);
        }
        None => doc.layers.push(layer),
    }
    id
}

/// The hole over the plan's window: the strokes' footprints, their enclosed areas and a margin,
/// limited to the selection. Empty when nothing would change.
pub(super) fn hole(plan: &Plan, sel: Option<&Surface>) -> Result<Vec<bool>> {
    let win = plan.window;
    let (w, h) = (win.width() as usize, win.height() as usize);
    if plan.from_selection {
        // Everything selected, the soft edge too: a selection drawn around something takes it all.
        let sel = sel.ok_or_else(|| bad(CMD, "`selection` needs a selection: make one first"))?;
        return Ok(coverage(sel, win).iter().map(|c| *c > 0.0).collect());
    }
    let mut m = vec![false; w * h];
    for stroke in &plan.strokes {
        let (bounds, cov) = super::coverage(CMD, stroke)?;
        let bw = bounds.width() as usize;
        for (i, c) in cov.iter().enumerate() {
            let (x, y) = (bounds.x0 + (i % bw.max(1)) as i32, bounds.y0 + (i / bw.max(1)) as i32);
            if *c >= 0.5 && win.contains(x, y) {
                let j = (y - win.y0) as usize * w + (x - win.x0) as usize;
                if let Some(v) = m.get_mut(j) {
                    *v = true;
                }
            }
        }
    }
    if plan.close_loops {
        m = photocraft_algo::remove::close_loops(w, h, &m);
    }
    if let Some(sel) = sel {
        for (v, c) in m.iter_mut().zip(coverage(sel, win)) {
            *v &= c > 0.0;
        }
    }
    Ok(m)
}

/// The colours the model sees, for a document of `mode`: RGB or Grayscale (Indexed and Bitmap are
/// edited as RGB and Gray); other models have no channels the model knows.
fn model_colours(mode: ColorMode) -> std::result::Result<Colours, MlError> {
    match mode {
        ColorMode::Rgb | ColorMode::Indexed => Ok(Colours::Rgb),
        ColorMode::Grayscale | ColorMode::Bitmap | ColorMode::Duotone => Ok(Colours::Gray),
        ColorMode::Cmyk | ColorMode::Lab | ColorMode::Multichannel => Err(MlError::Unsuitable("Generative AI works on RGB and Grayscale images".into())),
    }
}

/// What fills a [`Request`]: the request, its source and the interrupt; the window filled.
pub(crate) type Filler<'a> = dyn FnMut(&Request, &mut dyn FnMut(Rect) -> Vec<f32>, &Interrupt) -> std::result::Result<Vec<f32>, MlError> + 'a;

/// The generative fill of `hole` over the plan's window: `img` is the window as the patch fill
/// sees it (the target, or with Sample All Layers the composite), and the model's crops around
/// each part of the hole are read from the same source. `fill` runs the model on the request.
pub(super) fn fill_generative(
    doc: &mut Document,
    plan: &Plan,
    p: &Value,
    img: &Region,
    hole: &[bool],
    ctl: &Interrupt,
    fill: &mut Filler<'_>,
) -> std::result::Result<Vec<f32>, MlError> {
    let canvas = doc.bounds();
    let (fmt, source) = if let Some(fmt) = layerless_format(doc, plan, p) {
        (fmt, None)
    } else {
        let (surf, _) = crate::channel_cmds::target_surface(doc, plan.id, p).map_err(|e| MlError::BadInput(e.to_string()))?;
        (surf.format(), (!plan.all_layers).then(|| surf.clone()))
    };
    let colours = model_colours(fmt.mode)?;
    let req = Request {
        canvas,
        window: plan.window,
        hole,
        pixels: &img.data,
        ch: img.ch,
        colours,
        alpha: alpha_index(&fmt),
        // 32-bit documents hold linear light.
        linear: fmt.sample == SampleType::F32,
        transparent_unknown: false,
    };
    let doc = &*doc;
    let mut read = |r: Rect| match &source {
        Some(surf) => surf.read_region(r),
        None => composite_region(doc, None, SampleLayers::All, r, fmt).data,
    };
    fill(&req, &mut read, ctl)
}

/// What a removal computed: the filled window, the hole it fills, which fill made it, and with
/// Nano Banana everything the model drew (for a layer of its own).
type Removal = (Region, Vec<bool>, Filled, Option<Vec<Region>>);

/// The filled window and the hole it fills, computed on `doc` (a snapshot), and which fill made
/// it. `None` when the layer's own window is fully transparent: nothing to remove and nothing to
/// fill from.
/// The format to read what is visible in when the target layer has no pixels but the fill goes to
/// a layer of its own (Create a new layer, or Nano Banana's): on a fill, adjustment, type or group
/// layer the removal works from the composite (user report: AI Remove refused anything but a
/// pixel layer). `None`: read the target as usual.
fn layerless_format(doc: &Document, plan: &Plan, p: &Value) -> Option<PixelFormat> {
    let own_layer = plan.new_layer || (plan.model == AiModel::NanoBanana && plan.generative != Generative::Off);
    let no_pixels = targets_pixels(p) && plan.id.is_some_and(|id| doc.layer(id).is_some_and(|l| l.surface().is_none()));
    ((own_layer && no_pixels) || plan.composite_layer).then(|| {
        let base = doc.pixel_format();
        PixelFormat::new(base.mode, base.sample, true)
    })
}

fn run_remove(doc: &mut Document, plan: &Plan, p: &Value, ctx: &crate::jobs::JobCtx, label: &str, times: &Times) -> Result<Option<Removal>> {
    let hole = hole(plan, doc.selection.as_ref())?;
    if !hole.iter().any(|m| *m) {
        let what = if plan.from_selection { "nothing is selected there" } else { "the stroke doesn't cover anything that can change (check the selection)" };
        return Err(bad(CMD, what));
    }
    if hole.iter().all(|m| *m) {
        return Err(bad(CMD, "nothing is left around the stroke to fill it from"));
    }
    ctx.check()?;
    let win = plan.window;
    let layerless = layerless_format(doc, plan, p);
    let composite = plan.all_layers || layerless.is_some();
    let (img, fmt) = if let Some(fmt) = layerless {
        (composite_region(doc, None, SampleLayers::All, win, fmt), fmt)
    } else {
        let (surf, _) = crate::channel_cmds::target_surface(doc, plan.id, p)?;
        let fmt = surf.format();
        let img = if plan.all_layers { composite_region(doc, None, SampleLayers::All, win, fmt) } else { Region::read(surf, win) };
        (img, fmt)
    };
    // A no-op without the fill or a history step, as the other retouch tools on an empty layer.
    if !composite && alpha_index(&fmt).is_some_and(|a| img.data.chunks_exact(img.ch).all(|px| px.get(a).is_none_or(|v| *v <= 0.0))) {
        return Ok(None);
    }
    let mut note = None;
    let mut model = plan.model;
    if let Some(e) = auto_fallback(plan.generative, model) {
        note = Some(format!("{e}; used LaMa"));
        model = AiModel::Lama;
    }
    let use_model = match plan.generative {
        Generative::Off => false,
        Generative::On => true,
        // Auto stays quiet when the model isn't installed, and says why when it is but failed.
        Generative::Auto => match model.availability() {
            Ok(()) => true,
            Err(MlError::ModelMissing { .. } | MlError::RuntimeMissing { .. } | MlError::Unsupported) => false,
            Err(e) => {
                note = Some(format!("Generative AI isn't available ({e}); used the patch fill"));
                false
            }
        },
    };
    if use_model {
        let message = match (model, model.ready()) {
            (AiModel::Lama, true) => "Remove (Generative AI)",
            (AiModel::MangaLama, true) => "Remove (Generative AI, Manga LaMa)",
            (AiModel::MangaLama, false) => "Remove: loading Manga LaMa (the first time takes a few seconds)",
            (AiModel::Osor, true) => "Remove (Generative AI, OSOR)",
            (AiModel::Lama, false) => "Remove: loading the Generative AI model (the first time takes a few seconds)",
            (AiModel::Osor, false) => "Remove: loading OSOR (the first time takes about 15 seconds)",
            (AiModel::NanoBanana, _) if plan.nano.version == photocraft_ml::gemini::Version::V3 => "Remove (Nano Banana 3): waiting for Google",
            (AiModel::NanoBanana, _) => "Remove (Nano Banana 2.1): waiting for Google",
        };
        let mut device = None;
        let mut drawn: Option<Vec<Region>> = None;
        let step = fill_step("remove", model, plan.high, plan.nano, &plan.prompt, doc.bounds(), win, &hole);
        let what = step.what;
        ctx.plan(times.plan(vec![step]));
        let filled = ctx.timed(what, message, |ctl| {
            fill_generative(doc, plan, p, &img, &hole, ctl, &mut |req, read, ctl| {
                if model != AiModel::NanoBanana {
                    return fill_with_model(model, plan.high, plan.texture, plan.nano, &plan.prompt, req, read, ctl, &mut device);
                }
                // Everything the model drew, for its own layer; the window stays as it is.
                let pieces = photocraft_ml::gemini::generate(req, read, &plan.prompt, plan.nano, ctl)?;
                device = Some(Device::Google);
                drawn = Some(pieces.iter().map(|g| Region { rect: g.rect, ch: req.ch, data: photocraft_ml::gemini::samples(req, g) }).collect());
                Ok(req.pixels.to_vec())
            })
        });
        match filled {
            Ok(mut data) => {
                clamp_samples(&fmt, &mut data);
                for piece in drawn.iter_mut().flatten() {
                    clamp_samples(&fmt, &mut piece.data);
                }
                let used = Filled::Generative(device.unwrap_or(Device::Cpu));
                return Ok(Some((Region { rect: win, ch: img.ch, data }, hole, used, drawn)));
            }
            Err(MlError::Cancelled) => return Err(EngineError::Cancelled),
            // Nano Banana was asked for by name and is paid: its failure (Google's refusal, the
            // network) is reported, not hidden behind another fill.
            Err(e) if plan.generative == Generative::On || model == AiModel::NanoBanana => {
                return Err(bad(CMD, format!("Generative AI couldn't fill it: {e}")));
            }
            Err(e) => note = Some(format!("{e}; used the patch fill")),
        }
        // The patch fill tells its own progress.
        ctx.unplan();
    }
    let (w, h) = (win.width() as usize, win.height() as usize);
    let mut data = ctx
        .stage(0.0, 1.0, label, |ctl| photocraft_algo::remove::remove_with(w, h, img.ch, &img.data, &hole, SEED, ctl))
        .map_err(|_| EngineError::Cancelled)?;
    // The fill's seam blending can step slightly past the storable range.
    clamp_samples(&fmt, &mut data);
    Ok(Some((Region { rect: win, ch: img.ch, data }, hole, Filled::Patch { note }, None)))
}

/// The result fields saying which fill was used.
fn filled_json(v: &mut Value, filled: &Filled) {
    let Some(o) = v.as_object_mut() else { return };
    match filled {
        Filled::Generative(d) => {
            o.insert("fill".into(), json!("generative"));
            o.insert("device".into(), json!(d.name()));
        }
        Filled::Patch { note } => {
            o.insert("fill".into(), json!("patch"));
            if let Some(n) = note {
                o.insert("note".into(), json!(n));
            }
        }
    }
}

/// The fill on a new layer above `id`: the hole's pixels (opaque where the source had no alpha),
/// transparent elsewhere. A fill from the composite (`composite`) goes where it shows as drawn
/// ([`insert_composite_layer`]). Returns the damage and the new layer.
fn fill_to_new_layer(doc: &mut Document, id: Option<LayerId>, out: &Region, hole: &[bool], composite: bool) -> Result<(Rect, LayerId)> {
    let base = doc.pixel_format();
    let fmt = PixelFormat::new(base.mode, base.sample, true);
    let n = fmt.channels();
    let colours = n.saturating_sub(1);
    if out.ch != n && out.ch != colours {
        return Err(EngineError::Other("internal error: the fill's channels don't match the document".into()));
    }
    let mut data = vec![0.0f32; hole.len().saturating_mul(n)];
    for ((dst, src), m) in data.chunks_exact_mut(n).zip(out.data.chunks_exact(out.ch)).zip(hole) {
        if !*m {
            continue;
        }
        for (d, s) in dst.iter_mut().zip(src.iter().take(colours)) {
            *d = *s;
        }
        if let Some(a) = dst.last_mut() {
            *a = if out.ch == n { src.last().copied().unwrap_or(1.0) } else { 1.0 };
        }
    }
    let mut l = Layer::raster(result_layer_name(doc), fmt);
    crate::pixels_mut(&mut l)?.write_region(out.rect, &data);
    if composite {
        return Ok((out.rect, insert_composite_layer(doc, id, l)));
    }
    // Above the sampled layer and in its clipping mask, like Layer via Copy.
    let nid = crate::layer_place::insert_new(doc, id, l, crate::layer_place::Place::Above);
    Ok((out.rect, nid))
}

/// How far a creative layer's mask fades out inside the edges of each area drawn, in pixels.
const CREATIVE_FADE: i32 = 48;

/// Nano Banana's pictures on a new layer above `id`: every area it drew, whole, under a layer mask
/// that shows only the hole (over `win`), so painting the mask shows more of the picture. With
/// `creative` the mask shows every area drawn, fading out over [`CREATIVE_FADE`] px inside its
/// edges (not at the canvas's edges), and the hole whole; without it the hole is shown as `edge`
/// grows and softens it. Returns the damage and the new layer.
pub(super) fn generated_layer(
    doc: &mut Document,
    id: Option<LayerId>,
    pieces: &[Region],
    hole: &[bool],
    win: Rect,
    creative: bool,
    edge: MaskEdge,
) -> Result<(Rect, LayerId)> {
    let base = doc.pixel_format();
    let fmt = PixelFormat::new(base.mode, base.sample, true);
    let n = fmt.channels();
    let colours = n.saturating_sub(1);
    let mut l = Layer::raster(doc.next_layer_name("Nano Banana"), fmt);
    let mut damage: Option<Rect> = None;
    for piece in pieces {
        if piece.ch != n && piece.ch != colours {
            return Err(EngineError::Other("internal error: the generated picture's channels don't match the document".into()));
        }
        let mut data = Vec::with_capacity(piece.data.len() / piece.ch.max(1) * n);
        for src in piece.data.chunks_exact(piece.ch.max(1)) {
            data.extend(src.iter().take(colours));
            data.push(if piece.ch == n { src.last().copied().unwrap_or(1.0) } else { 1.0 });
        }
        crate::pixels_mut(&mut l)?.write_region(piece.rect, &data);
        damage = Some(damage.map_or(piece.rect, |d| d.union(&piece.rect)));
    }
    let mut mask = photocraft_doc::LayerMask::hide_all();
    if creative {
        let canvas = doc.bounds();
        for piece in pieces {
            let r = piece.rect;
            // Distance to the nearest edge of the area that isn't the canvas's edge.
            let fade = |v: i32, lo: i32, hi: i32, clo: i32, chi: i32| -> f32 {
                let a = if lo <= clo { i32::MAX } else { v - lo };
                let b = if hi >= chi { i32::MAX } else { hi - 1 - v };
                (a.min(b) as f32 / CREATIVE_FADE as f32).clamp(0.0, 1.0)
            };
            let mut shown = mask.surface.read_region(r);
            let w = r.width().max(1) as usize;
            for (k, v) in shown.iter_mut().enumerate() {
                let (x, y) = (r.x0 + (k % w) as i32, r.y0 + (k / w) as i32);
                let f = fade(x, r.x0, r.x1, canvas.x0, canvas.x1).min(fade(y, r.y0, r.y1, canvas.y0, canvas.y1));
                *v = v.max(f * f * (3.0 - 2.0 * f));
            }
            mask.surface.write_region(r, &shown);
        }
    }
    let mut shown = mask.surface.read_region(win);
    for (v, h) in shown.iter_mut().zip(hole) {
        if *h {
            *v = 1.0;
        }
    }
    mask.surface.write_region(win, &shown);
    if !creative && edge != MaskEdge::default() {
        // Grown and softened over the hole's window and as far past it as that reaches.
        let area = win.inflate(edge.reach()).intersect(&doc.bounds());
        let soft = edge.coverage(area, win, hole);
        let mut shown = mask.surface.read_region(area);
        for (v, s) in shown.iter_mut().zip(&soft) {
            *v = s.clamp(0.0, 1.0);
        }
        mask.surface.write_region(area, &shown);
    }
    l.mask = Some(crate::commands::mask_at_depth(mask, doc.depth)?);
    // What Nano Banana drew is the visible picture: it shows as drawn, never clipped.
    let nid = insert_composite_layer(doc, id, l);
    Ok((damage.unwrap_or(win), nid))
}

/// The new layer's name, as Photoshop names it (#12542): "Remove tool edits" while it is free,
/// then the first free "Remove tool edits N" from 1.
fn result_layer_name(doc: &Document) -> String {
    const BASE: &str = "Remove tool edits";
    if doc.walk().into_iter().any(|(_, _, l)| l.name == BASE) { doc.next_layer_name(BASE) } else { BASE.to_string() }
}

pub(super) fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    let plan = plan(s, p)?;
    let label = "Remove";
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let doc = d.doc.clone();
    let p = p.clone();
    let id = plan.id;
    let new_layer = plan.new_layer;
    let composite = plan.all_layers;
    let creative = plan.creative;
    let edge = plan.edge;
    let times = Times::of(s);
    crate::jobs::run(
        s,
        label,
        true,
        {
            let p = p.clone();
            move |ctx| {
                ctx.progress(0.0, label);
                let mut work = (*doc).clone();
                run_remove(&mut work, &plan, &p, ctx, label, &times)
            }
        },
        move |s, filled| {
            let Some((out, hole, used, drawn)) = filled else { return Ok(json!({"changed": false})) };
            if let Some(pieces) = drawn {
                let win = out.rect;
                let (damage, nid) = s.edit(label, |doc, active| {
                    let r = generated_layer(doc, id, &pieces, &hole, win, creative, edge)?;
                    *active = Some(r.1);
                    Ok(r)
                })?;
                if let Some(st) = s.active_mut() {
                    st.last_damage = Some(damage);
                }
                let mut v = json!({ "damage": damage_json(damage), "layer": nid.0 });
                filled_json(&mut v, &used);
                return Ok(v);
            }
            if new_layer {
                let (damage, nid) = s.edit(HISTORY, |doc, active| {
                    let r = fill_to_new_layer(doc, id, &out, &hole, composite)?;
                    *active = Some(r.1);
                    Ok(r)
                })?;
                s.hint_damage(damage);
                let mut v = json!({ "damage": damage_json(damage), "layer": nid.0 });
                filled_json(&mut v, &used);
                return Ok(v);
            }
            let damage = s.edit(HISTORY, |doc, _| replace(doc, Target { id, all_layers: false }, &p, &out, &hole))?;
            s.hint_damage(damage);
            let mut v = json!({ "damage": damage_json(damage) });
            filled_json(&mut v, &used);
            Ok(v)
        },
    )
}

#[cfg(test)]
#[path = "remove_new_layer_name_tests.rs"]
mod remove_new_layer_name_tests;

#[cfg(test)]
#[path = "remove_own_layer_tests.rs"]
mod remove_own_layer_tests;
