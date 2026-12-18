//! The Solid Color Fill thumbnail opens the shared Color Picker. Preview a shallow document
//! snapshot; Cancel changes nothing and OK commits exactly one engine command.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{Color32, Rect, Stroke, StrokeKind, pos2, vec2};
use photocraft_color::Color;
use photocraft_doc::{DocId, Document, Fill, LayerContent, LayerId};
use photocraft_engine::solid_fill_cmds as cmds;
use serde_json::{Map, Value, json};

use crate::{PhotocraftApp, color_picker_ui, theme::Tokens};

pub(crate) struct Preview {
    document: DocId,
    revision: u64,
    dialog: u64,
    layer: LayerId,
    color: Color,
    shown: Arc<Document>,
    key: u64,
    /// Where the fill layer can show: what changes between two of its previews.
    area: photocraft_geom::Rect,
    /// When this preview was made (`now_ms`).
    made_ms: f64,
    /// What showing it cost: the canvas refresh's CPU time or the GPU's, whichever was longer.
    cost_ms: f64,
    /// A newer colour waits until then (`now_ms`): the frame that shows it must be asked for.
    wake_ms: Option<f64>,
}

/// A preview that cost less than this (about a frame) is replaced on the next frame, as before.
const HOLD_FLOOR_MS: f64 = 20.0;
/// The longest a newer colour waits, however slow the last refresh was.
const HOLD_MAX_MS: f64 = 250.0;

/// While the canvas is still drawing the last preview (its refresh cost more than a frame), a
/// newer colour of a drag in the picker waits for it instead of starting another full refresh
/// each frame: with the page and GPU busy, every colour was a 65–190 ms frame and the picker
/// stuttered under the pointer (user's log, a whole-page fill). The last colour always shows.
fn held(p: &Preview, now: f64) -> Option<f64> {
    let hold = p.cost_ms.min(HOLD_MAX_MS);
    (hold > HOLD_FLOOR_MS && now - p.made_ms < hold).then_some(p.made_ms + hold)
}

/// Asks for the frame that shows a colour [`held`] back.
pub(crate) fn wake(app: &PhotocraftApp, ctx: &egui::Context) {
    if let Some(at) = app.solid_fill_preview.as_ref().and_then(|p| p.wake_ms) {
        let wait = (at - crate::canvas::gpu_canvas::now_ms()).max(0.0);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait / 1000.0));
    }
}

/// The canvas key of every Solid Color preview: this bit and 36 bits of the colour's hash.
const PREVIEW_BIT: u64 = 1 << 36;

fn is_preview_key(k: u64) -> bool {
    k >> 36 == 1
}

/// Between two of the picker's previews (or a preview and the document) at `revision`: only the
/// fill layer's area changed. Without it every colour of a drag in the picker's field was a new
/// document to the canvas and recomposited everything (user report: the Solid Color picker felt
/// low-rate; 476 ms GPU refreshes in their log, 94 ms a frame on a 2000×3000 CPU canvas).
/// Where fill layer `l` can show on `canvas`: inside a mask that hides everything it doesn't
/// paint (one made from a selection), widened by the mask's feather.
fn fill_area(l: &photocraft_doc::Layer, canvas: photocraft_geom::Rect) -> photocraft_geom::Rect {
    let all = photocraft_compose::layer_bounds(l, canvas);
    match l.mask.as_ref().filter(|m| m.enabled && m.density >= 1.0 && m.surface.default_pixel().first().is_some_and(|v| *v == 0.0)) {
        Some(m) => {
            let reach = (m.feather.max(0.0) * 3.0).ceil() as i32 + 1;
            all.intersect(&m.surface.content_bounds().inflate(reach))
        }
        None => all,
    }
}

pub(crate) fn damage(app: &PhotocraftApp, doc: DocId, revision: u64, seen: u64, now: u64) -> Option<photocraft_geom::Rect> {
    let p = app.solid_fill_preview.as_ref().filter(|p| p.document == doc && p.revision == revision)?;
    let ours = |k: u64| k == 0 || is_preview_key(k);
    (seen != now && ours(seen) && ours(now) && (is_preview_key(seen) || is_preview_key(now))).then_some(p.area)
}

pub(crate) fn open(app: &mut PhotocraftApp) -> Option<u64> {
    let st = app.session.active()?;
    let layer = st.active_layer?;
    let LayerContent::Fill(Fill::Solid(color)) = st.doc.layer(layer)?.content else { return None };
    let params = json!({"layer": layer.0, "document": st.doc.id.0});
    let id = color_picker_ui::open_for_command(app, "Color Picker (Solid Color)", color.to_rgb(), cmds::SET, params);
    // A CMYK fill reopens showing its own inks, not ones recomputed from its sRGB stand-in (#8568).
    if color.mode == photocraft_color::ColorMode::Cmyk
        && let Some(d) = app.ui.dialog_mut(id)
    {
        color_picker_ui::seed_cmyk(&mut d.fields, color.c);
    }
    Some(id)
}

