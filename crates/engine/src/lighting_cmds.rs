//! Lighting groups (Layer › New Lighting, user request 2026-12-09): lights shade the
//! flat-coloured drawing beneath, with cast shadows (an arm on the body, the chin on the neck, the
//! figure on the backdrop), made into ordinary layers the user can paint over: Shadow layers
//! (Shading adjustment layers, or Solid Color ones in Multiply), each light's own light layer,
//! rims, highlights, creases and ambient colour.
//!
//! The maps they are made from are measured once and kept in a hidden group inside the Lighting
//! group (so they can be looked at and painted on): the depth (the local depth model, and Nano
//! Banana's when asked for), Nano Banana's surface directions, the parts the flats divide the
//! drawing into, those parts puffed up into round shapes, and the lines. Every settings change
//! makes the output layers' masks again from them (`photocraft-algo`'s `lighting`); Make Layers
//! keeps the layers and drops the settings.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use photocraft_algo::lighting::{self as lt, Fields, Light, Style};
use photocraft_color::convert::{linear_to_srgb, srgb_to_linear};
use photocraft_color::{BlendMode, Color, ColorMode, SampleType};
use photocraft_doc::adjust::{Adjustment, Lighting, Shading};
use photocraft_doc::lighting::{LightAs, LightKind, LightRig, MapSource, Material, RigLayers, RigLight, RigPart, ShadowAs, role_of, role_xmp};
use photocraft_doc::{Document, Fill, Layer, LayerContent, LayerId, LayerMask};
use photocraft_geom::Rect;
use photocraft_ml::MlError;
use photocraft_ml::gemini::maps::Map;
use photocraft_raster::Surface;
use rayon::prelude::*;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, layer_param};
use crate::timings::{Step, Times};
use crate::{EngineError, Result, Session, allocation};

pub const NEW_ID: &str = "layer.new.lighting";
pub const SET_ID: &str = "layer.lighting.set";
pub const MAPS_ID: &str = "layer.lighting.refreshMaps";
pub const MAKE_LAYERS_ID: &str = "layer.lighting.makeLayers";
pub const AIM_ID: &str = "layer.lighting.aim";
pub const DEPTH_MAP_ID: &str = "layer.generateDepthMap";
pub const OCCLUSION_MAP_ID: &str = "layer.generateOcclusionMap";
/// The role of a map made on its own (Layer › Generate Depth Map, Generate Occlusion Map): left
/// out of what the lights and later maps look at.
const GENERATED: &str = "generated:";

const LABEL: &str = "New Lighting";
const GROUP: &str = "Lighting";
/// The hidden group of maps, and each map's role.
const MAPS: &str = "maps";
const DEPTH: &str = "map:depth";
const NB_DEPTH: &str = "map:nbDepth";
const NB_NORMALS: &str = "map:nbNormals";
const NB_OCCLUSION: &str = "map:nbOcclusion";
/// The parts puffed up: only made without the depth model, so the shapes still shade (the
/// Roundness setting went 2026-12-10).
const ROUND: &str = "map:roundness";
const ROUND_SIDE: usize = 420;
const PARTS: &str = "map:parts";
const LINES: &str = "map:lines";
/// Largest canvas, in pixels.
const MAX_PIXELS: u64 = 64 << 20;
/// Rows composited at a time.
const BAND: i32 = 512;
/// The work grid's long side: settled, and while a light or slider is being dragged.
const WORK_FINAL: usize = 1400;
const WORK_PREVIEW: usize = 520;
fn bad(cmd: &str, msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

fn ml_failed(cmd: &'static str, what: &'static str) -> impl Fn(MlError) -> EngineError {
    move |e| match e {
        MlError::Cancelled => EngineError::Cancelled,
        e => bad(cmd, format!("{what} failed: {e}")),
    }
}

/// The document with every Lighting group and generated map hidden: what the lights fall on.
fn unlit(doc: &Document) -> Document {
    let mut d = doc.clone();
    for (path, _, l) in doc.walk() {
        if (l.lighting.is_some() || role_of(l.xmp.as_deref()).is_some_and(|r| r.starts_with(GENERATED)))
            && let Some(l) = d.layer_at_mut(&path)
        {
            l.visible = false;
        }
    }
    d
}

/// The unlit drawing over white, interleaved sRGB 0..=1.
fn picture(doc: &Document, ctx: &crate::jobs::JobCtx) -> Result<Vec<f32>> {
    let seen = unlit(doc);
    let canvas = doc.bounds();
    let linear = doc.depth == SampleType::F32;
    let mut rgb = allocation::capacity(3 * canvas.width() as usize * canvas.height() as usize, "the lighting maps")?;
    for y in (canvas.y0..canvas.y1).step_by(BAND as usize) {
        ctx.check()?;
        for px in &photocraft_compose::render(&seen, Rect::new(canvas.x0, y, canvas.x1, (y + BAND).min(canvas.y1))).px {
            let a = px[3].clamp(0.0, 1.0);
            rgb.extend([0, 1, 2].map(|c| {
                let v = if linear { linear_to_srgb(px[c].max(0.0)) } else { px[c] };
                v.clamp(0.0, 1.0) * a + 1.0 - a
            }));
        }
    }
    Ok(rgb)
}

fn luma(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// A distinct colour for part `i` in the Parts map (never black, the backdrop's).
fn key_for(i: usize) -> [u8; 3] {
    let hue = (i as f32 * 137.508).rem_euclid(360.0) / 60.0;
    let light = [0.85f32, 0.6, 0.72][i % 3];
    let x = 1.0 - (hue % 2.0 - 1.0).abs();
    let (r, g, b) = match hue as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    [r, g, b].map(|v| ((0.15 + v * 0.85) * light * 255.0).round().clamp(8.0, 255.0) as u8)
}

/// A first guess at how a part takes light, from its name and colour.
fn guess_material(name: &str, rgb: [f32; 3]) -> Material {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["eye", "iris", "pupil", "glow"]) {
        return Material::Ignore;
    }
    if has(&["hair", "metal", "shoe", "boot", "leather", "glass", "armor", "armour", "sword", "lip"]) {
        return Material::Shiny;
    }
    if has(&["skin", "face", "body", "arm", "leg", "hand", "neck"]) {
        return Material::Soft;
    }
    // Skin tones: warm, light, a little saturated.
    let (mx, mn) = (rgb[0].max(rgb[1]).max(rgb[2]), rgb[0].min(rgb[1]).min(rgb[2]));
    if rgb[0] >= rgb[1] && rgb[1] >= rgb[2] && mx > 0.6 && (mx - mn) > 0.06 && (mx - mn) < 0.45 && luma(rgb) > 0.5 {
        return Material::Soft;
    }
    Material::Matte
}

/// Each part's group, when it shares one with other fills.
type Shared = Vec<Option<LayerId>>;

/// The flats: each visible Solid Color layer outside Lighting groups is a part (topmost wins):
/// one with a mask is its mask's shape; one clipped onto a layer is that layer's shape (user's
/// "jojo 95" file, 2026-12-09: a pixel layer per thing with a Color Fill clipped on it), one part
/// per clipped stack. Named by its group when it is alone in one, as the user lays them out.
/// Fills covering most of the canvas are backgrounds, not parts. The line art (Line Weight and
/// Line Thinning layers and what they are made from, or a thin, near-black fill) and everything
/// above it are not flats. Also the line art's own coverage, when it is one of those.
///
/// `pick` overrides the guessing: chosen flats (and background) are the only parts, painted pixel
/// layers among them included (their average colour); chosen line art is the lines.
/// What [`flats`] gives back.
type Flats = (Vec<u16>, Vec<RigPart>, Vec<[f32; 3]>, Shared, Option<Vec<f32>>);

fn flats(doc: &Document, pick: &RigLayers) -> Flats {
    use std::collections::HashSet;
    let canvas = doc.bounds();
    let (w, h) = (canvas.width() as usize, canvas.height() as usize);
    let mut part = vec![0u16; w * h];
    let mut info: Vec<RigPart> = Vec::new();
    let mut colors: Vec<[f32; 3]> = Vec::new();
    let mut shared: Shared = Vec::new();
    /// A layer, its group, and the layer a clipped one is clipped onto.
    type Found<'a> = (&'a Layer, Option<&'a Layer>, Option<&'a Layer>);
    fn walk<'a>(layers: &'a [Layer], parent: Option<&'a Layer>, out: &mut Vec<Found<'a>>) {
        let mut base: Option<&'a Layer> = None;
        for l in layers {
            if !l.clipped {
                base = (l.children().is_none()).then_some(l);
            }
            if !l.visible || l.lighting.is_some() {
                continue;
            }
            if let Some(ch) = l.children() {
                walk(ch, Some(l), out);
            } else {
                out.push((l, parent, if l.clipped { base.filter(|b| b.visible) } else { None }));
            }
        }
    }
    fn leaves(l: &Layer, out: &mut HashSet<LayerId>) {
        match l.children() {
            Some(ch) => ch.iter().filter(|c| c.visible && c.lighting.is_none()).for_each(|c| leaves(c, out)),
            None => {
                out.insert(l.id);
            }
        }
    }
    let chosen = |ids: &[u64]| {
        let mut out = HashSet::new();
        ids.iter().filter_map(|id| doc.layer(LayerId(*id))).for_each(|l| leaves(l, &mut out));
        out
    };
    let (pick_lines, pick_flats, pick_back) = (chosen(&pick.line_art), chosen(&pick.flats), chosen(&pick.background));
    let picked = !pick_flats.is_empty() || !pick_back.is_empty();
    let mut found = Vec::new();
    walk(&doc.layers, None, &mut found);
    let mut lines: HashSet<LayerId> = pick_lines.clone();
    for (_, _, l) in doc.walk() {
        if let Some(w) = &l.line_weight {
            lines.extend([l.id, w.source]);
        }
        if let Some(t) = &l.line_thin {
            lines.extend([l.id, t.source]);
        }
    }
    if picked {
        found.retain(|(l, _, b)| {
            let mine = |id: LayerId| pick_flats.contains(&id) || pick_back.contains(&id);
            mine(l.id) || b.is_some_and(|b| mine(b.id))
        });
    } else if let Some(first) = found.iter().position(|(l, _, _)| lines.contains(&l.id)) {
        found.truncate(first);
    }
    let mut line_art: Option<Vec<f32>> = None;
    let add_lines = |a: Vec<f32>, line_art: &mut Option<Vec<f32>>| match line_art {
        Some(v) => v.iter_mut().zip(a).for_each(|(v, a)| *v = v.max(a)),
        None => *line_art = Some(a),
    };
    // How much of a layer's own shape (its pixels' alpha, times its mask) covers each pixel;
    // `dark`: only its dark pixels (line art drawn on white).
    let shape = |l: &Layer, values: &mut Vec<f32>, dark: bool| -> Option<Vec<f32>> {
        let mut a: Vec<f32> = match l.surface() {
            Some(s) => {
                s.read_region_into(canvas, values);
                let ch = s.channels().max(1);
                values
                    .chunks_exact(ch)
                    .map(|c| {
                        let alpha = if ch == 4 || ch == 2 { c[ch - 1] } else { 1.0 };
                        let l = if ch >= 3 { luma([c[0], c[1], c[2]]) } else { c[0] };
                        if dark { alpha * ((0.85 - l) / 0.6).clamp(0.0, 1.0) } else { alpha }
                    })
                    .collect()
            }
            None => vec![1.0; w * h],
        };
        if let Some(m) = l.mask.as_ref().filter(|m| m.enabled) {
            m.surface.read_region_into(canvas, values);
            let ch = m.surface.channels().max(1);
            a.iter_mut().zip(values.chunks_exact(ch)).for_each(|(a, v)| *a *= v[0]);
        }
        (a.len() == w * h).then_some(a)
    };
    let mut values = Vec::new();
    // The line art layers' own pixels: the ones chosen, else a Line Weight layer's source.
    if !pick_lines.is_empty() {
        for l in pick_lines.iter().filter_map(|id| doc.layer(*id)) {
            if let Some(a) = shape(l, &mut values, true) {
                add_lines(a, &mut line_art);
            }
        }
    } else {
        for (_, _, l) in doc.walk() {
            if let Some(src) = l.line_weight.as_ref().map(|w| w.source).or(l.line_thin.as_ref().map(|t| t.source))
                && let Some(sl) = doc.layer(src).filter(|s| s.children().is_none())
                && let Some(a) = shape(sl, &mut values, false)
            {
                add_lines(a, &mut line_art);
            }
        }
    }
    // Pixel layers with a Color Fill clipped on them take that fill's colour.
    let filled: HashSet<LayerId> = found.iter().filter(|(l, _, _)| matches!(l.content, LayerContent::Fill(Fill::Solid(_)))).filter_map(|(_, _, b)| b.map(|b| b.id)).collect();
    let mut stacks = HashSet::new();
    for (l, parent, base) in found {
        if info.len() >= photocraft_doc::lighting::MAX_PARTS || lines.contains(&l.id) {
            continue;
        }
        let own_mask = l.mask.as_ref().is_some_and(|m| m.enabled);
        let back = pick_back.contains(&l.id) || base.is_some_and(|b| pick_back.contains(&b.id));
        let (cover, rgb): (Vec<f32>, [f32; 3]) = match (&l.content, l.clipped, base) {
            (LayerContent::Fill(Fill::Solid(c)), _, _) if c.mode != ColorMode::Rgb => continue,
            (LayerContent::Fill(Fill::Solid(c)), true, Some(b)) => {
                if !stacks.insert(b.id) {
                    continue;
                }
                let (Some(mut a), mine) = (shape(b, &mut values, false), own_mask.then(|| shape(l, &mut values, false)).flatten()) else { continue };
                if let Some(m) = mine {
                    a.iter_mut().zip(m).for_each(|(a, m)| *a *= m);
                }
                (a, [c.c[0], c.c[1], c.c[2]])
            }
            (LayerContent::Fill(Fill::Solid(c)), false, _) if own_mask => {
                let Some(a) = shape(l, &mut values, false) else { continue };
                (a, [c.c[0], c.c[1], c.c[2]])
            }
            // A painted flat, when chosen: its average colour.
            (LayerContent::Raster(_), false, _) if picked && !filled.contains(&l.id) => {
                let Some(s) = l.surface() else { continue };
                s.read_region_into(canvas, &mut values);
                let ch = s.channels().max(1);
                if ch < 3 {
                    continue;
                }
                let (mut sum, mut n) = ([0.0f64; 3], 0usize);
                for c in values.chunks_exact(ch) {
                    if ch < 4 || c[3] > 0.5 {
                        (0..3).for_each(|i| sum[i] += f64::from(c[i]));
                        n += 1;
                    }
                }
                let Some(a) = shape(l, &mut values, false) else { continue };
                (a, sum.map(|v| (v / n.max(1) as f64) as f32))
            }
            _ => continue,
        };
        let covered = cover.iter().filter(|v| **v > 0.5).count();
        if covered < 16 || (covered * 10 > w * h * 6 && !back) {
            continue;
        }
        let rgb = rgb.map(|v| v.clamp(0.0, 1.0));
        // Near-black and thin: the line art, drawn as a fill.
        if !picked && pick_lines.is_empty() && !l.clipped && luma(rgb) < 0.15 && thin(&cover, w, h) {
            add_lines(cover, &mut line_art);
            break;
        }
        let index = info.len() as u16 + 1;
        for (p, v) in part.iter_mut().zip(&cover) {
            if *v > 0.5 {
                *p = index;
            }
        }
        let alone = parent.and_then(Layer::children).is_some_and(|ch| ch.iter().filter(|c| c.visible && !c.clipped && c.lighting.is_none()).count() == 1);
        let name = match parent {
            Some(g) if alone && !g.name.starts_with("Flat Colors") => g.name.clone(),
            _ if l.clipped => base.map_or_else(|| l.name.clone(), |b| b.name.clone()),
            _ => l.name.clone(),
        };
        let material = if back { Material::Background } else { guess_material(&name, rgb) };
        info.push(RigPart { material, name, key: key_for(info.len()), color: rgb.map(|v| (v * 255.0).round() as u8) });
        colors.push(rgb);
        shared.push(parent.filter(|_| !alone).map(|g| g.id));
    }
    (part, info, colors, shared, line_art)
}

