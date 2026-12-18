//! The Blur layer's Depth Map (user request): a local model (`photocraft_ml::depth`) guesses how
//! far away each part of what is beneath the layer is, and the guess becomes the second mask, which
//! sets the blur's strength. The nearest is black and stays sharp, the farthest is white and blurs
//! fully; Focal Distance moves the focus.

use std::sync::Arc;

use photocraft_color::SampleType;
use photocraft_color::convert::linear_to_srgb;
use photocraft_doc::adjust::Adjustment;
use photocraft_doc::{Document, LayerContent, LayerId, LayerMask};
use photocraft_geom::Rect;
use photocraft_ml::MlError;
use photocraft_ml::depth::Depth;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, layer_param};
use crate::timings::{Step, Times};
use crate::{EngineError, Result, Session, allocation};

pub const DEPTH_MAP: &str = "layer.blur.depthMap";

const LABEL: &str = "Depth Map";
/// Largest canvas, in pixels.
const MAX_PIXELS: u64 = 200_000_000;
/// Rows composited at a time.
const BAND: i32 = 512;

type Estimate = fn(&[u8], (usize, usize), &dyn Fn() -> bool) -> std::result::Result<Depth, MlError>;

/// Whether the depth model and its runtime are installed, else what is missing. Looks on the disk.
pub fn available() -> std::result::Result<(), String> {
    photocraft_ml::depth::availability().map_err(|e| e.to_string())
}

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: DEPTH_MAP.into(), msg: msg.into() }
}

fn is_blur(doc: &Document, id: LayerId) -> bool {
    matches!(doc.layer(id).map(|l| &l.content), Some(LayerContent::Adjustment(Adjustment::Blur(_))))
}

/// What is beneath layer `id` over white, as interleaved 8-bit RGB.
fn beneath(doc: &Document, id: LayerId, ctx: &crate::jobs::JobCtx) -> Result<Vec<u8>> {
    let mut below = doc.clone();
    // The walk is bottom to top, a group before what is in it.
    for (path, _, _) in doc.walk().into_iter().skip_while(|(_, _, l)| l.id != id) {
        if let Some(l) = below.layer_at_mut(&path) {
            l.visible = false;
        }
    }
    let canvas = doc.bounds();
    let linear = doc.depth == SampleType::F32;
    let mut rgb = allocation::capacity(3 * canvas.width() as usize * canvas.height() as usize, "the depth map")?;
    for y in (canvas.y0..canvas.y1).step_by(BAND as usize) {
        ctx.check()?;
        let band = photocraft_compose::render(&below, Rect::new(canvas.x0, y, canvas.x1, (y + BAND).min(canvas.y1)));
        for px in &band.px {
            let a = px[3].clamp(0.0, 1.0);
            rgb.extend([0, 1, 2].map(|c| {
                let v = if linear { linear_to_srgb(px[c].max(0.0)) } else { px[c] };
                ((v.clamp(0.0, 1.0) * a + 1.0 - a) * 255.0).round() as u8
            }));
        }
    }
    Ok(rgb)
}

fn depth_map(s: &mut Session, p: &Value) -> Result<Value> {
    available().map_err(bad)?;
    depth_map_with(s, p, photocraft_ml::depth::estimate)
}

