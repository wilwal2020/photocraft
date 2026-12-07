//! Line Thinning layers (Layer › New Fill Layer › Line Thinning): Line Weight's opposite. A Solid
//! Color fill clipped to a line art layer, right above it, whose mask is how much of the line
//! art's ink `photocraft-algo`'s `line_thin` takes away: thick lines thinner, thin ones less or
//! not at all, free ends tapered. The compositor erases that much of the line art where the fill
//! would paint (`photocraft-compose`), so the line art's own pixels stay as drawn. The mask is
//! made again whenever the line art or the settings change, with the Line Weight layers (which
//! then work from the thinned line art: [`thin_ink`]), by `line_weight_cmds::refresh`. There is
//! no Unlink: without its settings the fill would only paint the line art's colour over it.

use photocraft_algo::line_weight::{self as lw, LineThinOptions};
use photocraft_doc::{Document, Fill, Layer, LayerContent, LayerId, LayerMask, LineThin};
use photocraft_geom::Rect;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, layer_param};
use crate::layer_place::{Place, insert_new};
use crate::line_weight_cmds::{area, bad, mask_change, raw_ink};
use crate::{EngineError, Result, Session};

pub const NEW_ID: &str = "layer.new.lineThinning";
pub const SET_ID: &str = "layer.lineThinning.set";

/// The algorithm's options for a layer's settings.
pub fn options(s: &LineThin) -> LineThinOptions {
    LineThinOptions {
        amount: s.amount,
        most: s.most,
        min_width: s.min_width,
        full_width: s.full_width,
        curve: s.curve,
        end_taper: s.end_taper,
        end_thin: s.end_thin,
        keep_joins: s.keep_joins,
        join_reach: s.join_reach,
        smoothing: s.smoothing,
        skip_hatching: s.skip_hatching,
        hatching_sensitivity: s.hatching_sensitivity,
        skip_cross_hatching: s.skip_cross_hatching,
        skip_tone: s.skip_tone,
        skip_solid: s.skip_solid,
        solid_width: s.solid_width,
    }
}

/// Each setting's range; a value outside it is refused.
fn check(s: &LineThin, cmd: &str) -> Result<()> {
    let ranges = [
        ("amount", s.amount, 0.0, 64.0),
        ("most", s.most, 0.0, 1.0),
        ("minWidth", s.min_width, 0.0, 50.0),
        ("fullWidth", s.full_width, 0.5, 200.0),
        ("curve", s.curve, -1.0, 1.0),
        ("endTaper", s.end_taper, 0.0, 150.0),
        ("endThin", s.end_thin, 0.0, 1.0),
        ("keepJoins", s.keep_joins, 0.0, 1.0),
        ("joinReach", s.join_reach, 1.0, 500.0),
        ("smoothing", s.smoothing, 0.0, 1.0),
        ("hatchingSensitivity", s.hatching_sensitivity, 0.0, 1.0),
        ("solidWidth", s.solid_width, 2.0, 200.0),
    ];
    for (key, v, lo, hi) in ranges {
        if !v.is_finite() || v < lo || v > hi {
            return Err(bad(cmd, format!("`{key}` must be a number from {lo} to {hi}")));
        }
    }
    Ok(())
}

/// `base` with the settings named in `p` laid over it (camelCase keys, as the file keeps them).
fn merged(base: &LineThin, p: &Value, cmd: &str) -> Result<LineThin> {
    let mut v = serde_json::to_value(base).map_err(|e| EngineError::Other(e.to_string()))?;
    let (Some(obj), Some(p)) = (v.as_object_mut(), p.as_object()) else { return Ok(base.clone()) };
    for (k, val) in p {
        if matches!(k.as_str(), "layer" | "coalesce" | "color" | "source") {
            continue;
        }
        if !obj.contains_key(k) {
            return Err(bad(cmd, format!("unknown setting `{k}`")));
        }
        obj.insert(k.clone(), val.clone());
    }
    let mut s: LineThin = serde_json::from_value(v).map_err(|e| bad(cmd, e.to_string()))?;
    s.source = base.source;
    check(&s, cmd)?;
    Ok(s)
}