/// Whether a shape is made of strokes: most of it has an edge within a few pixels.
fn thin(cover: &[f32], w: usize, h: usize) -> bool {
    let r = (w.max(h) / 600).max(3);
    let on = |x: usize, y: usize| cover[y * w + x] > 0.5;
    let (mut inside, mut near_edge) = (0usize, 0usize);
    // Every few pixels is plenty to tell.
    for y in (r..h.saturating_sub(r)).step_by(3) {
        for x in (r..w.saturating_sub(r)).step_by(3) {
            if on(x, y) {
                inside += 1;
                if !(on(x - r, y) && on(x + r, y) && on(x, y - r) && on(x, y + r)) {
                    near_edge += 1;
                }
            }
        }
    }
    inside > 0 && near_edge * 5 > inside * 2
}

/// How much each pixel is line art: darker than its part's flat colour (or than paper).
fn ink(rgb: &[f32], part: &[u16], colors: &[[f32; 3]]) -> Vec<f32> {
    rgb.par_chunks_exact(3)
        .zip(part.par_iter())
        .map(|(c, p)| {
            let l = luma([c[0], c[1], c[2]]);
            match colors.get(usize::from(*p).wrapping_sub(1)) {
                Some(f) => {
                    let lf = luma(*f);
                    ((lf - l) / lf.max(0.15) * 1.8 - 0.1).clamp(0.0, 1.0)
                }
                None => ((0.55 - l) / 0.35).clamp(0.0, 1.0),
            }
        })
        .collect()
}

/// Background shapes drawn as flats (brush strokes behind the figure): the bottom group of the
/// flats, when it holds several fills and the depth model puts most of them back with the paper
/// (middle depth within a quarter of the way from the paper's to the nearest part's). Only that
/// group: depth alone is unsure (a white shirt on white paper read as far), and a thing in a
/// group of its own is never background. The user can change it under Materials.
fn guess_background(parts: &mut [RigPart], part: &[u16], near: &[f32], shared: &Shared) {
    let Some(group) = shared.first().copied().flatten() else { return };
    let members = shared.iter().take_while(|g| **g == Some(group)).count();
    if members < 2 || shared.iter().skip(members).any(|g| *g == Some(group)) {
        return;
    }
    let mut by: Vec<Vec<f32>> = vec![Vec::new(); parts.len() + 1];
    for (k, p) in part.iter().enumerate().step_by(7) {
        if let (Some(v), Some(d)) = (by.get_mut(usize::from(*p)), near.get(k)) {
            v.push(*d);
        }
    }
    let median = |v: &mut Vec<f32>| {
        if v.is_empty() {
            return None;
        }
        v.sort_by(f32::total_cmp);
        Some(v[v.len() / 2])
    };
    let mid: Vec<Option<f32>> = by.iter_mut().map(median).collect();
    let paper = mid.first().copied().flatten().unwrap_or(0.0);
    let top = mid.iter().skip(1).flatten().copied().fold(paper, f32::max);
    if top - paper < 0.05 {
        return;
    }
    let far = mid.iter().skip(1).take(members).filter(|m| m.is_some_and(|m| m - paper < 0.25 * (top - paper))).count();
    if far * 2 > members {
        for p in parts.iter_mut().take(members) {
            p.material = Material::Background;
        }
    }
}

/// `part` with background parts made backdrop (0).
fn without_background(part: &[u16], rig: &LightRig) -> Option<Vec<u16>> {
    let bg: Vec<bool> = std::iter::once(false).chain(rig.parts.iter().map(|p| p.material == Material::Background)).collect();
    bg.iter().any(|b| *b).then(|| part.iter().map(|p| if bg.get(usize::from(*p)).copied().unwrap_or(false) { 0 } else { *p }).collect())
}

/// What Nano Banana drew, sampled at each page pixel.
fn placed(f: &photocraft_ml::gemini::flats::Flats, (w, h): (usize, usize)) -> Vec<[f32; 3]> {
    let (aw, ah) = f.size;
    (0..w * h)
        .into_par_iter()
        .map(|k| {
            let ax = ((k % w) as f64 * f.scale + f.dx).clamp(0.0, (aw.max(1) - 1) as f64);
            let ay = ((k / w) as f64 * f.scale + f.dy).clamp(0.0, (ah.max(1) - 1) as f64);
            let (x0, y0) = (ax as usize, ay as usize);
            let (x1, y1) = ((x0 + 1).min(aw - 1), (y0 + 1).min(ah - 1));
            let (tx, ty) = ((ax - x0 as f64) as f32, (ay - y0 as f64) as f32);
            let at = |x: usize, y: usize, c: usize| f.rgb.get(3 * (y * aw + x) + c).copied().unwrap_or(0.0);
            [0, 1, 2].map(|c| {
                let a = at(x0, y0, c) + (at(x1, y0, c) - at(x0, y0, c)) * tx;
                let b = at(x0, y1, c) + (at(x1, y1, c) - at(x0, y1, c)) * tx;
                a + (b - a) * ty
            })
        })
        .collect()
}

/// The maps, measured from the page, at its size.
struct Measured {
    depth: Option<Vec<f32>>,
    nb_depth: Option<Vec<f32>>,
    nb_normals: Option<Vec<[f32; 3]>>,
    nb_occlusion: Option<Vec<f32>>,
    roundness: Option<Vec<f32>>,
    part: Vec<u16>,
    parts: Vec<RigPart>,
    ink: Vec<f32>,
    /// The figure's middle and size (for the ring).
    ring: [f32; 3],
    /// Pictures Google drew.
    billed: usize,
}

/// Which maps to make.
#[derive(Clone, Copy, Debug)]
struct Wants {
    local_depth: bool,
    nb_depth: bool,
    nb_normals: bool,
    nb_occlusion: bool,
}

/// The steps [`measure`] goes through, and the one after it (`then`: what the command does with
/// the maps), for the progress. Each map Google draws takes about as long as the others, a minute
/// and more for the three, where this computer's own work is seconds.
fn steps(wants: Wants, doc: &Document, then: &'static str) -> Vec<Step> {
    let canvas = doc.bounds();
    let size = (canvas.width(), canvas.height());
    let map = |what| Step::request(what, photocraft_ml::gemini::Version::V3.name(), size, "");
    let mut v = vec![Step::local("lighting.look", "", size)];
    v.push(if wants.local_depth { depth_step(size) } else { Step::local("lighting.round", "", size) });
    v.extend(wants.nb_depth.then(|| map(MAP_DEPTH)));
    v.extend(wants.nb_normals.then(|| map(MAP_NORMALS)));
    v.extend(wants.nb_occlusion.then(|| map(MAP_OCCLUSION)));
    v.push(Step::local(then, "", size));
    v
}

/// The requests for Nano Banana's maps, as [`crate::timings`] keeps them.
const MAP_DEPTH: &str = "map.depth";
const MAP_NORMALS: &str = "map.normals";
const MAP_OCCLUSION: &str = "map.occlusion";

/// The local depth model's step.
pub(crate) fn depth_step(size: (u32, u32)) -> Step {
    Step::local("depth", crate::timings::model_name("Depth Anything 3", photocraft_ml::depth::ready()), size)
}