fn depth_map_with(s: &mut Session, p: &Value, estimate: Estimate) -> Result<Value> {
    let id = layer_param(s, p)?;
    let doc = Arc::clone(&s.active().ok_or(EngineError::NoDocument)?.doc);
    if !is_blur(&doc, id) {
        return Err(bad("only a Blur adjustment layer takes a depth map"));
    }
    let canvas = doc.bounds();
    if u64::from(canvas.width()) * u64::from(canvas.height()) > MAX_PIXELS {
        return Err(bad("the canvas is too large for a depth map (at most 200 megapixels)"));
    }
    let size = (canvas.width() as usize, canvas.height() as usize);
    let of = (canvas.width(), canvas.height());
    let plan = Times::of(s).plan(vec![Step::local("depth.look", "", of), crate::lighting_cmds::depth_step(of), Step::local("depth.fit", "", of)]);
    crate::jobs::run(
        s,
        LABEL,
        true,
        move |ctx| {
            ctx.plan(plan);
            ctx.begin("depth.look", LABEL);
            let rgb = beneath(&doc, id, ctx)?;
            ctx.begin("depth", if photocraft_ml::depth::ready() { "Working out the depth…" } else { "Loading the depth model…" });
            let depth = match estimate(&rgb, size, &|| ctx.cancelled()) {
                Ok(d) => d,
                Err(MlError::Cancelled) => return Err(EngineError::Cancelled),
                Err(e) => return Err(bad(format!("the depth map failed: {e}"))),
            };
            ctx.check()?;
            ctx.begin("depth.fit", "Fitting the depth to the edges…");
            let mut far = photocraft_algo::joint_upscale::joint_upscale(&depth.near, &depth.seen, (depth.side, depth.side), &rgb, size);
            if far.len() != size.0 * size.1 {
                return Err(bad("the depth map failed: it has the wrong size"));
            }
            for v in &mut far {
                *v = 1.0 - *v;
            }
            let mut mask = LayerMask::hide_all();
            mask.surface = mask.surface.try_convert(mask.surface.format().with_sample(doc.depth))?;
            mask.surface.write_region(canvas, &far);
            ctx.check()?;
            Ok((mask, depth.side, depth.device))
        },
        move |s, (mask, side, device)| {
            s.edit(LABEL, |doc, _| {
                let sample = doc.depth;
                let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
                if let LayerContent::Adjustment(Adjustment::Blur(b)) = &mut l.content {
                    b.second_mask_amount = true;
                }
                // A second mask goes with a first.
                if l.mask.is_none() {
                    let mut first = LayerMask::reveal_all();
                    first.surface = first.surface.try_convert(first.surface.format().with_sample(sample))?;
                    l.mask = Some(first);
                }
                l.second_mask = Some(mask);
                Ok(())
            })?;
            Ok(json!({"layer": id.0, "device": device.name(), "side": side}))
        },
    )
}

