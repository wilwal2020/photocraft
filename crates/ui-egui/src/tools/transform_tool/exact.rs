//! A Solid Color layer's own mask under an open box: the canvas shows the document itself with
//! the mask where the box puts it, so everything looks as it will once the box is committed.
//!
//! The moving part used to be drawn as a flat colour over the document, with the plain layers
//! above it drawn again over that. Layers in other blend modes, adjustments and layers clipped to
//! the Solid Color layer can't be drawn that way, so the colour covered them as if they were
//! hidden (user report: "everything should just look the same except for the transforming").
//!
//! A pixel layer that blends with what is under it (a blend mode, or a group holding it in one), or
//! with blending or adjustment layers over it, has the same problem: the moving pixels were drawn
//! over the document in Normal (user report: "when free transforming a layer with a blend mode, it
//! will revert back to normal"). Its box shows the document the same way.

use std::sync::Arc;

use photocraft_doc::{DocId, Document, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::PhotocraftApp;

/// What the box moves, split at the start, and the document last made from it.
pub(super) struct ExactMask {
    layer: LayerId,
    place: Place,
    /// The values the box moves (grey + alpha for a mask, the layer's pixels otherwise).
    lifted: Surface,
    /// The mask or layer without them (`None`: the whole layer moves).
    rest: Option<Surface>,
    shown: Option<Shown>,
    /// How long the last document at the box's interpolation took to make (ms): too slow to
    /// follow a drag, the drag makes it with [`DRAG_INTERPOLATION`] instead.
    pub(super) took_ms: f64,
    /// The same at [`DRAG_INTERPOLATION`]: too slow for that too, the drag shows the moving colour
    /// as before, and the document is made again on release.
    drag_ms: f64,
    /// The last documents' keys and where each differs from the document ([`damage`]).
    areas: Vec<(u64, Rect)>,
}

/// Where the moved values go.
enum Place {
    /// A mask or channel: the params' `"target"`.
    Gray(Value),
    /// The layer's own pixels.
    Pixels,
    /// A fill layer's linked mask, moving what it hides (`transform_cmds::hidden_mask_moved`).
    LayerMask,
    /// A Solid Color layer moved whole: only its linked mask moves, all of it
    /// (`transform_cmds::solid_fill_mask_to_move`); `lifted` is that mask.
    FillMask,
}

struct Shown {
    revision: u64,
    quad: [[f64; 2]; 4],
    interpolation: String,
    /// Made at [`DRAG_INTERPOLATION`] during a drag: made again at the box's on release.
    for_drag: bool,
    key: u64,
    doc: Arc<Document>,
}

/// Longer than this to make the document at the box's interpolation and a drag makes it at
/// [`DRAG_INTERPOLATION`]; longer than four times this at that too, and a drag doesn't wait for it.
const DRAG_MS: f64 = 20.0;

/// What a drag that the box's interpolation is too slow for makes the document with (user report:
/// a Solid Color layer's mask took 35 ms a step at Bicubic on a 2417 x 3000 page, so the drag
/// showed the fill's colour over the page with the line art gone; Bilinear takes half as long).
/// Release makes it again at the box's interpolation, as the commit makes it.
const DRAG_INTERPOLATION: &str = "bilinear";

/// How many recent documents' areas are kept for [`damage`].
const AREAS: usize = 8;

/// What a box moving from `rect` to `quad` changes: both, with room for the interpolation.
fn changed_area(rect: [f64; 4], quad: [[f64; 2]; 4]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (rect[0], rect[1], rect[2], rect[3]);
    for [x, y] in quad {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let c = |v: f64| v.clamp(-1e8, 1e8) as i32;
    Rect::new(c(x0.floor()) - 3, c(y0.floor()) - 3, c(x1.ceil()) + 3, c(y1.ceil()) + 3)
}

impl ExactMask {
    pub(super) fn new(layer: LayerId, target: Value, lifted: Surface, rest: Surface) -> Self {
        Self { layer, place: Place::Gray(target), lifted, rest: Some(rest), shown: None, took_ms: 0.0, drag_ms: 0.0, areas: Vec::new() }
    }

    /// A fill layer's box moving what its linked mask hides: `lifted` (the mask in the box) moves,
    /// laid over `rest` (the mask white there).
    pub(super) fn layer_mask(layer: LayerId, lifted: Surface, rest: Surface) -> Self {
        Self { layer, place: Place::LayerMask, lifted, rest: Some(rest), shown: None, took_ms: 0.0, drag_ms: 0.0, areas: Vec::new() }
    }

    /// A Solid Color layer's box moving the layer whole: `mask` (its linked mask, bounded to the
    /// canvas as the commit bounds it) moves, as the commit moves it.
    pub(super) fn fill_mask(layer: LayerId, mask: Surface) -> Self {
        Self { layer, place: Place::FillMask, lifted: mask, rest: None, shown: None, took_ms: 0.0, drag_ms: 0.0, areas: Vec::new() }
    }

    /// A pixel layer's box: `lifted` moves, laid over `rest` (`None` when the whole layer moves).
    pub(super) fn pixels(layer: LayerId, lifted: Surface, rest: Option<Surface>) -> Self {
        Self { layer, place: Place::Pixels, lifted, rest, shown: None, took_ms: 0.0, drag_ms: 0.0, areas: Vec::new() }
    }
}

/// The document to show for the active document `idx` while a box moves a Solid Color layer's
/// mask or a blending layer, and its cache key; `None` when the canvas shows the box's preview instead.
pub(crate) fn display_doc(app: &mut PhotocraftApp, idx: usize) -> Option<(Arc<Document>, u64)> {
    if app.session.active_index() != Some(idx) {
        return None;
    }
    let st = app.session.active()?;
    let t = app.ui.transform.as_ref()?;
    let pv = app.transform_preview.as_mut()?;
    if t.warp.is_some() || pv.committing.is_some() || pv.doc.id != st.doc.id {
        return None;
    }
    let dragging = pv.gesture.is_some();
    let ex = pv.exact.as_mut()?;
    let fresh = ex.shown.as_ref().is_some_and(|s| s.revision == st.revision && s.quad == t.quad && (s.interpolation == t.interpolation || (s.for_drag && dragging)));
    if !fresh {
        let for_drag = for_drag(ex, &t.interpolation, dragging);
        if falls_back(ex, &t.interpolation, dragging) {
            return None;
        }
        let interpolation = if for_drag { DRAG_INTERPOLATION } else { t.interpolation.as_str() };
        let started = crate::gpu_canvas::now_ms();
        use photocraft_engine::transform_cmds as tc;
        let mut doc = (*st.doc).clone();
        match &ex.place {
            Place::Gray(target) => {
                let placed = tc::place_lifted_gray(ex.rest.as_ref()?, &ex.lifted, t.rect, t.quad, interpolation).ok()?;
                *tc::lone_target_mut(&mut doc, Some(ex.layer), &json!({ "target": target })).ok()?? = placed;
            }
            Place::Pixels => {
                let placed = tc::place_lifted(ex.rest.as_ref(), &ex.lifted, t.rect, t.quad, interpolation).ok()?;
                *doc.layer_mut(ex.layer)?.surface_mut()? = placed;
            }
            Place::LayerMask => {
                let placed = tc::place_lifted_gray(ex.rest.as_ref()?, &ex.lifted, t.rect, t.quad, interpolation).ok()?;
                doc.layer_mut(ex.layer)?.mask.as_mut()?.surface = placed;
            }
            Place::FillMask => {
                let placed = tc::warp_mask(&ex.lifted, t.rect, t.quad, interpolation).ok()?;
                doc.layer_mut(ex.layer)?.mask.as_mut()?.surface = placed;
            }
        }
        let took = crate::gpu_canvas::now_ms() - started;
        if for_drag {
            ex.drag_ms = took;
        } else {
            ex.took_ms = took;
        }
        app.perf.span("transform preview", took);
        let key = key(pv.session, st.revision, t.quad, interpolation);
        let area = changed_area(t.rect, t.quad);
        if ex.areas.len() >= AREAS {
            ex.areas.remove(0);
        }
        ex.areas.push((key, area));
        if let Some(o) = app.transform_area.as_mut().filter(|o| o.doc == st.doc.id) {
            o.exact = Some((key, area));
        }
        ex.shown = Some(Shown { revision: st.revision, quad: t.quad, interpolation: interpolation.to_string(), for_drag, key, doc: Arc::new(doc) });
    }
    ex.shown.as_ref().map(|s| (s.doc.clone(), s.key))
}

/// Whether a drag makes the box's document at [`DRAG_INTERPOLATION`].
fn for_drag(ex: &ExactMask, interpolation: &str, dragging: bool) -> bool {
    dragging && ex.took_ms > DRAG_MS && interpolation != DRAG_INTERPOLATION
}

/// Whether a drag is too slow to make the box's document and shows the moving pixels instead.
fn falls_back(ex: &ExactMask, interpolation: &str, dragging: bool) -> bool {
    dragging && (if for_drag(ex, interpolation, dragging) { ex.drag_ms } else { ex.took_ms }) > DRAG_MS * 4.0
}

/// Whether the canvas shows documents made for the box ([`display_doc`]), so the moving pixels
/// and the layers over them aren't drawn again: also when the box has moved since the last one
/// was made. The canvas is painted before a frame's pointer input moves the box, so mid-drag the
/// last document is always a step behind it, and a check for the box as it is now drew the moving
/// colour over the page on every frame of a drag or scale (user report, again: "the whole mask
/// becomes active … everything just turns that color").
pub(crate) fn in_use(app: &PhotocraftApp) -> bool {
    let (Some(t), Some(pv), Some(st)) = (&app.ui.transform, &app.transform_preview, app.session.active()) else { return false };
    if t.warp.is_some() || pv.committing.is_some() || pv.doc.id != st.doc.id {
        return false;
    }
    pv.exact.as_ref().is_some_and(|ex| ex.shown.is_some() && !falls_back(ex, &t.interpolation, pv.gesture.is_some()))
}

/// Whether the canvas shows the document made for the box as it is now ([`display_doc`]).
#[cfg(test)]
pub(super) fn showing(app: &PhotocraftApp) -> bool {
    let (Some(t), Some(pv), Some(st)) = (&app.ui.transform, &app.transform_preview, app.session.active()) else { return false };
    t.warp.is_none()
        && pv.committing.is_none()
        && pv
            .exact
            .as_ref()
            .and_then(|ex| ex.shown.as_ref())
            .is_some_and(|s| s.revision == st.revision && s.quad == t.quad && (s.interpolation == t.interpolation || (s.for_drag && pv.gesture.is_some())))
}

/// What changed on the canvas between two documents a box shows, `seen` and `now` (revision,
/// key), when one of them is a document [`display_doc`] made: where the box was and is, not the
/// whole document (user report: dragging a Solid Color layer's mask redrew the whole page at every
/// step). `None` when neither is, or for a pair it can't tell.
pub(super) fn damage(app: &PhotocraftApp, doc: DocId, seen: (u64, u64), now: (u64, u64), last_damage: Option<Rect>) -> Option<Rect> {
    let o = app.transform_area.filter(|o| o.doc == doc);
    let ring = app.transform_preview.as_ref().filter(|pv| pv.doc.id == doc).and_then(|pv| pv.exact.as_ref()).map(|ex| ex.areas.as_slice()).unwrap_or(&[]);
    let area = |key: u64| {
        ring.iter().rev().find(|(k, _)| *k == key).map(|(_, a)| *a).or_else(|| o.and_then(|o| o.exact).filter(|(k, _)| *k == key).map(|(_, a)| a))
    };
    let union = |a: Rect, b: Rect| if a.is_empty() { b } else if b.is_empty() { a } else { a.union(&b) };
    match (area(seen.1), area(now.1)) {
        (Some(a), Some(b)) if seen.0 == now.0 => Some(union(a, b)),
        // Opening: from the document, or from the box's own preview (a drag it couldn't follow).
        (None, Some(b)) if seen.0 == now.0 && seen.1 == 0 => Some(b),
        (None, Some(b)) if seen.0 == now.0 && o.is_some_and(|o| o.key == seen.1 && o.revision == seen.0) => Some(union(o?.area, b)),
        // Canceled, or committed (one revision on: also what the commit changed).
        (Some(a), None) if now.1 == 0 && seen.0 == now.0 => Some(a),
        (Some(a), None) if now.1 == 0 && now.0 == seen.0 + 1 => Some(union(a, last_damage?)),
        (Some(a), None) if seen.0 == now.0 && o.is_some_and(|o| o.key == now.1 && o.revision == now.0) => Some(union(o?.area, a)),
        _ => None,
    }
}

/// A cache key of its own for each box position (bit 62 set: not a revision, nor the box's
/// [`super::preview_key`], nor a Layer Style preview's).
fn key(session: u64, revision: u64, quad: [[f64; 2]; 4], interpolation: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (session, revision, interpolation).hash(&mut h);
    for c in quad.as_flattened() {
        c.to_bits().hash(&mut h);
    }
    (h.finish() >> 2) | 1 << 62
}