fn measure(doc: &Document, wants: Wants, pick: &RigLayers, ctx: &crate::jobs::JobCtx, cmd: &'static str) -> Result<Measured> {
    let canvas = doc.bounds();
    let (w, h) = (canvas.width() as usize, canvas.height() as usize);
    ctx.begin("lighting.look", "Looking at the drawing…");
    let rgb = picture(doc, ctx)?;
    let (mut part, mut parts, colors, shared, line_art) = flats(doc, pick);
    // The line art's own layer when it is known; else what is darker than its flat.
    let mut ink_v = match line_art {
        Some(a) => a.into_iter().map(|v| v.clamp(0.0, 1.0)).collect(),
        None => ink(&rgb, &part, &colors),
    };
    if parts.is_empty() {
        // No flats: whatever isn't paper is one part.
        for (k, c) in rgb.as_chunks::<3>().0.iter().enumerate() {
            let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
            if luma([c[0], c[1], c[2]]) < 0.9 || mx - mn > 0.1 {
                part[k] = 1;
            }
        }
        parts.push(RigPart { name: "Drawing".into(), key: key_for(0), color: [200, 200, 200], material: Material::Matte });
    }
    ctx.check()?;
    lt::close_parts(&mut part, &ink_v, (w, h));
    // Ink with no part round it is the paper's dirt, not the figure's line art.
    for (i, p) in ink_v.iter_mut().zip(&part) {
        if *p == 0 {
            *i = 0.0;
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for (k, p) in part.iter().enumerate() {
        if *p != 0 {
            let (x, y) = (k % w, k / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    let ring = if x1 >= x0 && y1 >= y0 {
        [(x0 + x1) as f32 / 2.0 + canvas.x0 as f32, (y0 + y1) as f32 / 2.0 + canvas.y0 as f32, ((x1 - x0).max(y1 - y0) as f32 * 0.55).min(w.max(h) as f32 * 0.48).max(16.0)]
    } else {
        [canvas.x0 as f32 + w as f32 / 2.0, canvas.y0 as f32 + h as f32 / 2.0, w.min(h) as f32 * 0.45]
    };
    let mut depth = None;
    if wants.local_depth {
        ctx.begin("depth", if photocraft_ml::depth::ready() { "Working out the depth…" } else { "Loading the depth model…" });
        let bytes: Vec<u8> = rgb.iter().map(|v| (v * 255.0).round() as u8).collect();
        let d = photocraft_ml::depth::estimate(&bytes, (w, h), &|| ctx.cancelled()).map_err(ml_failed(cmd, "the depth map"))?;
        ctx.check()?;
        let near = photocraft_algo::joint_upscale::joint_upscale(&d.near, &d.seen, (d.side, d.side), &bytes, (w, h));
        if near.len() != w * h {
            return Err(bad(cmd, "the depth map failed: it has the wrong size"));
        }
        if pick.flats.is_empty() && pick.background.is_empty() {
            guess_background(&mut parts, &part, &near, &shared);
        }
        depth = Some(near);
    }
    let roundness = if depth.is_none() {
        ctx.begin("lighting.round", "Rounding the shapes…");
        Some(lt::roundness(&part, (w, h), ROUND_SIDE, &|| ctx.cancelled()).ok_or(EngineError::Cancelled)?)
    } else {
        None
    };
    let mut billed = 0;
    let mut nb_depth = None;
    if wants.nb_depth {
        let f = ctx.timed(MAP_DEPTH, "Nano Banana 3 is sculpting the depth…", |ctl| photocraft_ml::gemini::maps::map(rgb.clone(), (w as u32, h as u32), Map::Depth, ctl));
        billed += 1;
        let f = f.map_err(ml_failed(cmd, "Nano Banana's depth map"))?;
        nb_depth = Some(placed(&f, (w, h)).into_iter().map(|c| (c[0] + c[1] + c[2]) / 3.0).collect());
    }
    let mut nb_normals = None;
    if wants.nb_normals {
        let f = ctx.timed(MAP_NORMALS, "Nano Banana 3 is sculpting the surfaces…", |ctl| photocraft_ml::gemini::maps::map(rgb.clone(), (w as u32, h as u32), Map::Normals, ctl));
        billed += 1;
        let f = f.map_err(ml_failed(cmd, "Nano Banana's normal map"))?;
        nb_normals = Some(placed(&f, (w, h)));
    }
    let mut nb_occlusion = None;
    if wants.nb_occlusion {
        let f = ctx.timed(MAP_OCCLUSION, "Nano Banana 3 is shading the occlusion…", |ctl| photocraft_ml::gemini::maps::map(rgb.clone(), (w as u32, h as u32), Map::Occlusion, ctl));
        billed += 1;
        let f = f.map_err(ml_failed(cmd, "Nano Banana's ambient occlusion"))?;
        nb_occlusion = Some(placed(&f, (w, h)).into_iter().map(|c| (c[0] + c[1] + c[2]) / 3.0).collect());
    }
    ctx.check()?;
    Ok(Measured { depth, nb_depth, nb_normals, nb_occlusion, roundness, part, parts, ink: ink_v, ring, billed })
}

/// A hidden raster layer holding `rgb` (one triple a pixel), raw values whatever the depth.
fn map_layer(doc: &Document, name: &str, role: &str, rgb: impl Iterator<Item = [f32; 3]>) -> Result<Layer> {
    let canvas = doc.bounds();
    let mut px = allocation::capacity(4 * canvas.width() as usize * canvas.height() as usize, "the lighting maps")?;
    for c in rgb {
        px.extend([c[0], c[1], c[2], 1.0]);
    }
    let mut l = Layer::raster(name, doc.pixel_format());
    if let Some(s) = l.surface_mut() {
        s.write_region_par(canvas, &px);
    }
    l.visible = false;
    l.xmp = Some(role_xmp(role).into());
    Ok(l)
}

/// The maps group for what was measured.
fn maps_group(doc: &Document, m: &Measured, parts: &[RigPart]) -> Result<Layer> {
    let mut children = Vec::new();
    let keys: Vec<[f32; 3]> = parts.iter().map(|p| p.key.map(|v| f32::from(v) / 255.0)).collect();
    children.push(map_layer(doc, "Parts", PARTS, m.part.iter().map(|p| keys.get(usize::from(*p).wrapping_sub(1)).copied().unwrap_or([0.0; 3])))?);
    children.push(map_layer(doc, "Lines", LINES, m.ink.iter().map(|i| [1.0 - i; 3]))?);
    if let Some(r) = &m.roundness {
        children.push(map_layer(doc, "Roundness", ROUND, r.iter().map(|r| [r.clamp(0.0, 1.0); 3]))?);
    }
    if let Some(d) = &m.depth {
        children.push(map_layer(doc, "Depth", DEPTH, d.iter().map(|v| [v.clamp(0.0, 1.0); 3]))?);
    }
    if let Some(d) = &m.nb_depth {
        children.push(map_layer(doc, "Depth (Nano Banana)", NB_DEPTH, d.iter().map(|v| [v.clamp(0.0, 1.0); 3]))?);
    }
    if let Some(n) = &m.nb_normals {
        children.push(map_layer(doc, "Surfaces (Nano Banana)", NB_NORMALS, n.iter().map(|c| c.map(|v| v.clamp(0.0, 1.0))))?);
    }
    if let Some(o) = &m.nb_occlusion {
        children.push(map_layer(doc, "Occlusion (Nano Banana)", NB_OCCLUSION, o.iter().map(|v| [v.clamp(0.0, 1.0); 3]))?);
    }
    let mut g = Layer::group("Lighting Maps", children);
    g.visible = false;
    g.xmp = Some(role_xmp(MAPS).into());
    if let LayerContent::Group(gr) = &mut g.content {
        gr.expanded = false;
    }
    Ok(g)
}

/// Replaces the maps in `group` with `fresh`, keeping maps it doesn't have (a Nano Banana map
/// not asked for again).
fn put_maps(group: &mut Layer, mut fresh: Layer) {
    let Some(children) = group.children_mut() else { return };
    if let Some(old) = children.iter().position(|l| role_of(l.xmp.as_deref()) == Some(MAPS)) {
        let old = children.remove(old);
        if let (Some(kept), Some(new)) = (old.children(), fresh.children_mut()) {
            for l in kept {
                let role = role_of(l.xmp.as_deref());
                if role.is_some() && !new.iter().any(|n| role_of(n.xmp.as_deref()) == role) {
                    new.push(l.clone());
                }
            }
        }
    }
    children.insert(0, fresh);
}

// ---------------------------------------------------------------------------------------------
// Rendering.

/// The maps read back from a group, at the page's size, with what the cache knows them by.
struct Prep {
    group: LayerId,
    stamp: u64,
    size: (usize, usize),
    /// Shared with renders, so a relight doesn't copy them (2026-12-11: a drag step copied
    /// both, 72 MB on a 3000 × 4000 page).
    part: Arc<Vec<u16>>,
    ink: Arc<Vec<f32>>,
    depth: Option<Vec<f32>>,
    nb_depth: Option<Vec<f32>>,
    /// Nano Banana's surface directions as drawn (0..=1 colours), shared with renders.
    nb_normals: Option<Arc<Vec<[f32; 3]>>>,
    /// Nano Banana's ambient occlusion (1 open, 0 shut in), at the page's size.
    nb_occlusion: Option<Arc<Vec<f32>>>,
    /// Without a depth map: the parts puffed up.
    roundness: Option<Vec<f32>>,
    /// Work grids already made from these maps, by long side.
    grids: Vec<(usize, Arc<Grid>)>,
}

/// The maps on a work grid.
struct Grid {
    w: usize,
    h: usize,
    part: Vec<u16>,
    depth: Vec<f32>,
    nb_depth: Option<Vec<f32>>,
    nb_normals: Option<Vec<[f32; 3]>>,
    /// The fine relief in `nb_normals` (`lt::relief`).
    relief: Option<Vec<f32>>,
    /// Without a depth map: the parts puffed up, so they still shade.
    roundness: Option<Vec<f32>>,
}

static CACHE: Mutex<Option<Prep>> = Mutex::new(None);

/// A Lighting group's hidden group of maps.
pub fn maps_group_of(group: &Layer) -> Option<&Layer> {
    group.children()?.iter().find(|l| role_of(l.xmp.as_deref()) == Some(MAPS))
}

/// Whether the group has the map of `role` (such as `map:nbNormals`).
pub fn has_map(group: &Layer, role: &str) -> bool {
    maps_group_of(group).and_then(Layer::children).is_some_and(|ch| ch.iter().any(|l| role_of(l.xmp.as_deref()) == Some(role)))
}

fn maps_of(group: &Layer) -> HashMap<String, &Layer> {
    let mut out = HashMap::new();
    for g in group.children().unwrap_or(&[]) {
        if role_of(g.xmp.as_deref()) == Some(MAPS) {
            for l in g.children().unwrap_or(&[]) {
                if let Some(r) = role_of(l.xmp.as_deref()) {
                    out.insert(r.to_string(), l);
                }
            }
        }
    }
    out
}

/// A cheap fingerprint of the maps: a few rows of each, and their ids.
fn stamp(maps: &HashMap<String, &Layer>, canvas: Rect) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    let mut roles: Vec<&String> = maps.keys().collect();
    roles.sort();
    let mut row = Vec::new();
    for r in roles {
        r.hash(&mut hs);
        let l = maps[r];
        l.id.0.hash(&mut hs);
        if let Some(s) = l.surface() {
            for k in 0..24 {
                let y = canvas.y0 + (canvas.height() as i32 * (2 * k + 1)) / 48;
                s.read_region_into(Rect::new(canvas.x0, y, canvas.x1, y + 1), &mut row);
                for v in row.iter().step_by(3) {
                    v.to_bits().hash(&mut hs);
                }
            }
        }
    }
    hs.finish()
}

fn read_rgb(l: &Layer, canvas: Rect) -> Option<Vec<[f32; 3]>> {
    let s = l.surface()?;
    let mut v = Vec::new();
    s.read_region_into(canvas, &mut v);
    let ch = s.channels().max(1);
    Some(v.chunks_exact(ch).map(|c| [c[0], c.get(1).copied().unwrap_or(c[0]), c.get(2).copied().unwrap_or(c[0])]).collect())
}

fn read_grey(l: &Layer, canvas: Rect) -> Option<Vec<f32>> {
    Some(read_rgb(l, canvas)?.into_iter().map(|c| (c[0] + c[1] + c[2]) / 3.0).collect())
}

/// The maps of `group`, read into `cache` (kept when unchanged).
fn prep<'c>(cache: &'c mut Option<Prep>, doc: &Document, group: &Layer, rig: &LightRig) -> &'c mut Prep {
    let canvas = doc.bounds();
    let maps = maps_of(group);
    let st = stamp(&maps, canvas);
    let fresh = cache.as_ref().is_some_and(|p| p.group == group.id && p.stamp == st && p.size == (canvas.width() as usize, canvas.height() as usize));
    if !fresh {
        *cache = None;
    }
    cache.get_or_insert_with(|| read_prep(doc, group, rig, &maps, st))
}

fn read_prep(doc: &Document, group: &Layer, rig: &LightRig, maps: &HashMap<String, &Layer>, st: u64) -> Prep {
    let canvas = doc.bounds();
    let (w, h) = (canvas.width() as usize, canvas.height() as usize);
    let keys: HashMap<[u8; 3], u16> = rig.parts.iter().enumerate().map(|(i, p)| (p.key, i as u16 + 1)).collect();
    let unknown = rig.parts.len() as u16 + 1;
    let part: Vec<u16> = match maps.get(PARTS).and_then(|l| read_rgb(l, canvas)) {
        Some(v) => v
            .iter()
            .map(|c| {
                let k = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                if k == [0, 0, 0] { 0 } else { keys.get(&k).copied().unwrap_or(unknown) }
            })
            .collect(),
        None => vec![1; w * h],
    };
    let ink: Vec<f32> = maps.get(LINES).and_then(|l| read_grey(l, canvas)).map_or_else(|| vec![0.0; w * h], |v| v.into_iter().map(|g| (1.0 - g).clamp(0.0, 1.0)).collect());
    let depth = maps.get(DEPTH).and_then(|l| read_grey(l, canvas));
    let nb_depth = maps.get(NB_DEPTH).and_then(|l| read_grey(l, canvas));
    let nb_normals = maps.get(NB_NORMALS).and_then(|l| read_rgb(l, canvas)).map(Arc::new);
    let nb_occlusion = maps.get(NB_OCCLUSION).and_then(|l| read_grey(l, canvas)).map(Arc::new);
    let roundness = maps.get(ROUND).and_then(|l| read_grey(l, canvas));
    
    Prep { group: group.id, stamp: st, size: (w, h), part: Arc::new(part), ink: Arc::new(ink), depth, nb_depth, nb_normals, nb_occlusion, roundness, grids: Vec::new() }
}

fn grid(p: &mut Prep, long: usize) -> Arc<Grid> {
    if let Some((_, g)) = p.grids.iter().find(|(l, _)| *l == long) {
        return Arc::clone(g);
    }
    let (w, h) = p.size;
    let k = (w.max(h) as f32 / long as f32).max(1.0);
    let (sw, sh) = (((w as f32 / k).round() as usize).max(2), ((h as f32 / k).round() as usize).max(2));
    let shrink = |v: &[f32]| lt::shrink(v, (w, h), (sw, sh));
    let normals = p.nb_normals.as_ref().map(|n| {
        let ch = |i: usize| shrink(&n.iter().map(|c| c[i] * 2.0 - 1.0).collect::<Vec<_>>());
        let (x, y, z) = (ch(0), ch(1), ch(2));
        // Green is up in the map, down on the grid.
        (0..sw * sh).map(|i| [x[i], -y[i], z[i].max(0.05)]).collect()
    });
    let part = lt::shrink_labels(&p.part, (w, h), (sw, sh));
    let relief = normals.as_ref().map(|n: &Vec<[f32; 3]>| lt::relief(n, &part, sw, sh));
    let g = Arc::new(Grid {
        w: sw,
        h: sh,
        part,
        relief,
        depth: p.depth.as_deref().map_or_else(|| vec![0.5; sw * sh], shrink),
        nb_depth: p.nb_depth.as_deref().map(shrink),
        nb_normals: normals,
        roundness: if p.depth.is_none() { p.roundness.as_deref().map(shrink) } else { None },
    });
    p.grids.push((long, Arc::clone(&g)));
    g
}

fn algo_material(m: Material) -> lt::Material {
    match m {
        Material::Matte => lt::Material::MATTE,
        Material::Soft => lt::Material::SKIN,
        Material::Shiny => lt::Material::SHINY,
        Material::Ignore => lt::Material::IGNORE,
        Material::Background => lt::Material::MATTE,
    }
}

/// How far from the figure's middle the sun stands for its fade, in ring radii: where a new lamp
/// starts (0.6 left, 0.6 up, 0.4 high).
const SUN_NEAR: f32 = 0.94;

/// The direction toward a light at `angle` round the picture and `height` (degrees).
pub fn direction(angle: f32, height: f32) -> [f32; 3] {
    let (a, e) = (angle.to_radians(), height.to_radians());
    [e.cos() * a.cos(), -e.cos() * a.sin(), e.sin()]
}

/// One output layer: its role, name and what it is.
#[derive(Clone, Debug, PartialEq)]
struct Out {
    role: String,
    name: String,
    kind: OutKind,
    /// The light it belongs to (index into the rig's lights).
    light: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
enum OutKind {
    Shading,
    Lighting([f32; 3]),
    Solid([f32; 3], BlendMode),
    /// A pixel layer of the ambient light's sky-to-ground colours.
    Ambient(BlendMode),
}

/// A Solid Color light layer's colour: the light's, dimmed for the modes that brighten hard (a
/// white Color Dodge at full strength turns everything white).
fn solid_light(c: [f32; 3], blend: BlendMode) -> [f32; 3] {
    let k = match blend {
        BlendMode::ColorDodge | BlendMode::LinearDodge => 0.3,
        BlendMode::Screen | BlendMode::Lighten => 0.45,
        _ => 1.0,
    };
    c.map(|v| v * k)
}

/// The output layers the settings call for, bottom to top.
fn outputs(rig: &LightRig) -> Vec<Out> {
    let o = &rig.outputs;
    let shading = rig.lights.iter().any(|l| l.on && l.shades && matches!(l.kind, LightKind::Sun | LightKind::Lamp));
    let shadow_kind = |c: [f32; 3]| match o.shadow_as {
        ShadowAs::Shading => OutKind::Shading,
        ShadowAs::Solid => OutKind::Solid(c, o.shadow_blend),
    };
    let mut v = Vec::new();
    // In tones (2): one Shadow layer as the user shades by hand, the main shadow grey, the deep
    // shadow and occlusion on toward white. Otherwise (1, the default) the shadow white and the
    // ambient occlusion its own layer over it, as before 2026-12-10.
    let toned = rig.tones >= 2;
    if shading || (toned && rig.creases > 0.0) {
        v.push(Out { role: "shadow".into(), name: "Shadow".into(), kind: shadow_kind(o.shadow_color), light: None });
    }
    if !toned && rig.creases > 0.0 {
        v.push(Out { role: "occlusion".into(), name: "Ambient Occlusion".into(), kind: shadow_kind(o.shadow_color), light: None });
    }
    for (i, l) in rig.lights.iter().enumerate().filter(|(_, l)| l.on && l.kind == LightKind::Ambient) {
        v.push(Out { role: format!("ambient:{}", l.id), name: l.name.clone(), kind: OutKind::Ambient(o.ambient_blend), light: Some(i) });
    }
    for (i, l) in rig.lights.iter().enumerate().filter(|(_, l)| l.on && l.light_layer && matches!(l.kind, LightKind::Sun | LightKind::Lamp)) {
        let kind = match o.light_as {
            LightAs::Lighting => OutKind::Lighting(l.color),
            LightAs::Solid => OutKind::Solid(solid_light(l.color, o.light_blend), o.light_blend),
        };
        v.push(Out { role: format!("light:{}", l.id), name: format!("{} Light", l.name), kind, light: Some(i) });
    }
    for (i, l) in rig.lights.iter().enumerate().filter(|(_, l)| l.on && l.kind == LightKind::Rim) {
        let kind = match o.light_as {
            LightAs::Lighting => OutKind::Lighting(l.color),
            LightAs::Solid => OutKind::Solid(solid_light(l.color, o.rim_blend).map(|c| (c * 2.0).min(1.0)), o.rim_blend),
        };
        v.push(Out { role: format!("rim:{}", l.id), name: l.name.clone(), kind, light: Some(i) });
    }
    let shiny = rig.parts.iter().any(|p| matches!(p.material, Material::Shiny | Material::Soft));
    let lit = rig.lights.iter().any(|l| l.on && matches!(l.kind, LightKind::Sun | LightKind::Lamp));
    if rig.highlights && shiny && lit {
        v.push(Out { role: "highlight".into(), name: "Highlights".into(), kind: OutKind::Solid([1.0, 0.98, 0.94], o.highlight_blend), light: None });
    }
    // Light on the lines: dodging and screening leave black lines black, so the lit lines are
    // their own layer, the key light's colour over the line art where it falls.
    if rig.light_on_lines > 0.0
        && let Some((i, l)) = rig.lights.iter().enumerate().find(|(_, l)| l.on && l.shades && matches!(l.kind, LightKind::Sun | LightKind::Lamp))
    {
        v.push(Out { role: "lines".into(), name: "Lit Lines".into(), kind: OutKind::Solid(l.color, BlendMode::Normal), light: Some(i) });
    }
    v
}

fn content_for(kind: &OutKind, doc: &Document) -> LayerContent {
    match kind {
        // Shading 2 (the colour picker's axes): the one in the menus, where the user's presets are.
        OutKind::Shading => LayerContent::Adjustment(Adjustment::Shading(Shading::picker())),
        OutKind::Lighting(c) => LayerContent::Adjustment(Adjustment::Lighting(Lighting { light: *c, glow: *c, ..Lighting::default() })),
        OutKind::Solid(c, _) => LayerContent::Fill(Fill::Solid(Color::rgb(c[0], c[1], c[2])).in_mode(doc.mode)),
        OutKind::Ambient(_) => LayerContent::Raster(Surface::new(doc.pixel_format())),
    }
}

/// Whether `l`'s content is already of `kind` (so the user's own tweaks to it are kept).
fn same_kind(l: &Layer, kind: &OutKind) -> bool {
    match (&l.content, kind) {
        // An old Shading (not Shading 2) is made again as Shading 2.
        (LayerContent::Adjustment(Adjustment::Shading(s)), OutKind::Shading) => s.picker_axes,
        (LayerContent::Adjustment(Adjustment::Lighting(_)), OutKind::Lighting(_))
        | (LayerContent::Fill(Fill::Solid(_)), OutKind::Solid(..))
        | (LayerContent::Raster(_), OutKind::Ambient(_)) => true,
        _ => false,
    }
}

/// The group's output layers made to match `wanted`: missing ones added, unwanted ones removed,
/// kinds and colours kept in step, the outputs in order above the maps and under the user's own
/// layers.
fn sync_outputs(doc: &Document, group: &mut Layer, wanted: &[Out]) -> Result<()> {
    let sample = doc.depth;
    let Some(children) = group.children_mut() else { return Ok(()) };
    let mut maps = Vec::new();
    let mut own = Vec::new();
    let mut by_role: HashMap<String, Layer> = HashMap::new();
    for l in children.drain(..) {
        match role_of(l.xmp.as_deref()).map(str::to_string) {
            Some(r) if r == MAPS => maps.push(l),
            Some(r) => {
                by_role.insert(r, l);
            }
            None => own.push(l),
        }
    }
    let mut outs = Vec::new();
    for o in wanted {
        let mut l = match by_role.remove(&o.role) {
            Some(l) if same_kind(&l, &o.kind) => l,
            Some(mut l) => {
                l.content = content_for(&o.kind, doc);
                l
            }
            None => {
                let mut l = Layer::new(o.name.clone(), content_for(&o.kind, doc));
                l.xmp = Some(role_xmp(&o.role).into());
                // A second full shadow over the first is heavy (a dark patch over an eye on the
                // user's drawing): the extra tones start part-way, to raise on the layer.
                l
            }
        };
        match &o.kind {
            OutKind::Solid(c, blend) => {
                l.content = LayerContent::Fill(Fill::Solid(Color::rgb(c[0], c[1], c[2])).in_mode(doc.mode));
                l.blend = *blend;
            }
            OutKind::Ambient(blend) => l.blend = *blend,
            OutKind::Lighting(c) => {
                if let LayerContent::Adjustment(Adjustment::Lighting(li)) = &mut l.content {
                    li.light = *c;
                    li.glow = *c;
                }
                l.blend = BlendMode::Normal;
            }
            OutKind::Shading => l.blend = BlendMode::Normal,
        }
        if l.mask.is_none() {
            let mut m = LayerMask::hide_all();
            m.surface = m.surface.try_convert(m.surface.format().with_sample(sample))?;
            l.mask = Some(m);
        }
        outs.push(l);
    }
    children.extend(maps);
    children.extend(outs);
    children.extend(own);
    Ok(())
}

/// The amounts every output takes at one pixel.
struct PixelIn<'a> {
    part: u16,
    ink: f32,
    occlusion: f32,
    /// Per light: form, cast, spec.
    lights: &'a [(f32, f32, f32)],
}

/// What an output layer's mask holds, decided once per render instead of per pixel from its role
/// (2026-12-11: matching role names and listing the shading lights at every pixel was most of a
/// light drag's time).
#[derive(Clone, Copy)]
enum Mix {
    Shadow,
    Occlusion,
    Lines,
    Highlight,
    /// The light's index and strength (at most 1).
    Ambient(usize, f32),
    /// The light's index, strength (at most 1) and width.
    Rim(usize, f32, f32),
    /// The light's index and strength.
    Light(usize, f32),
    Nothing,
}

/// The per-render part of [`combine`]: each output's [`Mix`], the lights that make the shadow
/// side, and the lights that make highlights with their strength.
struct Mixer {
    mixes: Vec<Mix>,
    /// Per output: whether it may lie over the line art too, being a layer that leaves black
    /// black (a Shading adjustment, or Multiply, Soft Light and the like). Holding such a shadow
    /// off the lines left their soft edges and hatching half shaded, a light fringe round every
    /// line in shade (user report, 2026-12-11).
    over_lines: Vec<bool>,
    shading: Vec<usize>,
    shining: Vec<(usize, f32)>,
}

impl Mixer {
    fn new(rig: &LightRig, wanted: &[Out]) -> Mixer {
        let mixes = wanted
            .iter()
            .map(|o| {
                let light = o.light.and_then(|i| rig.lights.get(i).map(|l| (i, l)));
                match (o.role.as_str(), light) {
                    ("shadow", _) => Mix::Shadow,
                    ("occlusion", _) => Mix::Occlusion,
                    ("lines", _) => Mix::Lines,
                    ("highlight", _) => Mix::Highlight,
                    (r, Some((i, l))) if r.starts_with("ambient:") => Mix::Ambient(i, l.strength.min(1.0)),
                    (r, Some((i, l))) if r.starts_with("rim:") => Mix::Rim(i, l.strength.min(1.0), l.width),
                    (_, Some((i, l))) => Mix::Light(i, l.strength),
                    _ => Mix::Nothing,
                }
            })
            .collect();
        let over_lines = wanted
            .iter()
            .map(|o| match o.kind {
                OutKind::Shading => true,
                OutKind::Solid(_, b) | OutKind::Ambient(b) => keeps_black(b),
                _ => false,
            })
            .collect();
        let shines = |l: &RigLight| l.on && matches!(l.kind, LightKind::Sun | LightKind::Lamp);
        let shading = rig.lights.iter().enumerate().filter(|(_, l)| shines(l) && l.shades).map(|(i, _)| i).collect();
        let shining = rig.lights.iter().enumerate().filter(|(_, l)| shines(l)).map(|(i, l)| (i, l.strength.min(1.0))).collect();
        Mixer { mixes, over_lines, shading, shining }
    }
}

/// Whether a layer in blend mode `b` leaves black underneath black.
fn keeps_black(b: BlendMode) -> bool {
    matches!(
        b,
        BlendMode::Darken
            | BlendMode::Multiply
            | BlendMode::ColorBurn
            | BlendMode::LinearBurn
            | BlendMode::DarkerColor
            | BlendMode::Overlay
            | BlendMode::SoftLight
            | BlendMode::Hue
            | BlendMode::Saturation
            | BlendMode::Color
    )
}

/// What each output layer's mask holds at a pixel, in `wanted`'s order.
fn combine(rig: &LightRig, style: &Style, mixer: &Mixer, materials: &[lt::Material], px: &PixelIn<'_>, out: &mut [f32], ambient_up: &mut f32) {
    let backdrop = px.part == 0;
    let m = materials.get(usize::from(px.part)).copied().unwrap_or(lt::Material::MATTE);
    let shading = &mixer.shading;
    // How lit by the lights that make the shadow side.
    let mut lit_key: f32 = if shading.is_empty() { 1.0 } else { 0.0 };
    let mut deep: f32 = if shading.is_empty() { 0.0 } else { 1.0 };
    for &i in shading {
        let (form, cast, _) = px.lights[i];
        let lit = if backdrop { cast } else { style.lit(form, cast, m) };
        lit_key = lit_key.max(lit);
        deep = deep.min(style.deep(form, m));
    }
    let shadow = 1.0 - lit_key;
    // The Shadow mask in tones: the main shadow and occlusion in the light up to the grey, the
    // deep shadow and occlusion in the shadow on toward white.
    let occluded = (px.occlusion * rig.creases * 1.5).clamp(0.0, 1.0);
    let (level, toned) = if rig.tones >= 2 {
        let level = rig.shadow_level;
        let first = shadow.max(occluded);
        let second = shadow * (deep * rig.deep).max(occluded);
        (level, level * first + (1.0 - level) * second)
    } else {
        (1.0, shadow)
    };
    let keep_lines = 1.0 - px.ink * (1.0 - rig.light_on_lines);
    let shade_lines = 1.0 - px.ink;
    let light = |i: usize| px.lights.get(i).copied().unwrap_or((0.0, 1.0, 0.0));
    for ((mix, over), v) in mixer.mixes.iter().zip(&mixer.over_lines).zip(out.iter_mut()) {
        let shade_lines = if *over { 1.0 } else { shade_lines };
        *v = if backdrop {
            match mix {
                Mix::Shadow if rig.backdrop_shadows => level * shadow,
                _ => 0.0,
            }
        } else if m.ignore {
            0.0
        } else {
            match *mix {
                Mix::Shadow => toned * shade_lines,
                Mix::Occlusion => occluded * shade_lines,
                Mix::Lines => px.ink * lit_key * rig.light_on_lines,
                Mix::Highlight => {
                    let mut h: f32 = 0.0;
                    for &(i, strength) in &mixer.shining {
                        h = h.max(style.highlight(light(i).2) * strength);
                    }
                    h * keep_lines
                }
                Mix::Ambient(i, strength) => {
                    *ambient_up = light(i).0;
                    (if shading.is_empty() { 1.0 } else { shadow }) * strength * shade_lines
                }
                Mix::Rim(i, strength, width) => style.rim(light(i).0, width) * strength * keep_lines,
                Mix::Light(i, strength) => {
                    let (form, cast, _) = light(i);
                    (style.lit(form, cast, m) * strength).clamp(0.0, 1.0) * keep_lines
                }
                Mix::Nothing => 0.0,
            }
        };
    }
}

/// Makes `group`'s output layers again from its settings and maps: on the work grid of
/// `preview`'s size, the masks at the page's.
pub(crate) fn render(doc: &mut Document, gid: LayerId, preview: bool) -> Result<()> {
    let canvas = doc.bounds();
    let group = doc.layer(gid).ok_or(EngineError::NoLayer(gid))?;
    let rig = group.lighting.as_deref().cloned().ok_or_else(|| bad(SET_ID, "the layer isn't a Lighting group"))?;
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let p = prep(&mut cache, doc, group, &rig);
    let long = if preview { WORK_PREVIEW } else { WORK_FINAL }.min(p.size.0.max(p.size.1));
    let g = grid(p, long);
    let (page_part, page_ink) = (Arc::clone(&p.part), Arc::clone(&p.ink));
    let page_normals = if rig.shapes == MapSource::NanoBanana && rig.detail > 0.0 { p.nb_normals.clone() } else { None };
    let page_occlusion = if rig.occlusion_from == MapSource::NanoBanana { p.nb_occlusion.clone() } else { None };
    drop(cache);
    let grid_part = without_background(&g.part, &rig).unwrap_or_else(|| g.part.clone());
    let (w, h) = (canvas.width() as usize, canvas.height() as usize);
    let k = g.w as f32 / w.max(1) as f32;
    let use_nb_normals = rig.shapes == MapSource::NanoBanana && g.nb_normals.is_some();
    let use_nb_depth = rig.shadow_depth == MapSource::NanoBanana && g.nb_depth.is_some();
    let scene = lt::scene(&lt::SceneInput {
        w: g.w,
        h: g.h,
        depth: &g.depth,
        shadow_depth: if use_nb_depth { g.nb_depth.as_deref() } else { None },
        roundness: g.roundness.as_deref().unwrap_or(&[]),
        normals: if use_nb_normals { g.nb_normals.as_deref() } else { None },
        part: &grid_part,
        depth_strength: rig.depth_strength,
        round_strength: 1.0,
        backdrop: rig.backdrop,
        relief: if use_nb_normals { g.relief.as_deref() } else { None },
        relief_strength: rig.relief,
    });
    let mut materials = vec![lt::Material::MATTE];
    materials.extend(rig.parts.iter().map(|p| algo_material(p.material)));
    // The figure's middle and size (the ring), on the work grid: what the fade is measured from.
    let aim = [(rig.ring[0] - canvas.x0 as f32) * k, (rig.ring[1] - canvas.y0 as f32) * k, 0.0];
    let rad = (rig.ring[2] * k).max(1.0);
    let lights: Vec<Light> = rig
        .lights
        .iter()
        .map(|l| match l.kind {
            // As far from the middle as a new lamp starts.
            LightKind::Sun => Light::Sun {
                dir: direction(l.angle, l.height),
                softness: l.softness,
                shadows: l.shadows,
                fade: lt::Fade { depth: l.depth, near: rad * SUN_NEAR, aim },
            },
            LightKind::Lamp => {
                let pos = [(l.x - canvas.x0 as f32) * k, (l.y - canvas.y0 as f32) * k, l.lamp_height * k];
                let near = ((pos[0] - aim[0]).powi(2) + (pos[1] - aim[1]).powi(2) + pos[2].powi(2)).sqrt().max(1.0);
                Light::Lamp { pos, reach: l.reach * k, softness: l.softness, shadows: l.shadows, spread: l.spread, fade: lt::Fade { depth: l.depth, near, aim } }
            }
            LightKind::Rim => Light::Rim { angle: l.angle.to_radians() },
            LightKind::Ambient => Light::Ambient,
        })
        .collect();
    // Lights that are off still get (cheap) fields, so indexes line up; skip their shadows.
    let lights: Vec<Light> = lights
        .into_iter()
        .zip(&rig.lights)
        .map(|(l, r)| match (l, r.on) {
            (Light::Sun { dir, softness, fade, .. }, false) => Light::Sun { dir, softness, shadows: false, fade },
            (Light::Lamp { pos, reach, softness, spread, fade, .. }, false) => Light::Lamp { pos, reach, softness, shadows: false, spread, fade },
            (l, _) => l,
        })
        .collect();
    let fields = lt::fields(&scene, &lights, &materials, &|| false).ok_or(EngineError::Cancelled)?;
    let style = Style { hard: rig.hard, shadow_size: rig.shadow_size, edge: rig.edge };
    let wanted = outputs(&rig);
    let mut group = doc.layer(gid).ok_or(EngineError::NoLayer(gid))?.clone();
    sync_outputs(doc, &mut group, &wanted)?;
    let fine = page_normals.as_deref().map(|n| Fine { normals: n, lights: &lights, k, detail: rig.detail });
    let masks = page_masks(&rig, &style, &wanted, &materials, &fields, (w, h), &page_part, &page_ink, fine.as_ref(), page_occlusion.as_deref().map(Vec::as_slice))?;
    let sample_linear = doc.depth == SampleType::F32;
    let children = group.children_mut().ok_or_else(|| bad(SET_ID, "the Lighting group has no layers"))?;
    for (o, (mask, up)) in wanted.iter().zip(masks) {
        let Some(l) = children.iter_mut().find(|l| role_of(l.xmp.as_deref()) == Some(o.role.as_str())) else { continue };
        if let Some(m) = l.mask.as_mut() {
            m.surface.write_region_par(canvas, &mask);
        }
        if let (OutKind::Ambient(_), Some(up), Some(li)) = (&o.kind, up, o.light.and_then(|i| rig.lights.get(i))) {
            let enc = |c: [f32; 3]| if sample_linear { c.map(srgb_to_linear) } else { c };
            let (sky, ground) = (enc(li.sky), enc(li.ground));
            let px: Vec<f32> = up.par_iter().flat_map_iter(|u| {
                let t = u.clamp(0.0, 1.0);
                [ground[0] + (sky[0] - ground[0]) * t, ground[1] + (sky[1] - ground[1]) * t, ground[2] + (sky[2] - ground[2]) * t, 1.0]
            }).collect();
            if let Some(s) = l.surface_mut() {
                s.write_region_par(canvas, &px);
            }
        }
    }
    *doc.layer_mut(gid).ok_or(EngineError::NoLayer(gid))? = group;
    Ok(())
}

type Masks = Vec<(Vec<f32>, Option<Vec<f32>>)>;

/// Shading from Nano Banana's surface directions at the page's size, not the work grid's (user
/// request, 2026-12-09: the map's detail was lost in the shading).
struct Fine<'a> {
    /// As drawn, page size.
    normals: &'a [[f32; 3]],
    /// The lights on the work grid, which is `k` of the page.
    lights: &'a [Light],
    k: f32,
    /// How much of the page-size shading replaces the work grid's (0..=1).
    detail: f32,
}

impl Fine<'_> {
    /// Light `i`'s (form, spec) at page pixel (x, y) from the map, given the work grid's cast
    /// shadow there; `None` where the grid's values stand (rim lights).
    fn at(&self, i: usize, x: usize, y: usize, w: usize, cast: f32, m: lt::Material) -> Option<(f32, f32)> {
        let c = self.normals.get(y * w + x)?;
        let n = unit([c[0] * 2.0 - 1.0, -(c[1] * 2.0 - 1.0), (c[2] * 2.0 - 1.0).max(0.05)]);
        let dot = |l: [f32; 3]| n[0] * l[0] + n[1] * l[1] + n[2] * l[2];
        match *self.lights.get(i)? {
            Light::Sun { dir, fade, .. } => {
                let l = unit(dir);
                let fall = fade.at(fade.sun_at(l), [x as f32 * self.k, y as f32 * self.k, 0.0]);
                Some((dot(l) / l[2].max(0.2) * fall, lt::spec(n, l, m) * cast * fall))
            }
            Light::Lamp { pos, reach, spread, fade, .. } => {
                let p = [x as f32 * self.k, y as f32 * self.k, 0.0];
                let d = [pos[0] - p[0], pos[1] - p[1], pos[2] - p[2]];
                let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let fall = lt::reach_window(dist, reach) * fade.at(pos, p);
                let l = lt::lamp_dir(pos, spread, fade.aim, p);
                Some((dot(l) / l[2].max(0.2) * fall, lt::spec(n, l, m) * cast * fall))
            }
            Light::Ambient => Some((0.5 - 0.5 * n[1], 0.0)),
            Light::Rim { .. } => None,
        }
    }
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-9 { [v[0] / l, v[1] / l, v[2] / l] } else { [0.0, 0.0, 1.0] }
}