/// Marks the picker Layer › New Fill Layer › Solid Color… opened on the layer it just made: the
/// document's revision right after making it.
const MADE_AT: &str = "__madeAt";

/// Layer › New Fill Layer › Solid Color…, as in Photoshop (user report): the layer is made at once
/// with the foreground colour and the Color Picker opens on it, changing it live; OK keeps it (one
/// history step, with the picked colour) and Cancel takes it away again. Returns the picker and
/// the new layer.
pub(crate) fn open_new(app: &mut PhotocraftApp) -> Option<(u64, LayerId)> {
    let made = app.run("layer.newFillLayer.solidColor", json!({})).ok()?;
    let layer = LayerId(made.get("layer")?.as_u64()?);
    let revision = app.session.active()?.revision;
    let dialog = open(app)?;
    if let Some(d) = app.ui.dialog_mut(dialog) {
        d.fields.insert(MADE_AT.into(), json!(revision));
    }
    Some((dialog, layer))
}

/// OK on the picker [`open_new`] opened: the layer stays, with the picked colour. When nothing
/// else changed the document meanwhile, the layer is made again with that colour, so History
/// keeps one "New Color Fill Layer" step as Photoshop's does; otherwise the colour is an edit.
fn confirm_made(app: &mut PhotocraftApp, f: &Map<String, Value>, made_at: u64) -> Result<Value, String> {
    let params = f.get("__params").ok_or("missing Solid Color target")?;
    let layer = params.get("layer").and_then(Value::as_u64).ok_or("missing Solid Color layer")?;
    let st = app.session.active().ok_or("no document open")?;
    if params.get("document").and_then(Value::as_u64) != Some(st.doc.id.0) {
        return Err("the target document is no longer active".into());
    }
    if f.get("color") == f.get("__orig") {
        return Ok(json!({"layer": layer}));
    }
    if st.revision == made_at && st.doc.layer(LayerId(layer)).is_some() {
        let color = f.get("color").and_then(Value::as_str).ok_or("missing Solid Color colour")?.to_string();
        app.run("edit.undo", json!({}))?;
        return app.run("layer.newFillLayer.solidColor", json!({"color": color}));
    }
    let mut f = f.clone();
    f.remove(MADE_AT);
    confirm(app, &f)
}

