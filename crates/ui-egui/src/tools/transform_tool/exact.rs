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

use photocraft_doc::{Document, LayerId};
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
    /// How long the last document took to make (ms): too slow to follow a drag, the drag shows
    /// the moving colour as before and the document is made again on release.
    took_ms: f64,
}

/// Where the moved values go.
enum Place {
    /// A mask or channel: the params' `"target"`.
    Gray(Value),
    /// The layer's own pixels.
    Pixels,
}

struct Shown {
    revision: u64,
    quad: [[f64; 2]; 4],
    interpolation: String,
    key: u64,
    doc: Arc<Document>,
}

/// Longer than this to make the document and a drag doesn't wait for it.
const DRAG_MS: f64 = 40.0;

impl ExactMask {
    pub(super) fn new(layer: LayerId, target: Value, lifted: Surface, rest: Surface) -> Self {
        Self { layer, place: Place::Gray(target), lifted, rest: Some(rest), shown: None, took_ms: 0.0 }
    }

    /// A pixel layer's box: `lifted` moves, laid over `rest` (`None` when the whole layer moves).
    pub(super) fn pixels(layer: LayerId, lifted: Surface, rest: Option<Surface>) -> Self {
        Self { layer, place: Place::Pixels, lifted, rest, shown: None, took_ms: 0.0 }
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
    let fresh = ex.shown.as_ref().is_some_and(|s| s.revision == st.revision && s.quad == t.quad && s.interpolation == t.interpolation);
    if !fresh {
        if dragging && ex.took_ms > DRAG_MS {
            return None;
        }
        let started = crate::gpu_canvas::now_ms();
        use photocraft_engine::transform_cmds as tc;
        let mut doc = (*st.doc).clone();
        match &ex.place {
            Place::Gray(target) => {
                let placed = tc::place_lifted_gray(ex.rest.as_ref()?, &ex.lifted, t.rect, t.quad, &t.interpolation).ok()?;
                *tc::lone_target_mut(&mut doc, Some(ex.layer), &json!({ "target": target })).ok()?? = placed;
            }
            Place::Pixels => {
                let placed = tc::place_lifted(ex.rest.as_ref(), &ex.lifted, t.rect, t.quad, &t.interpolation).ok()?;
                *doc.layer_mut(ex.layer)?.surface_mut()? = placed;
            }
        }
        ex.took_ms = crate::gpu_canvas::now_ms() - started;
        let key = key(pv.session, st.revision, t.quad, &t.interpolation);
        ex.shown = Some(Shown { revision: st.revision, quad: t.quad, interpolation: t.interpolation.clone(), key, doc: Arc::new(doc) });
    }
    ex.shown.as_ref().map(|s| (s.doc.clone(), s.key))
}

/// Whether the canvas shows the document made for the box as it is now ([`display_doc`]): then
/// the moving pixels and the layers over them aren't drawn again.
pub(super) fn showing(app: &PhotocraftApp) -> bool {
    let (Some(t), Some(pv), Some(st)) = (&app.ui.transform, &app.transform_preview, app.session.active()) else { return false };
    t.warp.is_none()
        && pv.committing.is_none()
        && pv.exact.as_ref().and_then(|ex| ex.shown.as_ref()).is_some_and(|s| s.revision == st.revision && s.quad == t.quad && s.interpolation == t.interpolation)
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