/// Every output's mask at the page's size (and the ambient lights' up-facing values).
/// `occlusion`: Nano Banana's pass at the page's size (1 open), in place of the worked-out one.
#[allow(clippy::too_many_arguments)]
fn page_masks(
    rig: &LightRig,
    style: &Style,
    wanted: &[Out],
    materials: &[lt::Material],
    f: &Fields,
    (w, h): (usize, usize),
    part: &[u16],
    ink: &[f32],
    fine: Option<&Fine<'_>>,
    occlusion: Option<&[f32]>,
) -> Result<Masks> {
    let n = wanted.len();
    let mixer = Mixer::new(rig, wanted);
    // Parts marked Background count as the backdrop (`without_background`), looked up per pixel
    // rather than copying the page's parts.
    let bg: Vec<bool> = std::iter::once(false).chain(rig.parts.iter().map(|p| p.material == Material::Background)).collect();
    // Each row written straight into the masks, its scratch rows reused per thread (2026-12-11:
    // a light drag built every row's values apart and then copied them on one core, about 190 MB
    // a step on a 3000 x 4000 page).
    let mut planes: Vec<Vec<f32>> = Vec::with_capacity(n);
    for _ in 0..n {
        let mut m = allocation::capacity(w * h, "the lighting masks")?;
        // Filled in parallel: one core zeroing (and first touching) 48 MB a mask was a third of
        // the step.
        m.par_extend(rayon::iter::repeat_n(0.0f32, w * h));
        planes.push(m);
    }
    let wants_up = wanted.iter().any(|o| matches!(o.kind, OutKind::Ambient(_)));
    let mut ups = if wants_up { allocation::capacity(w * h, "the lighting masks")? } else { Vec::new() };
    ups.par_extend(rayon::iter::repeat_n(0.5f32, if wants_up { w * h } else { 0 }));
    let step = w.max(1);
    let mut rows: Vec<Vec<&mut [f32]>> = (0..h).map(|_| Vec::with_capacity(n)).collect();
    for plane in &mut planes {
        for (row, chunk) in rows.iter_mut().zip(plane.chunks_mut(step)) {
            row.push(chunk);
        }
    }
    let mut up_rows: Vec<Option<&mut [f32]>> = (0..h).map(|_| None).collect();
    for (slot, chunk) in up_rows.iter_mut().zip(ups.chunks_mut(step)) {
        *slot = Some(chunk);
    }
    struct Scratch {
        lights: Vec<(Vec<f32>, Vec<f32>, Vec<f32>)>,
        occ: Vec<f32>,
        per: Vec<(f32, f32, f32)>,
        out: Vec<f32>,
    }
    rows.into_par_iter().zip(up_rows.into_par_iter()).enumerate().for_each_init(
        || Scratch { lights: vec![(Vec::new(), Vec::new(), Vec::new()); f.lights.len()], occ: Vec::new(), per: vec![(0.0, 1.0, 0.0); f.lights.len()], out: vec![0.0; n] },
        |sc, (y, (mut dst, mut up_row))| {
            for (lf, (a, b, c)) in f.lights.iter().zip(sc.lights.iter_mut()) {
                lt::enlarged_row(&lf.form, (f.w, f.h), (w, h), y, a);
                lt::enlarged_row(&lf.cast, (f.w, f.h), (w, h), y, b);
                lt::enlarged_row(&lf.spec, (f.w, f.h), (w, h), y, c);
            }
            match occlusion {
                Some(o) if o.len() >= w * h => {
                    sc.occ.clear();
                    sc.occ.extend(o[y * w..y * w + w].iter().map(|v| (1.0 - v).clamp(0.0, 1.0)));
                }
                _ => lt::enlarged_row(&f.occlusion, (f.w, f.h), (w, h), y, &mut sc.occ),
            }
            for x in 0..w {
                let i = y * w + x;
                let pp = part.get(i).copied().unwrap_or(0);
                let pp = if bg.get(usize::from(pp)).copied().unwrap_or(false) { 0 } else { pp };
                for (j, l) in sc.lights.iter().enumerate() {
                    sc.per[j] = (l.0[x], l.1[x], l.2[x]);
                    if let Some(fi) = fine.filter(|_| pp != 0) {
                        let m = materials.get(usize::from(pp)).copied().unwrap_or(lt::Material::MATTE);
                        if let Some((form, spec)) = fi.at(j, x, y, w, l.1[x], m) {
                            let t = fi.detail;
                            sc.per[j].0 += (form - sc.per[j].0) * t;
                            sc.per[j].2 += (spec - sc.per[j].2) * t;
                        }
                    }
                }
                let px = PixelIn { part: pp, ink: ink.get(i).copied().unwrap_or(0.0), occlusion: sc.occ.get(x).copied().unwrap_or(0.0), lights: &sc.per };
                let mut up = 0.5;
                combine(rig, style, &mixer, materials, &px, &mut sc.out, &mut up);
                if let Some(u) = up_row.as_deref_mut().and_then(|r| r.get_mut(x)) {
                    *u = up;
                }
                for (plane, v) in dst.iter_mut().zip(&sc.out) {
                    if let Some(d) = plane.get_mut(x) {
                        *d = *v;
                    }
                }
            }
        },
    );
    // Every ambient output gets the same up-facing values, as before; the last takes them.
    let mut left = wanted.iter().filter(|o| matches!(o.kind, OutKind::Ambient(_))).count();
    let mut ups = Some(ups);
    let masks: Masks = planes
        .into_iter()
        .zip(wanted)
        .map(|(m, o)| {
            let up = if matches!(o.kind, OutKind::Ambient(_)) {
                left -= 1;
                if left == 0 { ups.take() } else { ups.clone() }
            } else {
                None
            };
            (m, up)
        })
        .collect();
    Ok(masks)
}