/// Cancel on the picker [`open_new`] opened takes the new layer away again, as in Photoshop:
/// undone when nothing else changed the document since, else deleted.
pub(crate) fn cancelled(app: &mut PhotocraftApp, f: &Map<String, Value>) {
    let Some(made_at) = f.get(MADE_AT).and_then(Value::as_u64) else { return };
    let Some(params) = f.get("__params") else { return };
    let (Some(document), Some(layer)) = (params.get("document").and_then(Value::as_u64), params.get("layer").and_then(Value::as_u64)) else { return };
    let Some(st) = app.session.active().filter(|st| st.doc.id.0 == document && st.doc.layer(LayerId(layer)).is_some()) else { return };
    let r = if st.revision == made_at {
        app.run("edit.undo", json!({}))
    } else {
        // Not through `app.run`: that would ask "Delete layer?" first.
        let r = app.session.execute("layer.delete", json!({"layer": layer})).map_err(|e| e.to_string());
        app.sync_views();
        r
    };
    if let Err(e) = r {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

/// A creation picker is distinct from the editor opened by a fill layer's thumbnail.
pub(crate) fn owns_new(f: &Map<String, Value>) -> bool {
    f.get("__command").and_then(Value::as_str) == Some("layer.newFillLayer.solidColor")
        && f.get("__params").and_then(|p| p.get("document")).and_then(Value::as_u64).is_some()
}

pub(crate) fn confirm_new(app: &mut PhotocraftApp, f: &Map<String, Value>) -> Result<Value, String> {
    let expected = f.get("__params").and_then(|p| p.get("document")).and_then(Value::as_u64).ok_or("missing Solid Color document")?;
    let st = app.session.active().ok_or("no document open")?;
    if st.doc.id.0 != expected {
        return Err("the target document is no longer active".into());
    }
    let color = f.get("color").and_then(Value::as_str).ok_or("missing Solid Color colour")?;
    // CMYK typed into the picker stays those inks in a CMYK document (#8568).
    app.run("layer.newFillLayer.solidColor", json!({"color": color, "cmyk": color_picker_ui::picked_cmyk(f)}))
}

pub(crate) fn owns(f: &Map<String, Value>) -> bool {
    f.get("__command").and_then(Value::as_str) == Some(cmds::SET)
}

pub(crate) fn thumbnail_color(app: &PhotocraftApp, document: DocId, layer: LayerId, original: Color) -> Color {
    app.ui
        .dialogs
        .iter()
        .rev()
        .filter(|d| owns(&d.fields))
        .find_map(|d| {
            let params = d.fields.get("__params")?;
            if params.get("document")?.as_u64()? != document.0 || params.get("layer")?.as_u64()? != layer.0 {
                return None;
            }
            let mode = app.session.documents().iter().find(|st| st.doc.id == document)?.doc.mode;
            picked_color(&d.fields, original, mode)
        })
        .unwrap_or(original)
}

/// The colour the picker would commit to a fill of `original` in a `mode` document, built as the
/// engine builds it: the picked hex, and in a CMYK document the inks it was picked as (#8568).
/// `None` while the picker still shows the fill as it is ([`is_edit`]).
fn picked_color(f: &Map<String, Value>, original: Color, mode: photocraft_color::ColorMode) -> Option<Color> {
    if !is_edit(f, original, mode) {
        return None;
    }
    let color = cmds::color_param(f.get("color")?, original, mode).ok()?;
    Some(color_picker_ui::picked_cmyk(f).filter(|_| mode == photocraft_color::ColorMode::Cmyk).map_or(color, |c| Color {
        mode: photocraft_color::ColorMode::Cmyk,
        c,
        alpha: color.alpha,
    }))
}

/// Whether the picker differs from the fill it edits, inks included: different inks can share a
/// display colour (CMYK 0/0/0/100 and 50/50/50/100 both read black), so the hex alone doesn't
/// tell, and an RGB or Lab fill given inks in a CMYK document is an edit too.
fn is_edit(f: &Map<String, Value>, original: Color, mode: photocraft_color::ColorMode) -> bool {
    let cmyk = photocraft_color::ColorMode::Cmyk;
    let inks_differ = mode == cmyk && color_picker_ui::picked_cmyk(f).is_some_and(|k| original.mode != cmyk || original.c != k);
    f.get("color") != f.get("__orig") || inks_differ
}

/// No-op OK preserves imported high-precision / non-RGB colour values rather than quantising
/// them to the picker's display hex. A stale document must never receive the edit.
pub(crate) fn confirm(app: &mut PhotocraftApp, f: &Map<String, Value>) -> Result<Value, String> {
    if let Some(made_at) = f.get(MADE_AT).and_then(Value::as_u64) {
        return confirm_made(app, f, made_at);
    }
    let mut params = f.get("__params").cloned().ok_or("missing Solid Color target")?;
    let st = app.session.active().ok_or("no document open")?;
    if params.get("document").and_then(Value::as_u64) != Some(st.doc.id.0) {
        return Err("the target document is no longer active".into());
    }
    let layer = LayerId(params.get("layer").and_then(Value::as_u64).ok_or("missing Solid Color layer")?);
    let Some(LayerContent::Fill(Fill::Solid(original))) = st.doc.layer(layer).map(|l| &l.content) else {
        return Err("the target Solid Color Fill layer no longer exists".into());
    };
    if !is_edit(f, *original, st.doc.mode) {
        return Ok(json!({"layer": layer.0, "unchanged": true}));
    }
    let color = f.get("color").cloned().ok_or("missing color")?;
    let object = params.as_object_mut().ok_or("invalid Solid Color target")?;
    object.insert("color".into(), color);
    if let Some(inks) = color_picker_ui::picked_cmyk(f) {
        object.insert("cmyk".into(), json!(inks));
    }
    app.run(cmds::SET, params)
}

pub(crate) fn display_doc(app: &mut PhotocraftApp, idx: usize) -> Option<(Arc<Document>, u64)> {
    let dialog = app.ui.dialogs.iter().rev().find(|d| owns(&d.fields));
    let Some(d) = dialog else {
        app.solid_fill_preview = None;
        return None;
    };
    let st = app.session.documents().get(idx)?;
    let params = d.fields.get("__params")?;
    if params.get("document")?.as_u64()? != st.doc.id.0 {
        return None;
    }
    let layer = LayerId(params.get("layer")?.as_u64()?);
    let LayerContent::Fill(Fill::Solid(original)) = st.doc.layer(layer)?.content else { return None };
    let color = picked_color(&d.fields, original, st.doc.mode)?;
    let now = crate::canvas::gpu_canvas::now_ms();
    // The last refresh's cost, read on the frames after it: it is the shown preview's.
    let cost = (app.perf.composite_ms + app.perf.upload_ms).max(app.perf.gpu_ms.unwrap_or(0.0));
    if let Some(p) = &mut app.solid_fill_preview
        && p.document == st.doc.id
        && p.revision == st.revision
        && p.dialog == d.id
        && p.layer == layer
    {
        if p.color == color {
            p.cost_ms = p.cost_ms.max(cost);
            p.wake_ms = None;
            return Some((p.shown.clone(), p.key));
        }
        if let Some(at) = held(p, now) {
            p.wake_ms = Some(at);
            return Some((p.shown.clone(), p.key));
        }
    }
    let mut doc = (*st.doc).clone();
    doc.layer_mut(layer)?.content = LayerContent::Fill(Fill::Solid(color));
    // Include the dialog identity: cancelling and reopening at the same document revision
    // must not reuse an old preview's pixels in the canvas caches.
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (st.doc.id.0, st.revision, d.id, layer.0).hash(&mut hash);
    color.mode.hash(&mut hash);
    for component in color.c.into_iter().chain([color.alpha]) {
        component.to_bits().hash(&mut hash);
    }
    let key = PREVIEW_BIT | (hash.finish() & (PREVIEW_BIT - 1));
    let area = doc.layer(layer).map_or(doc.bounds(), |l| fill_area(l, doc.bounds()));
    let shown = Arc::new(photocraft_engine::mode_cmds::display_document(&doc).unwrap_or(doc));
    app.solid_fill_preview =
        Some(Preview { document: st.doc.id, revision: st.revision, dialog: d.id, layer, color, shown: shown.clone(), key, area, made_ms: now, cost_ms: 0.0, wake_ms: None });
    Some((shown, key))
}

/// Clean-room drawing of Photoshop's Solid Color thumbnail: an inset colour sample with the
/// small fill marker underneath, rather than a raster thumbnail covering the whole tile.
pub(crate) fn paint_thumbnail(ui: &egui::Ui, color: Color, rect: Rect) {
    thumbnail_frame(ui, rect, |swatch| {
        let [r, g, b, a] = color.to_rgba8();
        crate::widgets::checker(ui.painter(), swatch, 3.0);
        ui.painter().rect_filled(swatch, 0.0, Color32::from_rgba_unmultiplied(r, g, b, a));
    });
}

/// Shared fill-layer thumbnail frame and marker, drawn around the inset contents.
pub(crate) fn thumbnail_frame(ui: &egui::Ui, rect: Rect, contents: impl FnOnce(Rect)) {
    let t = Tokens::get(ui.ctx());
    let p = ui.painter();
    if t.pro {
        // Photoshop's fill thumbnail uses the whole tile: the fill on top and, under a dark line, a
        // light slider bar with a notch in the middle.
        let bar_h = (rect.height() * 0.25).round().max(3.0);
        let swatch = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - bar_h));
        contents(swatch);
        p.rect_filled(Rect::from_min_max(swatch.left_bottom(), pos2(rect.right(), swatch.bottom() + 1.0)), 0.0, Color32::from_gray(20));
        let bar = Rect::from_min_max(pos2(rect.left(), swatch.bottom() + 1.0), rect.max);
        p.rect_filled(bar, 0.0, Color32::from_gray(178));
        let (x, k) = (bar.center().x.round(), (bar.height() * 0.5).round().max(2.0));
        p.add(egui::Shape::convex_polygon(
            vec![pos2(x, bar.bottom() - k - 1.0), pos2(x + k, bar.bottom() - 1.0), pos2(x - k, bar.bottom() - 1.0)],
            Color32::from_gray(40),
            Stroke::NONE,
        ));
        return;
    }
    p.rect_filled(rect, t.radius_sm, t.field);
    let size = rect.size() * 0.7;
    let sample = Rect::from_center_size(rect.center() - vec2(0.0, size.y * 0.08), size);
    let bar_height = (size.y * 0.17).max(2.0);
    let swatch = Rect::from_min_max(sample.min, pos2(sample.right(), sample.bottom() - bar_height));
    contents(swatch);
    p.rect_stroke(sample, 0.0, Stroke::new(1.0, t.text), StrokeKind::Outside);
    let y = swatch.bottom();
    p.line_segment([pos2(sample.left(), y), pos2(sample.right(), y)], Stroke::new(1.0, t.text));
    let x = sample.center().x;
    p.add(egui::Shape::convex_polygon(
        vec![pos2(x, y + 1.0), pos2(x - bar_height * 0.6, sample.bottom()), pos2(x + bar_height * 0.6, sample.bottom())],
        t.text,
        Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests;
