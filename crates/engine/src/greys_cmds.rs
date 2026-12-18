//! Clean Greys' automatic limits (user request, 2026-12-13): what counts as ink and how wide a line
//! can be, read from the page itself. A new layer starts with them, and the Auto button in its
//! settings reads them again. And the mask of its Complete Clean ([`complete_mask`]).

use photocraft_color::SampleType;
use photocraft_color::convert::linear_to_srgb;
use photocraft_compose::adjust::greys;
use photocraft_doc::adjust::{Adjustment, CleanGreys};
use photocraft_doc::{Document, Layer, LayerContent, LayerId, LayerMask};
use photocraft_geom::Rect;
use rayon::prelude::*;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, layer_param, mask_at_depth};
use crate::{EngineError, Result, Session};

pub const AUTO: &str = "layer.cleanGreys.auto";

/// The squares looked at, and how many at most (spread over the page): a quick look, as it runs on
/// the UI thread.
const SIDE: i32 = 256;
const SQUARES: usize = 40;

/// What a page with `doc`'s layers up to `top` needs: `(darkest, line width)`. `top` itself is left
/// out unless `with_top`; `None` looks at the whole composite.
pub(crate) fn suggest(doc: &Document, top: Option<LayerId>, with_top: bool) -> (f32, f32) {
    let mut below = doc.clone();
    if let Some(id) = top {
        // The walk is bottom to top, a group before what is in it.
        let mut at: Option<Vec<usize>> = None;
        for (path, _, l) in doc.walk() {
            if at.is_none() && l.id == id {
                at = Some(path.clone());
                if with_top {
                    continue;
                }
            }
            let hide = at.as_ref().is_some_and(|top| !(with_top && path.starts_with(top)));
            if hide && let Some(l) = below.layer_at_mut(&path) {
                l.visible = false;
            }
        }
    }
    let canvas = doc.bounds();
    let linear = doc.depth == SampleType::F32;
    let squares: Vec<Rect> = (canvas.y0..canvas.y1)
        .step_by(SIDE as usize)
        .flat_map(|y| (canvas.x0..canvas.x1).step_by(SIDE as usize).map(move |x| Rect::new(x, y, x + SIDE, y + SIDE).intersect(&canvas)))
        .collect();
    // An odd step, so a page a multiple of it wide isn't read in columns.
    let step = squares.len().div_ceil(SQUARES).max(1) | 1;
    let hist = squares
        .into_iter()
        .step_by(step)
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|r| {
            let b = photocraft_compose::render(&below, r);
            let rgb: Vec<u8> =
                b.px.iter()
                    .flat_map(|p| {
                        let a = p[3].clamp(0.0, 1.0);
                        [p[0], p[1], p[2]].map(|v| {
                            let v = if linear { linear_to_srgb(v.max(0.0)) } else { v };
                            ((v.clamp(0.0, 1.0) * a + 1.0 - a) * 255.0).round() as u8
                        })
                    })
                    .collect();
            greys::flat_tones(&rgb, r.width() as usize)
        })
        .reduce(
            || [0u32; 256],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
                a
            },
        );
    greys::suggest(&hist, (canvas.width(), canvas.height()))
}

/// A new layer's settings: what `p` doesn't name comes from the page it goes over.
pub(crate) fn for_new(s: &Session, p: &Value, g: &mut CleanGreys) {
    let named = |k: &str| p.get(k).is_some_and(|v| !v.is_null());
    if named("darkest") && named("lineWidth") {
        return;
    }
    let Some(d) = s.active() else { return };
    let (darkest, width) = suggest(&d.doc, d.active_layer, true);
    if !named("darkest") {
        g.darkest = darkest;
    }
    if !named("lineWidth") {
        g.line_width = width;
    }
}