// ---------------------------------------------------------------------------------------------
// Commands.

fn source(p: &Value, key: &str, cmd: &str) -> Result<Option<MapSource>> {
    match p.get(key).and_then(Value::as_str) {
        None => Ok(None),
        Some("local") => Ok(Some(MapSource::Local)),
        Some("nanoBanana") => Ok(Some(MapSource::NanoBanana)),
        Some(other) => Err(bad(cmd, format!("`{key}` is local or nanoBanana, not {other}"))),
    }
}

fn enabled_new(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.doc.mode != ColorMode::Rgb {
        return Err("Lighting works on RGB images: use Image › Mode › RGB Color first".into());
    }
    Ok(())
}

/// The `lineArt`, `flats` and `background` layer lists in `p` (layer ids), when any is given.
fn layers_param(p: &Value, cmd: &str) -> Result<Option<RigLayers>> {
    let list = |key: &str| -> Result<Option<Vec<u64>>> {
        match p.get(key) {
            None => Ok(None),
            Some(Value::Array(a)) => a.iter().map(|v| v.as_u64().ok_or_else(|| bad(cmd, format!("`{key}` holds layer ids")))).collect::<Result<Vec<_>>>().map(Some),
            Some(_) => Err(bad(cmd, format!("`{key}` is a list of layer ids"))),
        }
    };
    let (l, f, b) = (list("lineArt")?, list("flats")?, list("background")?);
    if l.is_none() && f.is_none() && b.is_none() {
        return Ok(None);
    }
    Ok(Some(RigLayers { line_art: l.unwrap_or_default(), flats: f.unwrap_or_default(), background: b.unwrap_or_default() }))
}