fn enabled(s: &Session) -> std::result::Result<(), String> {
    let d = s.active().ok_or("no document open")?;
    if d.active_layer.is_some_and(|id| is_blur(&d.doc, id)) { Ok(()) } else { Err("select a Blur adjustment layer first".into()) }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: DEPTH_MAP,
        label: LABEL,
        menu: &[],
        shortcut: None,
        params: r##"{"layer":id?} → {layer, device, side} — a Blur adjustment layer's second mask from a local AI model's guess at how far away what is beneath is (near black, far white), setting the blur's strength"##,
        enabled,
        run: depth_map,
        journal: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_ml::Device;

    /// Bright is near.
    fn bright_is_near(rgb: &[u8], (w, h): (usize, usize), _: &dyn Fn() -> bool) -> std::result::Result<Depth, MlError> {
        let n = w * h;
        let seen: Vec<f32> = (0..3 * n).map(|i| f32::from(rgb[3 * (i % n) + i / n]) / 255.0).collect();
        assert_eq!(w, h, "the test's canvas is square, as the model's map");
        Ok(Depth { near: seen[..n].to_vec(), seen, side: w, device: Device::Cpu })
    }

    /// Black with a white right half, a Blur layer, and a red layer above it.
    fn session(depth: u32) -> (Session, LayerId) {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 40, "height": 40, "background": "white", "depth": depth})).unwrap();
        s.execute("select.rect", json!({"x": 0, "y": 0, "width": 20, "height": 40})).unwrap();
        s.execute("edit.fill", json!({"contents": "color", "color": "#000000"})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
        s.execute("layer.newAdjustmentLayer.blur", json!({})).unwrap();
        let id = s.active().unwrap().active_layer.unwrap();
        s.execute("layer.new.layer", json!({})).unwrap();
        s.execute("edit.fill", json!({"contents": "color", "color": "#ff0000"})).unwrap();
        (s, id)
    }

    #[test]
    fn a_depth_map_fills_the_second_mask_from_what_is_beneath_in_one_step() {
        for depth in [8, 16, 32] {
            let (mut s, id) = session(depth);
            let before = s.active().unwrap().doc.layer(id).unwrap().clone();
            depth_map_with(&mut s, &json!({"layer": id.0}), bright_is_near).unwrap();
            let l = s.active().unwrap().doc.layer(id).unwrap().clone();
            assert!(matches!(&l.content, LayerContent::Adjustment(Adjustment::Blur(b)) if b.second_mask_amount));
            assert!(l.mask.is_some(), "the first mask it goes with");
            let m = l.second_mask.as_ref().unwrap();
            assert_eq!(m.surface.format().sample, s.active().unwrap().doc.depth);
            assert!(m.value(5, 20) > 0.98 && m.value(35, 20) < 0.02, "near is black, at {depth} bits: {} {}", m.value(5, 20), m.value(35, 20));
            // A second run replaces it.
            depth_map_with(&mut s, &json!({"layer": id.0}), bright_is_near).unwrap();
            s.execute("edit.undo", json!({})).unwrap();
            s.execute("edit.undo", json!({})).unwrap();
            let l = s.active().unwrap().doc.layer(id).unwrap();
            assert_eq!((l.mask.is_some(), l.second_mask.is_some()), (before.mask.is_some(), false), "one undo step each");
        }
    }

    #[test]
    fn other_layers_and_a_failed_model_leave_the_document_alone() {
        let (mut s, id) = session(8);
        assert!(enabled(&s).is_err(), "the red layer is active");
        assert!(depth_map_with(&mut s, &json!({}), bright_is_near).is_err());
        let fail: Estimate = |_, _, _| Err(MlError::Inference("no".into()));
        assert!(depth_map_with(&mut s, &json!({"layer": id.0}), fail).unwrap_err().to_string().contains("no"));
        let cancel: Estimate = |_, _, _| Err(MlError::Cancelled);
        assert!(matches!(depth_map_with(&mut s, &json!({"layer": id.0}), cancel), Err(EngineError::Cancelled)));
        assert!(s.active().unwrap().doc.layer(id).unwrap().second_mask.is_none());
    }

    /// The real model on the pictures of `PHOTOCRAFT_DEPTH_PICTURES` (separated by `;`): the map
    /// and a lens blur by it are written beside each as `.depth.pgm` and `.blur.ppm`.
    /// `PHOTOCRAFT_MODEL_DIR=… cargo test -p photocraft-engine --lib -- --ignored real_model`.
    #[test]
    #[ignore = "needs the depth model, ONNX Runtime and pictures"]
    fn real_model_on_pictures() {
        for path in std::env::var("PHOTOCRAFT_DEPTH_PICTURES").unwrap().split(';') {
            let mut s = Session::new();
            s.add_document(photocraft_io::import(path, &std::fs::read(path).unwrap()).unwrap().document, None);
            s.execute("layer.newAdjustmentLayer.blur", json!({"type": "lens", "radius": 24})).unwrap();
            let t = std::time::Instant::now();
            let r = s.execute(DEPTH_MAP, json!({})).unwrap();
            eprintln!("{path}: {r} in {:.1} s", t.elapsed().as_secs_f32());
            let st = s.active().unwrap();
            let canvas = st.doc.bounds();
            let size = format!(
                "{} {}
255
",
                canvas.width(),
                canvas.height()
            );
            let mask = &st.doc.layer(st.active_layer.unwrap()).unwrap().second_mask.as_ref().unwrap().surface;
            let mut map = format!(
                "P5
{size}"
            )
            .into_bytes();
            map.extend(allocation::read_region(mask, canvas, "test").unwrap().iter().map(|v| (v * 255.0).round() as u8));
            std::fs::write(format!("{path}.depth.pgm"), map).unwrap();
            let mut blur = format!(
                "P6
{size}"
            )
            .into_bytes();
            blur.extend(photocraft_compose::render(&st.doc, canvas).px.iter().flat_map(|p| [0, 1, 2].map(|c| (p[c].clamp(0.0, 1.0) * 255.0).round() as u8)));
            std::fs::write(format!("{path}.blur.ppm"), blur).unwrap();
        }
    }
}