/// Complete Clean comes with a mask of its own, the layer's second one, which says where it happens
/// while the rest of the layer stays as it is (user request, 2026-12-13): made when it is switched
/// on in layer `id`, from the selection (which it drops, as Add Mask does) or white, and taken away
/// with it while nothing is painted on it. `was`: whether it was on before.
pub(crate) fn complete_mask(doc: &mut Document, id: LayerId, was: bool) -> Result<()> {
    let (selection, depth) = (doc.selection.clone(), doc.depth);
    let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
    let LayerContent::Adjustment(Adjustment::CleanGreys(g)) = &l.content else { return Ok(()) };
    match (was, g.complete) {
        (false, true) if l.second_mask.is_none() => {
            // A second mask needs a first one beside it.
            if l.mask.is_none() {
                l.mask = Some(mask_at_depth(LayerMask::reveal_all(), depth)?);
            }
            let from = selection.map(|surface| LayerMask { surface, ..LayerMask::reveal_all() });
            let selected = from.is_some();
            l.second_mask = Some(mask_at_depth(from.unwrap_or_else(LayerMask::reveal_all), depth)?);
            if selected {
                doc.selection = None;
            }
        }
        (true, false) => {
            let blank = |m: &LayerMask| m.surface.default_pixel().first() == Some(&1.0) && m.surface.tiles().next().is_none();
            if l.second_mask.as_ref().is_some_and(blank) {
                l.second_mask = None;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether `l` is a Clean Greys layer with Complete Clean on.
pub(crate) fn is_complete(l: &Layer) -> bool {
    matches!(&l.content, LayerContent::Adjustment(Adjustment::CleanGreys(g)) if g.complete)
}

fn is_greys(doc: &Document, id: LayerId) -> bool {
    matches!(doc.layer(id).map(|l| &l.content), Some(LayerContent::Adjustment(Adjustment::CleanGreys(_))))
}

fn auto(s: &mut Session, p: &Value) -> Result<Value> {
    let id = layer_param(s, p)?;
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    if !is_greys(doc, id) {
        return Err(EngineError::BadParams { cmd: AUTO.into(), msg: "only a Clean Greys adjustment layer has these settings".into() });
    }
    let (darkest, width) = suggest(doc, Some(id), false);
    s.edit("Clean Greys", |doc, _| {
        let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
        if let LayerContent::Adjustment(Adjustment::CleanGreys(g)) = &mut l.content {
            (g.darkest, g.line_width) = (darkest, width);
        }
        Ok(())
    })?;
    Ok(json!({"layer": id.0, "darkest": darkest * 100.0, "lineWidth": width}))
}

fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.active_layer.is_some_and(|id| is_greys(&d.doc, id)) { Ok(()) } else { Err("select a Clean Greys adjustment layer first".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: AUTO,
        label: "Auto Clean Greys",
        menu: &[],
        shortcut: None,
        params: r##"{"layer":id?} → {layer, darkest, lineWidth} — sets a Clean Greys adjustment layer's Darkest Grey and Line Width from what is beneath it"##,
        enabled,
        run: auto,
        journal: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of washed-out black, a grey and white, and a layer above it that isn't beneath.
    fn session(black: &str, grey: &str) -> Session {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 300, "height": 300, "background": "white"})).unwrap();
        for (x, c) in [(0, black), (100, grey)] {
            s.execute("select.rect", json!({"x": x, "y": 0, "width": 100, "height": 300})).unwrap();
            s.execute("edit.fill", json!({"contents": "color", "color": c})).unwrap();
        }
        s.execute("select.deselect", json!({})).unwrap();
        s
    }
    fn get(s: &Session) -> CleanGreys {
        let d = s.active().unwrap();
        match &d.doc.layer(d.active_layer.unwrap()).unwrap().content {
            LayerContent::Adjustment(Adjustment::CleanGreys(g)) => g.clone(),
            other => panic!("{other:?}"),
        }
    }
    fn at(s: &Session, x: usize) -> f32 {
        photocraft_compose::flatten(&s.active().unwrap().doc).px[150 * 300 + x][0]
    }

    #[test]
    fn a_new_layer_fits_its_limits_to_the_page_and_cleans_it() {
        for (black, grey) in [("#000000", "#4d4d4d"), ("#2a2a2a", "#6e6e6e")] {
            let mut s = session(black, grey);
            s.execute("layer.newAdjustmentLayer.cleanGreys", json!({})).unwrap();
            let g = get(&s);
            assert!(at(&s, 50) < 0.25 && at(&s, 150) > 0.98 && at(&s, 250) > 0.98, "{black}: {} {} {g:?}", at(&s, 50), at(&s, 150));
            assert_eq!(s.active().unwrap().doc.layer(s.active().unwrap().active_layer.unwrap()).unwrap().name, "Clean Greys 1");
        }
        // What is asked for stands.
        let mut s = session("#000000", "#4d4d4d");
        s.execute("layer.newAdjustmentLayer.cleanGreys", json!({"darkest": 40, "lineWidth": 22})).unwrap();
        assert_eq!((get(&s).darkest, get(&s).line_width), (0.4, 22.0));
        assert!(at(&s, 150) < 0.35, "darker than the limit is ink");
    }

    #[test]
    fn auto_reads_what_is_beneath_in_one_step_that_undoes() {
        let mut s = session("#2a2a2a", "#6e6e6e");
        s.execute("layer.newAdjustmentLayer.cleanGreys", json!({})).unwrap();
        let fitted = get(&s);
        s.execute("layer.setAdjustment", json!({"darkest": 5, "lineWidth": 50})).unwrap();
        let id = s.active().unwrap().active_layer.unwrap();
        // A layer above it doesn't count.
        s.execute("layer.new.layer", json!({})).unwrap();
        s.execute("edit.fill", json!({"contents": "color", "color": "#ffffff"})).unwrap();
        s.execute(AUTO, json!({"layer": id.0})).unwrap();
        s.execute("layer.select", json!({"layer": id.0})).unwrap();
        assert_eq!(get(&s), fitted);
        assert!(s.execute(AUTO, json!({"layer": 999_999})).is_err());
    }

    /// Complete Clean's own mask: made with it, read as how much it does, gone with it while blank.
    #[test]
    fn complete_clean_brings_its_own_mask() {
        let layer = |s: &Session| {
            let d = s.active().unwrap();
            d.doc.layer(d.active_layer.unwrap()).unwrap().clone()
        };
        let set = |s: &mut Session, on: bool| s.execute("layer.setAdjustment", json!({"complete": on})).unwrap();
        let mut s = session("#000000", "#808080");
        s.execute("layer.newAdjustmentLayer.cleanGreys", json!({})).unwrap();
        assert!(layer(&s).second_mask.is_none());
        let before = s.active().unwrap().doc.clone();
        set(&mut s, true);
        let l = layer(&s);
        assert_eq!(l.second_mask.as_ref().unwrap().surface.default_pixel()[0], 1.0, "white: everywhere");
        assert!(l.amount_mask().is_some() && l.drawn_second_mask().is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(*s.active().unwrap().doc, *before, "one undo step");
        // Blank, it goes when Complete Clean is switched off.
        set(&mut s, true);
        set(&mut s, false);
        assert!(layer(&s).second_mask.is_none());
        // With a selection it happens only there, and the layer itself still covers everything.
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 50, "height": 60})).unwrap();
        set(&mut s, true);
        assert!(s.active().unwrap().doc.selection.is_none());
        let l = layer(&s);
        let m = l.second_mask.as_ref().unwrap();
        assert_eq!((m.value(10, 10), m.value(60, 10)), (1.0, 0.0));
        assert_eq!(l.mask.as_ref().unwrap().value(60, 10), 1.0);
        // Painted, it waits for Complete Clean to come back, and hides nothing meanwhile.
        set(&mut s, false);
        let l = layer(&s);
        assert!(l.second_mask.is_some() && l.amount_mask().is_none() && l.drawn_second_mask().is_none());
        assert!(at(&s, 150) > 0.98, "the grey outside the mask is still cleaned");
        set(&mut s, true);
        assert_eq!(layer(&s).second_mask, l.second_mask);
        // A new layer that starts with it has it too.
        s.execute("layer.newAdjustmentLayer.cleanGreys", json!({"complete": true})).unwrap();
        assert!(layer(&s).mask.is_some() && layer(&s).amount_mask().is_some());
    }
}