fn new_lighting(s: &mut Session, p: &Value) -> Result<Value> {
    enabled_new(s).map_err(|e| bad(NEW_ID, e))?;
    let shapes = source(p, "shapes", NEW_ID)?.unwrap_or_default();
    let shadows = source(p, "shadows", NEW_ID)?.unwrap_or_default();
    let occlusion = source(p, "occlusion", NEW_ID)?.unwrap_or_default();
    let wants = Wants {
        local_depth: local_depth(p),
        nb_depth: shadows == MapSource::NanoBanana,
        nb_normals: shapes == MapSource::NanoBanana,
        nb_occlusion: occlusion == MapSource::NanoBanana,
    };
    check_sources(wants, NEW_ID)?;
    let pick = layers_param(p, NEW_ID)?.unwrap_or_default();
    let kept = pick.clone();
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    let canvas = doc.bounds();
    if u64::from(canvas.width()) * u64::from(canvas.height()) > MAX_PIXELS {
        return Err(bad(NEW_ID, "the canvas is too large for lighting (at most 67 megapixels)"));
    }
    let plan = Times::of(s).plan(steps(wants, &doc, "lighting.finish"));
    crate::jobs::run(
        s,
        LABEL,
        true,
        move |ctx| {
            ctx.plan(plan);
            ctx.progress(0.0, LABEL);
            let m = measure(&doc, wants, &pick, ctx, NEW_ID)?;
            ctx.begin("lighting.finish", LIGHTING_IT);
            let maps = maps_group(&doc, &m, &m.parts)?;
            let mut rig = LightRig { shapes, shadow_depth: shadows, occlusion_from: occlusion, ring: m.ring, parts: m.parts, layers: kept, ..LightRig::default() };
            // The lamp starts up and to the left of the figure.
            for l in &mut rig.lights {
                l.x = m.ring[0] - m.ring[2] * 0.6;
                l.y = m.ring[1] - m.ring[2] * 0.6;
                l.reach = m.ring[2] * 2.5;
                l.lamp_height = m.ring[2] * 0.4;
            }
            let name = if doc.layers.iter().any(|l| l.name == GROUP) { doc.next_layer_name(GROUP) } else { GROUP.into() };
            let mut g = Layer::group(name, vec![maps]);
            g.lighting = Some(Box::new(rig.sanitized()));
            // Lit here, not where the result is applied: that is the UI thread, and it stood
            // still for 0.7 s on a 3000 px page.
            let g = rendered(&doc, g.id, |work| {
                work.layers.push(g);
                Ok(())
            })?;
            Ok((g, m.billed))
        },
        move |s, (g, billed)| {
            let id = s.edit(LABEL, |doc, active| {
                let id = g.id;
                doc.layers.push(g);
                *active = Some(id);
                Ok(id)
            })?;
            let mut r = json!({"layer": id.0});
            if billed > 0 {
                // The device makes the shell count what Google billed.
                r["device"] = json!(photocraft_ml::Device::Google.name());
                r["pictures"] = json!(billed);
            }
            Ok(r)
        },
    )
}

/// Whether to use the local depth model: when it is installed, unless `localDepth` is false
/// (without it the shapes are only the flats puffed up, and nothing stands in front of anything
/// but by the parts' order).
fn local_depth(p: &Value) -> bool {
    p.get("localDepth").and_then(Value::as_bool).unwrap_or(true) && photocraft_ml::depth::availability().is_ok()
}

fn check_sources(wants: Wants, cmd: &str) -> Result<()> {
    if wants.nb_depth || wants.nb_normals || wants.nb_occlusion {
        photocraft_ml::gemini::availability().map_err(|e| bad(cmd, e.to_string()))?;
    }
    Ok(())
}

fn rig_of(doc: &Document, id: LayerId, cmd: &str) -> Result<LightRig> {
    doc.layer(id).ok_or(EngineError::NoLayer(id))?.lighting.as_deref().cloned().ok_or_else(|| bad(cmd, "the layer isn't a Lighting group"))
}

/// The keys of `p` that are settings (merged over the rig's own).
const NOT_SETTINGS: [&str; 10] = ["layer", "coalesce", "preview", "light", "addLight", "removeLight", "duplicateLight", "part", "lights", "parts"];