/// How much of the line art's ink goes over `inner` (0..=1 a pixel), worked out from the line art
/// over `read` (which holds it), eased off where `amount` (the layer's second mask) is less than
/// white; `None` when the area is too large or the line art can't be read.
pub(crate) fn removal(doc: &Document, src: &Layer, s: &LineThin, amount: Option<&LayerMask>, inner: Rect, read: Rect) -> Option<Vec<f32>> {
    if area(read) > crate::line_weight_cmds::MAX_PIXELS || inner.is_empty() || !read.contains_rect(&inner) {
        return None;
    }
    let alpha = raw_ink(doc, src, read)?;
    let (w, h) = (read.width() as usize, read.height() as usize);
    let amount = amount.filter(|m| m.enabled).map(|m| {
        let mut v = Vec::new();
        m.values_into(read, &mut v);
        v
    });
    let cut = lw::line_thin(&alpha, w, h, &options(s), amount.as_deref())?;
    let mut out = Vec::with_capacity(inner.width() as usize * inner.height() as usize);
    for y in inner.y0..inner.y1 {
        let row = (y - read.y0) as usize * w;
        for x in inner.x0..inner.x1 {
            out.push(f32::from(cut.get(row + (x - read.x0) as usize).copied().unwrap_or(0)) / 255.0);
        }
    }
    Some(out)
}

/// The Line Thinning layers that erase from `source`: shown, clipped (to it: they are made right
/// above it) and with a mask.
fn thinning_of(doc: &Document, source: LayerId) -> Vec<&Layer> {
    doc.walk()
        .into_iter()
        .map(|(_, _, l)| l)
        .filter(|l| l.line_thin.as_ref().is_some_and(|s| s.source == source) && l.visible && l.clipped && l.mask.is_some())
        .collect()
}

/// `ink` (row-major over `r`, 0..=255) less what the Line Thinning layers on `source` take away,
/// as the compositor takes it (each mask times its opacity).
pub(crate) fn thin_ink(doc: &Document, source: LayerId, r: Rect, ink: &mut [u8]) {
    let mut v = Vec::new();
    for l in thinning_of(doc, source) {
        let Some(m) = l.mask.as_ref().filter(|m| m.enabled) else { continue };
        m.values_into(r, &mut v);
        let k = l.opacity.clamp(0.0, 1.0);
        for (p, cut) in ink.iter_mut().zip(&v) {
            *p = (f32::from(*p) * (1.0 - (cut * k).clamp(0.0, 1.0))).round() as u8;
        }
    }
}

/// Where what the Line Thinning layers take from `source` changed between `before` and `after`.
pub(crate) fn thin_change(before: &Document, after: &Document, source: LayerId, page: Rect) -> Rect {
    let (a, b) = (thinning_of(before, source), thinning_of(after, source));
    if a.len() != b.len() {
        return page;
    }
    a.iter().zip(&b).fold(Rect::EMPTY, |r, (x, y)| {
        if x.id != y.id || x.opacity != y.opacity {
            return page;
        }
        r.union(&mask_change(x.mask.as_ref(), y.mask.as_ref(), page))
    })
}

fn line_thin_of<'a>(doc: &'a Document, id: LayerId, cmd: &str) -> Result<&'a LineThin> {
    doc.layer(id).ok_or(EngineError::NoLayer(id))?.line_thin.as_deref().ok_or_else(|| bad(cmd, "not a Line Thinning layer"))
}

/// The line art's colour: a fill's own, else black. Photoshop, which knows nothing of the
/// thinning, draws the fill in it over the lines, so they look as drawn there.
fn ink_color(src: &Layer, doc: &Document) -> photocraft_color::Color {
    match &src.content {
        LayerContent::Fill(Fill::Solid(c)) => *c,
        _ => photocraft_color::Color::BLACK.in_mode(doc.mode),
    }
}