/// The rig with `p`'s changes.
fn merged(rig: &LightRig, p: &Value) -> Result<LightRig> {
    let mut v = serde_json::to_value(rig).map_err(|e| bad(SET_ID, e.to_string()))?;
    if let (Some(o), Some(e)) = (v.as_object_mut(), p.as_object()) {
        for (k, x) in e {
            if NOT_SETTINGS.contains(&k.as_str()) {
                continue;
            }
            if !o.contains_key(k) {
                return Err(bad(SET_ID, format!("unknown setting `{k}`")));
            }
            if let (Some(Value::Object(inner)), Value::Object(new)) = (o.get_mut(k), x) {
                for (ik, iv) in new {
                    inner.insert(ik.clone(), iv.clone());
                }
            } else {
                o.insert(k.clone(), x.clone());
            }
        }
        // A whole light list (a preset) replaces the lights.
        if let Some(l) = e.get("lights") {
            o.insert("lights".into(), l.clone());
        }
    }
    let mut r: LightRig = serde_json::from_value(v).map_err(|e| bad(SET_ID, format!("bad settings: {e}")))?;
    if let Some(change) = p.get("light") {
        let id = change.get("id").and_then(Value::as_u64).ok_or_else(|| bad(SET_ID, "`light` needs the light's `id`"))? as u32;
        let i = r.lights.iter().position(|l| l.id == id).ok_or_else(|| bad(SET_ID, format!("no light {id}")))?;
        let mut lv = serde_json::to_value(&r.lights[i]).map_err(|e| bad(SET_ID, e.to_string()))?;
        if let (Some(o), Some(e)) = (lv.as_object_mut(), change.as_object()) {
            for (k, x) in e {
                if !o.contains_key(k) {
                    return Err(bad(SET_ID, format!("unknown light setting `{k}`")));
                }
                o.insert(k.clone(), x.clone());
            }
        }
        r.lights[i] = serde_json::from_value(lv).map_err(|e| bad(SET_ID, format!("bad light settings: {e}")))?;
        r.lights[i].id = id;
    }
    if let Some(kind) = p.get("addLight").and_then(Value::as_str) {
        let kind: LightKind = serde_json::from_value(json!(kind)).map_err(|_| bad(SET_ID, "`addLight` is sun, lamp, rim or ambient"))?;
        if r.lights.len() >= photocraft_doc::lighting::MAX_LIGHTS {
            return Err(bad(SET_ID, "a Lighting group has at most 16 lights"));
        }
        let mut l = RigLight::of(kind, r.next_id());
        let [cx, cy, rad] = r.ring;
        l.x = cx - rad * 0.6;
        l.y = cy - rad * 0.6;
        l.reach = (rad * 2.5).max(1.0);
        l.lamp_height = rad * 0.4;
        let same = r.lights.iter().filter(|x| x.kind == kind).count();
        if same > 0 {
            l.name = format!("{} {}", kind.label(), same + 1);
        }
        r.lights.push(l);
    }
    if let Some(id) = p.get("duplicateLight").and_then(Value::as_u64) {
        let id = id as u32;
        let l = r.lights.iter().find(|l| l.id == id).cloned().ok_or_else(|| bad(SET_ID, format!("no light {id}")))?;
        if r.lights.len() >= photocraft_doc::lighting::MAX_LIGHTS {
            return Err(bad(SET_ID, "a Lighting group has at most 16 lights"));
        }
        let next = r.next_id();
        r.lights.push(RigLight { id: next, name: format!("{} Copy", l.name), ..l });
    }
    if let Some(id) = p.get("removeLight").and_then(Value::as_u64) {
        r.lights.retain(|l| u64::from(l.id) != id);
    }
    if let Some(change) = p.get("part") {
        let i = change.get("index").and_then(Value::as_u64).ok_or_else(|| bad(SET_ID, "`part` needs its `index`"))? as usize;
        let part = r.parts.get_mut(i).ok_or_else(|| bad(SET_ID, format!("no part {i}")))?;
        if let Some(m) = change.get("material") {
            part.material = serde_json::from_value(m.clone()).map_err(|_| bad(SET_ID, "`material` is matte, soft, shiny or ignore"))?;
        }
    }
    Ok(r.sanitized())
}

fn set_lighting(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    let rig = merged(&rig_of(doc, id, SET_ID)?, p)?;
    let preview = p.get("preview").and_then(Value::as_bool).unwrap_or(false);
    // A source with no map yet needs Refresh Maps; until then the other is used.
    s.edit("Lighting", |doc, _| {
        if let Some(l) = doc.layer_mut(id) {
            l.lighting = Some(Box::new(rig));
        }
        render(doc, id, preview)
    })?;
    Ok(json!({"layer": id.0}))
}

/// What the job says while it makes the light's layers from the maps.
const LIGHTING_IT: &str = "Lighting the drawing…";

/// Lighting group `id`, lit, in a copy of `doc` that `change` was made to.
fn rendered(doc: &Document, id: LayerId, change: impl FnOnce(&mut Document) -> Result<()>) -> Result<Layer> {
    let mut work = doc.clone();
    change(&mut work)?;
    render(&mut work, id, false)?;
    work.layer(id).cloned().ok_or(EngineError::NoLayer(id))
}

fn refresh_maps(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    let mut rig = rig_of(&doc, id, MAPS_ID)?;
    if let Some(l) = layers_param(p, MAPS_ID)? {
        rig.layers = l;
    }
    let pick = rig.layers.clone();
    let has = maps_of(doc.layer(id).ok_or(EngineError::NoLayer(id))?).keys().cloned().collect::<Vec<_>>();
    let again = p.get("nanoBanana").and_then(Value::as_bool).unwrap_or(false);
    let nb = |role: &str, src: MapSource| src == MapSource::NanoBanana && (again || !has.iter().any(|h| h == role));
    let wants = Wants {
        local_depth: local_depth(p),
        nb_depth: nb(NB_DEPTH, rig.shadow_depth),
        nb_normals: nb(NB_NORMALS, rig.shapes),
        nb_occlusion: nb(NB_OCCLUSION, rig.occlusion_from),
    };
    check_sources(wants, MAPS_ID)?;
    let plan = Times::of(s).plan(steps(wants, &doc, "lighting.finish"));
    crate::jobs::run(
        s,
        "Refresh Lighting Maps",
        true,
        move |ctx| {
            ctx.plan(plan);
            let m = measure(&doc, wants, &pick, ctx, MAPS_ID)?;
            // Parts keep the materials chosen for them, by name.
            let mut parts = m.parts.clone();
            for p in &mut parts {
                // A chosen background stays background.
                let chosen_back = p.material == Material::Background && !pick.background.is_empty();
                if let Some(old) = rig.parts.iter().find(|o| o.name == p.name).filter(|_| !chosen_back) {
                    p.material = old.material;
                }
            }
            ctx.begin("lighting.finish", LIGHTING_IT);
            let maps = maps_group(&doc, &m, &parts)?;
            let g = rendered(&doc, id, |work| {
                let l = work.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
                put_maps(l, maps);
                if let Some(r) = l.lighting.as_deref_mut() {
                    r.parts = parts;
                    r.layers = pick;
                }
                Ok(())
            })?;
            Ok((g, m.billed))
        },
        move |s, (g, billed)| {
            // The document is as the job saw it (it was locked), so the group is put back whole.
            s.edit("Refresh Lighting Maps", |doc, _| {
                *doc.layer_mut(id).ok_or(EngineError::NoLayer(id))? = g;
                Ok(())
            })?;
            let mut r = json!({"layer": id.0});
            if billed > 0 {
                r["device"] = json!(photocraft_ml::Device::Google.name());
                r["pictures"] = json!(billed);
            }
            Ok(r)
        },
    )
}

fn make_layers(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let keep_maps = p.get("keepMaps").and_then(Value::as_bool).unwrap_or(false);
    rig_of(&s.active().ok_or(EngineError::NoDocument)?.doc, id, MAKE_LAYERS_ID)?;
    s.edit("Make Layers", |doc, _| {
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        l.lighting = None;
        if let Some(ch) = l.children_mut() {
            if !keep_maps {
                ch.retain(|c| role_of(c.xmp.as_deref()) != Some(MAPS));
            }
            for c in ch.iter_mut() {
                if role_of(c.xmp.as_deref()).is_some_and(|r| r != MAPS) {
                    c.xmp = None;
                }
            }
        }
        Ok(())
    })?;
    Ok(json!({"layer": id.0}))
}

/// Aim a light at a point: the light comes from the way the surface there faces, so that spot is
/// lit most (a lamp moves over it).
fn aim(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let light = p.get("light").and_then(Value::as_u64).ok_or_else(|| bad(AIM_ID, "`light` (its id) is required"))? as u32;
    let (x, y) = (
        p.get("x").and_then(Value::as_f64).ok_or_else(|| bad(AIM_ID, "`x` is required"))? as f32,
        p.get("y").and_then(Value::as_f64).ok_or_else(|| bad(AIM_ID, "`y` is required"))? as f32,
    );
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    let rig = rig_of(doc, id, AIM_ID)?;
    let n = normal_at(doc, id, &rig, x, y)?;
    let mut r = rig.clone();
    let l = r.lights.iter_mut().find(|l| l.id == light).ok_or_else(|| bad(AIM_ID, format!("no light {light}")))?;
    let angle = (-n[1]).atan2(n[0]).to_degrees();
    match l.kind {
        LightKind::Sun => {
            l.angle = angle;
            l.height = n[2].clamp(-1.0, 1.0).asin().to_degrees().max(5.0);
        }
        LightKind::Lamp => {
            l.x = x;
            l.y = y;
        }
        LightKind::Rim => l.angle = angle,
        LightKind::Ambient => {}
    }
    let r = r.sanitized();
    s.edit("Aim Light", |doc, _| {
        if let Some(l) = doc.layer_mut(id) {
            l.lighting = Some(Box::new(r));
        }
        render(doc, id, false)
    })?;
    Ok(json!({"layer": id.0}))
}

/// The surface direction at page point (x, y).
fn normal_at(doc: &Document, id: LayerId, rig: &LightRig, x: f32, y: f32) -> Result<[f32; 3]> {
    let canvas = doc.bounds();
    let group = doc.layer(id).ok_or(EngineError::NoLayer(id))?;
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let p = prep(&mut cache, doc, group, rig);
    let g = grid(p, WORK_PREVIEW.min(p.size.0.max(p.size.1)));
    drop(cache);
    let scene = lt::scene(&lt::SceneInput {
        w: g.w,
        h: g.h,
        depth: &g.depth,
        shadow_depth: None,
        roundness: g.roundness.as_deref().unwrap_or(&[]),
        normals: if rig.shapes == MapSource::NanoBanana { g.nb_normals.as_deref() } else { None },
        part: &without_background(&g.part, rig).unwrap_or_else(|| g.part.clone()),
        depth_strength: rig.depth_strength,
        round_strength: 1.0,
        backdrop: rig.backdrop,
        relief: None,
        relief_strength: 0.0,
    });
    let k = g.w as f32 / canvas.width().max(1) as f32;
    let gx = (((x - canvas.x0 as f32) * k) as usize).min(g.w - 1);
    let gy = (((y - canvas.y0 as f32) * k) as usize).min(g.h - 1);
    Ok(scene.n[gy * g.w + gx])
}

fn is_lighting(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    let id = d.active_layer.ok_or("no layer selected")?;
    if d.doc.layer(id).is_some_and(|l| l.lighting.is_some()) { Ok(()) } else { Err("select a Lighting group first".into()) }
}

// ---------------------------------------------------------------------------------------------
// The maps on their own (user request, 2026-12-11): Layer › Generate Depth Map and Generate
// Occlusion Map make the map a Lighting group would, as a visible greyscale layer on top.

#[derive(Clone, Copy, PartialEq, Eq)]
enum MapKind {
    Depth,
    Occlusion,
}

impl MapKind {
    fn id(self) -> &'static str {
        match self {
            MapKind::Depth => DEPTH_MAP_ID,
            MapKind::Occlusion => OCCLUSION_MAP_ID,
        }
    }
    fn name(self) -> &'static str {
        match self {
            MapKind::Depth => "Depth Map",
            MapKind::Occlusion => "Occlusion Map",
        }
    }
    fn role(self) -> &'static str {
        match self {
            MapKind::Depth => "depth",
            MapKind::Occlusion => "occlusion",
        }
    }
    fn label(self) -> &'static str {
        match self {
            MapKind::Depth => "Generate Depth Map",
            MapKind::Occlusion => "Generate Occlusion Map",
        }
    }
}

/// The Ambient Occlusion a new Lighting group would make from `m` (its own render, its default
/// settings, occlusion from `from`): 1 open, 0 shut in, at the page's size. A first try worked
/// the occlusion out on its own and looked unlike the Lighting group's (user, 2026-12-11).
fn lighting_occlusion(doc: &Document, m: Measured, from: MapSource) -> Result<Vec<f32>> {
    let maps = maps_group(doc, &m, &m.parts)?;
    let rig = LightRig { occlusion_from: from, ring: m.ring, parts: m.parts, ..LightRig::default() };
    let mut d = doc.clone();
    let mut g = Layer::group(GROUP, vec![maps]);
    g.lighting = Some(Box::new(rig.sanitized()));
    let id = g.id;
    d.layers.push(g);
    group_occlusion(&mut d, id)
}

/// The Ambient Occlusion of Lighting group `id` in `d` (a copy: it is rendered again), with its
/// own maps and settings, inverted: 1 open. In tones, or with Creases off, the group has no
/// Ambient Occlusion layer of its own: it is made as a separate layer for this, at the default
/// strength when off.
fn group_occlusion(d: &mut Document, id: LayerId) -> Result<Vec<f32>> {
    let canvas = d.bounds();
    let g = d.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
    let rig = g.lighting.as_deref_mut().ok_or_else(|| bad(OCCLUSION_MAP_ID, "the layer isn't a Lighting group"))?;
    rig.tones = 1;
    if rig.creases <= 0.0 {
        rig.creases = LightRig::default().creases;
    }
    render(d, id, false)?;
    let g = d.layer(id).ok_or(EngineError::NoLayer(id))?;
    let ao = g.children().and_then(|c| c.iter().find(|l| role_of(l.xmp.as_deref()) == Some("occlusion"))).and_then(|l| l.mask.as_ref());
    let ao = ao.ok_or_else(|| bad(OCCLUSION_MAP_ID, "the Lighting group made no Ambient Occlusion"))?;
    let mut v = Vec::new();
    ao.surface.read_region_into(canvas, &mut v);
    let ch = ao.surface.channels().max(1);
    Ok(v.chunks_exact(ch).map(|c| 1.0 - c[0].clamp(0.0, 1.0)).collect())
}

fn generate_map(s: &mut Session, p: &Value, kind: MapKind) -> Result<Value> {
    let cmd = kind.id();
    enabled_new(s).map_err(|e| bad(cmd, e))?;
    // From a Lighting group's own maps (user, 2026-12-11: theirs were Nano Banana's, unlike a
    // new map from this computer): the active one, or the one on top.
    if p.get("source").and_then(Value::as_str) == Some("lighting") {
        return map_from_lighting(s, kind);
    }
    // Nano Banana's unless asked otherwise (user, 2026-12-12: the menu items make the Lighting
    // group's own kind of map, Nano Banana's, straight away).
    let from = source(p, "source", cmd)?.unwrap_or(MapSource::NanoBanana);
    let nb = from == MapSource::NanoBanana;
    let local_model = photocraft_ml::depth::availability().is_ok();
    if kind == MapKind::Depth && !nb && !local_model {
        return Err(bad(cmd, "the depth model isn't installed: install it, or make the map with Nano Banana 3"));
    }
    let wants = Wants {
        // The occlusion this computer works out is better with the depth model, and fine without.
        local_depth: !nb && local_model,
        nb_depth: nb && kind == MapKind::Depth,
        nb_normals: false,
        nb_occlusion: nb && kind == MapKind::Occlusion,
    };
    check_sources(wants, cmd)?;
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    let canvas = doc.bounds();
    if u64::from(canvas.width()) * u64::from(canvas.height()) > MAX_PIXELS {
        return Err(bad(cmd, "the canvas is too large for a map (at most 67 megapixels)"));
    }
    let plan = if nb {
        let size = (canvas.width(), canvas.height());
        let request = Step::request(if kind == MapKind::Depth { MAP_DEPTH } else { MAP_OCCLUSION }, photocraft_ml::gemini::Version::V3.name(), size, "");
        vec![Step::local("map.look", "", size), request, Step::local("map.finish", "", size)]
    } else {
        steps(wants, &doc, if kind == MapKind::Depth { "map.finish" } else { "map.shade" })
    };
    let plan = Times::of(s).plan(plan);
    crate::jobs::run(
        s,
        kind.label(),
        true,
        move |ctx| {
            ctx.plan(plan);
            ctx.progress(0.0, kind.label());
            let (grey, billed) = if nb {
                // Only the one map, as New Lighting asks Nano Banana for it and keeps it in its
                // maps (the flats, lines and depth model are not needed for it).
                ctx.begin("map.look", "Looking at the drawing…");
                let rgb = picture(&doc, ctx)?;
                let (w, h) = (canvas.width() as usize, canvas.height() as usize);
                let (map, step, say, what) = match kind {
                    MapKind::Depth => (Map::Depth, MAP_DEPTH, "Nano Banana 3 is sculpting the depth…", "Nano Banana's depth map"),
                    MapKind::Occlusion => (Map::Occlusion, MAP_OCCLUSION, "Nano Banana 3 is shading the occlusion…", "Nano Banana's ambient occlusion"),
                };
                let f = ctx.timed(step, say, |ctl| photocraft_ml::gemini::maps::map(rgb, (w as u32, h as u32), map, ctl)).map_err(ml_failed(cmd, what))?;
                ctx.begin("map.finish", "");
                (placed(&f, (w, h)).into_iter().map(|c| (c[0] + c[1] + c[2]) / 3.0).collect::<Vec<f32>>(), 1)
            } else {
                let m = measure(&doc, wants, &RigLayers::default(), ctx, cmd)?;
                let grey = match kind {
                    MapKind::Depth => {
                        ctx.begin("map.finish", "");
                        m.depth.ok_or_else(|| bad(cmd, "the depth map failed"))?
                    }
                    MapKind::Occlusion => {
                        ctx.begin("map.shade", "Shading the occlusion…");
                        lighting_occlusion(&doc, m, from)?
                    }
                };
                (grey, 0)
            };
            ctx.check()?;
            let linear = doc.depth == SampleType::F32;
            let mut l = map_layer(&doc, kind.name(), &format!("{GENERATED}{}", kind.role()), grey.iter().map(|v| {
                let v = v.clamp(0.0, 1.0);
                [if linear { srgb_to_linear(v) } else { v }; 3]
            }))?;
            l.visible = true;
            Ok((l, billed))
        },
        move |s, (l, billed)| {
            let id = put_map(s, kind, l)?;
            let mut r = json!({"layer": id.0});
            if billed > 0 {
                r["device"] = json!(photocraft_ml::Device::Google.name());
                r["pictures"] = json!(billed);
            }
            Ok(r)
        },
    )
}

/// The Lighting group the maps are taken from: the active layer's (it, or one it is inside),
/// else the one on top.
pub fn lighting_group_for(doc: &Document, active: Option<LayerId>) -> Option<LayerId> {
    fn holds(l: &Layer, id: LayerId) -> bool {
        l.id == id || l.children().is_some_and(|c| c.iter().any(|c| holds(c, id)))
    }
    let groups: Vec<&Layer> = doc.walk().into_iter().map(|(_, _, l)| l).filter(|l| l.lighting.is_some()).collect();
    active.and_then(|a| groups.iter().find(|g| holds(g, a))).or(groups.last()).map(|g| g.id)
}

/// Layer `kind`'s map from a Lighting group's own: the depth its shadows use, or its Ambient
/// Occlusion with its settings. Free: nothing is measured again.
fn map_from_lighting(s: &mut Session, kind: MapKind) -> Result<Value> {
    let cmd = kind.id();
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let gid = lighting_group_for(&d.doc, d.active_layer).ok_or_else(|| bad(cmd, "there is no Lighting group to take the map from"))?;
    let doc = Arc::clone(&d.doc);
    crate::jobs::run(
        s,
        kind.label(),
        true,
        move |ctx| {
            ctx.progress(0.0, kind.label());
            let canvas = doc.bounds();
            let grey = match kind {
                MapKind::Depth => {
                    let g = doc.layer(gid).ok_or(EngineError::NoLayer(gid))?;
                    let rig = g.lighting.as_deref().ok_or_else(|| bad(cmd, "the layer isn't a Lighting group"))?;
                    let maps = maps_of(g);
                    let order = if rig.shadow_depth == MapSource::NanoBanana { [NB_DEPTH, DEPTH] } else { [DEPTH, NB_DEPTH] };
                    let l = order.iter().find_map(|r| maps.get(*r)).ok_or_else(|| bad(cmd, "the Lighting group has no depth map (it was made without the depth model)"))?;
                    read_grey(l, canvas).ok_or_else(|| bad(cmd, "the Lighting group's depth map can't be read"))?
                }
                MapKind::Occlusion => {
                    let mut d = (*doc).clone();
                    group_occlusion(&mut d, gid)?
                }
            };
            ctx.check()?;
            let linear = doc.depth == SampleType::F32;
            let mut l = map_layer(&doc, kind.name(), &format!("{GENERATED}{}", kind.role()), grey.iter().map(|v| {
                let v = v.clamp(0.0, 1.0);
                [if linear { srgb_to_linear(v) } else { v }; 3]
            }))?;
            l.visible = true;
            Ok(l)
        },
        move |s, l| {
            let id = put_map(s, kind, l)?;
            Ok(json!({"layer": id.0}))
        },
    )
}

/// Puts map layer `l` on top, named for `kind`, and makes it the active layer.
fn put_map(s: &mut Session, kind: MapKind, l: Layer) -> Result<LayerId> {
    let name = kind.name();
    s.edit(kind.label(), |doc, active| {
        let mut l = l;
        l.name = if doc.walk().iter().any(|(_, _, o)| o.name == name) { doc.next_layer_name(name) } else { name.into() };
        let id = l.id;
        doc.layers.push(l);
        *active = Some(id);
        Ok(id)
    })
}

fn generate_depth_map(s: &mut Session, p: &Value) -> Result<Value> {
    generate_map(s, p, MapKind::Depth)
}

fn generate_occlusion_map(s: &mut Session, p: &Value) -> Result<Value> {
    generate_map(s, p, MapKind::Occlusion)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: NEW_ID,
            label: "New Lighting…",
            menu: &["Layer"],
            shortcut: None,
            params: r##"{"shapes":"local|nanoBanana"="local","shadows":"local|nanoBanana"="local","occlusion":"local|nanoBanana"="local","localDepth":bool=true,"lineArt":[id]?,"flats":[id]?,"background":[id]?} → {layer, device?, pictures?} — a Lighting group over the drawing: lights shading the flats, with cast shadows, as Shadow, light, rim and highlight layers; its maps made from the depth model and the flats (Nano Banana 3, online and paid, for the shapes' surfaces or the shadows' depth when asked)"##,
            enabled: enabled_new,
            run: new_lighting,
            journal: true,
        },
        CommandSpec {
            id: SET_ID,
            label: "Lighting Settings",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?,"preview":bool?,…settings,"light":{"id":n,…}?,"addLight":"sun|lamp|rim|ambient"?,"duplicateLight":n?,"removeLight":n?,"part":{"index":n,"material":"matte|soft|shiny|ignore"}?} → {layer} — change a Lighting group's settings and make its layers again (preview: quicker, coarser)"##,
            enabled: is_lighting,
            run: set_lighting,
            journal: true,
        },
        CommandSpec {
            id: MAPS_ID,
            label: "Refresh Lighting Maps",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?,"nanoBanana":bool=false,"localDepth":bool=true,"lineArt":[id]?,"flats":[id]?,"background":[id]?} → {layer, device?, pictures?} — measure the drawing again (depth, parts, lines; Nano Banana's maps the settings use when missing, or again with nanoBanana)"##,
            enabled: is_lighting,
            run: refresh_maps,
            journal: true,
        },
        CommandSpec {
            id: MAKE_LAYERS_ID,
            label: "Make Layers",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?,"keepMaps":bool=false} → {layer} — keep a Lighting group's layers as ordinary ones and drop its settings (and its maps, unless kept)"##,
            enabled: is_lighting,
            run: make_layers,
            journal: true,
        },
        CommandSpec {
            id: AIM_ID,
            label: "Aim Light",
            menu: &[],
            shortcut: None,
            params: r##"{"layer":id?,"light":n,"x":px,"y":px} → {layer} — aim a light so the point (x, y) is lit most"##,
            enabled: is_lighting,
            run: aim,
            journal: true,
        },
        CommandSpec {
            id: DEPTH_MAP_ID,
            label: "Generate Depth Map",
            menu: &["Layer"],
            shortcut: None,
            params: r##"{"source":"nanoBanana|local|lighting"="nanoBanana"} → {layer, device?, pictures?} — the drawing's depth (white near, black far), as New Lighting measures it, on a new layer on top (Nano Banana 3: online and paid; lighting: the depth the active or top Lighting group's shadows use)"##,
            enabled: enabled_new,
            run: generate_depth_map,
            journal: true,
        },
        CommandSpec {
            id: OCCLUSION_MAP_ID,
            label: "Generate Occlusion Map",
            menu: &["Layer"],
            shortcut: None,
            params: r##"{"source":"nanoBanana|local|lighting"="nanoBanana"} → {layer, device?, pictures?} — the drawing's ambient occlusion (white open, dark shut in), as a new Lighting group's makes it, on a new layer on top (Nano Banana 3's map as a Lighting group keeps it, online and paid; local: a new Lighting group's Ambient Occlusion; lighting: the active or top Lighting group's own, with its settings)"##,
            enabled: enabled_new,
            run: generate_occlusion_map,
            journal: true,
        },
    ]
}

#[cfg(test)]
mod tests;