/// Why `src` can't be thinned, if it can't.
fn refuse(src: &Layer) -> Option<&'static str> {
    if src.children().is_some() {
        Some("the line art must be a layer, not a group")
    } else if src.is_line_work() {
        Some("the line art can't be a Line Weight or Line Thinning layer")
    } else if src.clipped {
        Some("the line art can't be clipped to another layer: the thinning would erase that layer too")
    } else {
        None
    }
}

fn new_line_thin(s: &mut Session, p: &Value) -> Result<Value> {
    let source = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let src = d.doc.layer(source).ok_or(EngineError::NoLayer(source))?;
    if let Some(why) = refuse(src) {
        return Err(bad(NEW_ID, why));
    }
    let settings = merged(&LineThin { source, ..LineThin::default() }, p, NEW_ID)?;
    let color = ink_color(src, &d.doc);
    let id = s.edit("New Line Thinning Layer", |doc, active| {
        let mut l = Layer::new("Line Thinning", LayerContent::Fill(Fill::Solid(color)));
        l.mask = Some(LayerMask::hide_all());
        l.clipped = true;
        l.line_thin = Some(Box::new(settings));
        let id = insert_new(doc, Some(source), l, Place::Above);
        // Right above the line art it clips to it.
        if let Some(l) = doc.layer_mut(id) {
            l.clipped = true;
        }
        *active = Some(id);
        Ok(id)
    })?;
    Ok(json!({ "layer": id.0 }))
}

fn set_line_thin(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let now = line_thin_of(&d.doc, id, SET_ID)?;
    let next = merged(now, p, SET_ID)?;
    if &next != now {
        s.edit("Line Thinning", |doc, _| {
            doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?.line_thin = Some(Box::new(next.clone()));
            Ok(())
        })?;
    }
    Ok(json!({ "lineThinning": serde_json::to_value(&next).map_err(|e| EngineError::Other(e.to_string()))? }))
}

fn can_thin(s: &Session) -> std::result::Result<(), String> {
    crate::line_weight_cmds::has_line_art(s)?;
    let l = crate::active_layer_of(s)?;
    refuse(l).map_or(Ok(()), |why| Err(why.into()))
}

fn is_line_thin(s: &Session) -> std::result::Result<(), String> {
    if crate::active_layer_of(s)?.line_thin.is_some() { Ok(()) } else { Err("select a Line Thinning layer".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: NEW_ID,
            label: "Line Thinning…",
            menu: &["Layer", "New Fill Layer"],
            shortcut: None,
            params: PARAMS_NEW,
            enabled: can_thin,
            run: new_line_thin,
            journal: true,
        },
        CommandSpec {
            id: SET_ID,
            label: "Line Thinning Settings",
            menu: &[],
            shortcut: None,
            params: PARAMS_SET,
            enabled: is_line_thin,
            run: set_line_thin,
            journal: true,
        },
    ]
}

const PARAMS_NEW: &str = r#"{"layer":id?=active (the line art: a pixel layer, or a fill layer whose mask holds it; not clipped), …settings} → {"layer":id} (a Solid Color fill clipped right above the line art whose mask is the ink taken away; the compositor erases it from the line art, and Line Weight layers on it work from what is left. Settings: see layer.lineThinning.set)"#;
const PARAMS_SET: &str = r#"{"layer":id?=active (a Line Thinning layer),"amount":0..64=2 (px of width at most),"most":0..1=0.6 (of a line's width at most),"minWidth":0..50=1.5 (px: thinner lines are left alone),"fullWidth":0.5..200=8 (px: wider lines get all of amount),"curve":-1..1=0 (above 0 mostly the thickest lines),"endTaper":0..150=16 (px free ends taper over),"endThin":0..1=0.8 (1: to a point),"keepJoins":0..1=0.5,"joinReach":1..500=12 (px),"smoothing":0..1=0.5,"skipHatching":bool=false,"hatchingSensitivity":0..1=0.5,"skipCrossHatching":bool=false,"skipTone":bool=true,"skipSolid":bool=true,"solidWidth":2..200=18 (px) (only those given change; pass "coalesce" to make a slider drag one step)} → {"lineThinning":{…all settings}}"#;

#[cfg(test)]
mod tests;
