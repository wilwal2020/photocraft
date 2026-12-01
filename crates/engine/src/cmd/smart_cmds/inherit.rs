//! Inherit Layer Properties (user request, 2026-11-30): a Ctrl+Alt drag of layers onto another
//! one gives it the dragged layers' looks, as a copy: their opacity, fill, blend mode, blending
//! options, layer style, smart filters (a Camera Raw filter, say) and copies of the layers clipped
//! to them. Several dragged layers give theirs to the target and the layers above it, in
//! order: the lowest dragged layer to the target, the next to the next layer up, and so on.
//! Each target keeps its own pixels, masks, name and locks.

use photocraft_doc::{AdvancedBlending, BlendIf, Effects};

use super::placing::layer_to_smart;
use super::rendering::refresh_or_fail_in;
use super::{BlendMode, Document, EngineError, Layer, LayerContent, LayerId, LayerMask, Result, Session, SmartFilter, Value, bad, json};

pub(super) const CMD: &str = "layer.inheritProperties";

/// The siblings of `id` (its parent's children, bottom to top) and its index there.
fn siblings(doc: &Document, id: LayerId) -> Option<(&[Layer], usize)> {
    let path = doc.path_of(id)?;
    let (&k, parent) = path.split_last()?;
    let sib = if parent.is_empty() { &doc.layers[..] } else { doc.layer_at(parent)?.children()? };
    Some((sib, k))
}

/// The layers that take `n` dragged layers' properties when they are dropped on `target`: it, then
/// the next layers above it in its group that aren't clipped (a clipped layer goes with its base),
/// bottom to top. Fewer than `n` when the group runs out.
pub fn targets(doc: &Document, target: LayerId, n: usize) -> Vec<LayerId> {
    let Some((sib, k)) = siblings(doc, target) else { return Vec::new() };
    let mut out = vec![target];
    out.extend(sib[k + 1..].iter().filter(|l| !l.clipped).map(|l| l.id).take(n.saturating_sub(1)));
    out.truncate(n);
    out
}

/// The layers clipped to `id`: the clipped layers right above it, bottom to top.
fn clip_stack(doc: &Document, id: LayerId) -> Vec<Layer> {
    let Some((sib, k)) = siblings(doc, id) else { return Vec::new() };
    if sib[k].clipped {
        return Vec::new();
    }
    sib[k + 1..].iter().take_while(|l| l.clipped).cloned().collect()
}

/// What a target inherits from one dragged layer.
struct Look {
    opacity: f32,
    fill_opacity: f32,
    blend: BlendMode,
    blend_if: BlendIf,
    advanced: AdvancedBlending,
    excluded_channels: u32,
    effects: Effects,
    /// The smart filters, whether they're on, and their mask; `None` without any.
    filters: Option<(Vec<SmartFilter>, bool, Option<LayerMask>)>,
    clipped: Vec<Layer>,
}

fn look_of(doc: &Document, l: &Layer) -> Look {
    let filters = match &l.content {
        LayerContent::Smart(sm) if !sm.smart_filters.is_empty() => Some((sm.smart_filters.clone(), sm.filters_enabled, sm.filter_mask.clone())),
        _ => None,
    };
    Look {
        opacity: l.opacity,
        fill_opacity: l.fill_opacity,
        blend: l.blend,
        blend_if: l.blend_if.clone(),
        advanced: l.advanced,
        excluded_channels: l.excluded_channels,
        effects: l.effects.clone(),
        filters,
        clipped: clip_stack(doc, l.id),
    }
}

/// `id`, a pixel layer, as a smart object holding its pixels alone, so it can take smart
/// filters: its masks stay on it outside, its style and blending options are dropped (the
/// inherited ones replace them).
fn to_smart_in_place(doc: &mut Document, id: LayerId) -> Result<()> {
    let old = doc.layer(id).ok_or(EngineError::NoLayer(id))?.clone();
    let mut inner = old.clone();
    inner.mask = None;
    inner.second_mask = None;
    inner.vector_mask = None;
    inner.effects = Effects::default();
    inner.fill_opacity = 1.0;
    inner.blend_if = BlendIf::default();
    inner.advanced = AdvancedBlending::default();
    inner.excluded_channels = 0;
    let mut so = layer_to_smart(doc, &inner)?;
    so.id = id;
    so.mask = old.mask;
    so.second_mask = old.second_mask;
    so.vector_mask = old.vector_mask;
    so.link_group = old.link_group;
    so.reference = old.reference;
    so.xmp = old.xmp;
    *doc.layer_mut(id).ok_or(EngineError::NoLayer(id))? = so;
    Ok(())
}

/// Give layer `id` the `look`. Returns whether its smart filters changed (it needs re-rendering).
fn apply(doc: &mut Document, id: LayerId, look: Look) -> Result<bool> {
    let raster = matches!(doc.layer(id).map(|l| &l.content), Some(LayerContent::Raster(_)));
    if look.filters.is_some() && raster {
        to_smart_in_place(doc, id)?;
    }
    let l = doc.layer_mut(id).ok_or(EngineError::NoLayer(id))?;
    l.opacity = look.opacity;
    l.fill_opacity = look.fill_opacity;
    // Pass Through is a group's alone.
    l.blend = if look.blend == BlendMode::PassThrough && !l.is_group() { BlendMode::Normal } else { look.blend };
    l.blend_if = look.blend_if;
    l.advanced = look.advanced;
    l.excluded_channels = look.excluded_channels;
    l.effects = look.effects;
    let base_clipped = l.clipped;
    let mut refilter = false;
    if let (Some((filters, enabled, mask)), LayerContent::Smart(sm)) = (look.filters, &mut l.content) {
        sm.smart_filters = filters;
        sm.filters_enabled = enabled;
        sm.filter_mask = mask;
        refilter = true;
    }
    // Copies of the clipped layers, above the target's own clipped ones. A clipped target has no
    // clipping group of its own to put them in.
    if !base_clipped {
        let mut top = id;
        if let Some((sib, k)) = siblings(doc, id) {
            top = sib[k + 1..].iter().take_while(|l| l.clipped).last().map_or(id, |l| l.id);
        }
        for c in &look.clipped {
            top = doc.insert_above(Some(top), c.duplicate());
        }
    }
    Ok(refilter)
}

/// `layer.inheritProperties` `{"layers": [id, …], "target": id}` (or `"layer": id`).
pub(super) fn inherit(s: &mut Session, p: &Value) -> Result<Value> {
    let target = p.get("target").and_then(Value::as_u64).map(LayerId).ok_or_else(|| bad(CMD, "`target` must be a layer id"))?;
    let given: Vec<LayerId> = match (p.get("layers").and_then(Value::as_array), p.get("layer").and_then(Value::as_u64)) {
        (Some(a), _) => a.iter().map(|v| v.as_u64().map(LayerId).ok_or_else(|| bad(CMD, "`layers` must be layer ids"))).collect::<Result<_>>()?,
        (None, Some(id)) => vec![LayerId(id)],
        (None, None) => return Err(bad(CMD, "name the dragged layers with `layers` (or `layer`)")),
    };
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    if let Some(missing) = given.iter().chain([&target]).find(|id| doc.layer(**id).is_none()) {
        return Err(EngineError::NoLayer(*missing));
    }
    // Bottom to top; a layer clipped to another dragged one comes along with it.
    let mut sources = crate::layer_multi_cmds::top_level(doc, &given);
    let carried: Vec<LayerId> = sources.iter().flat_map(|id| clip_stack(doc, *id)).map(|l| l.id).collect();
    sources.retain(|id| !carried.contains(id));
    let pairs: Vec<(LayerId, LayerId)> =
        sources.iter().copied().zip(targets(doc, target, sources.len())).filter(|(from, to)| from != to && !sources.contains(to)).collect();
    if pairs.is_empty() {
        return Err(bad(CMD, "drop the layers on another layer"));
    }
    let label = if pairs.len() == 1 { "Inherit Layer Properties" } else { "Inherit Layers' Properties" };
    crate::jobs::edit_job(
        s,
        label,
        move |doc, _, ctx| {
            let looks: Vec<(LayerId, Look)> = pairs
                .iter()
                .map(|(from, to)| doc.layer(*from).map(|l| (*to, look_of(doc, l))).ok_or(EngineError::NoLayer(*from)))
                .collect::<Result<_>>()?;
            let mut changed = Vec::new();
            for (to, look) in looks {
                if apply(doc, to, look)? {
                    changed.push(to);
                }
            }
            for id in changed {
                refresh_or_fail_in(doc, id, ctx)?;
            }
            Ok(pairs)
        },
        |pairs| json!({"pairs": pairs.iter().map(|(a, b)| [a.0, b.0]).collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;
    use photocraft_color::BlendMode;
    use photocraft_doc::{LayerContent, LayerId};

    fn new_layer(s: &mut Session, name: &str, color: &str) -> LayerId {
        s.execute("layer.new.layer", json!({"name": name})).unwrap();
        s.execute("select.all", json!({})).unwrap();
        s.execute("edit.fill", json!({"color": color})).unwrap();
        s.execute("select.deselect", json!({})).unwrap();
        s.active().unwrap().active_layer.unwrap()
    }

    fn names(s: &Session) -> Vec<(String, bool)> {
        s.active().unwrap().doc.layers.iter().map(|l| (l.name.clone(), l.clipped)).collect()
    }

    /// Two dragged layers onto a third: the lowest gives its look to the target, the next to the
    /// layer above it (skipping the target's clipped layers); the dragged ones keep theirs.
    #[test]
    fn dragged_layers_give_their_looks_to_the_target_and_the_layer_above_it() {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 16, "height": 16})).unwrap();
        let t1 = new_layer(&mut s, "T1", "#ff0000");
        let own = new_layer(&mut s, "T1 own clip", "#00ff00");
        s.execute("layer.setProps", json!({"layer": own.0, "clipped": true})).unwrap();
        let t2 = new_layer(&mut s, "T2", "#0000ff");
        let a = new_layer(&mut s, "A", "#ffffff");
        s.execute("layer.setProps", json!({"layer": a.0, "opacity": 0.4, "blend": "multiply"})).unwrap();
        let c = new_layer(&mut s, "C", "#808080");
        s.execute("layer.setProps", json!({"layer": c.0, "clipped": true})).unwrap();
        let b = new_layer(&mut s, "B", "#000000");
        s.execute("layer.setProps", json!({"layer": b.0, "opacity": 0.7, "blend": "screen"})).unwrap();

        s.execute("layer.inheritProperties", json!({"layers": [b.0, a.0, c.0], "target": t1.0})).unwrap();
        let doc = &s.active().unwrap().doc;
        let l = |id: LayerId| doc.layer(id).unwrap();
        assert!((l(t1).opacity - 0.4).abs() < 1e-3 && l(t1).blend == BlendMode::Multiply, "T1 takes A's");
        assert!((l(t2).opacity - 0.7).abs() < 1e-3 && l(t2).blend == BlendMode::Screen, "T2 takes B's");
        assert!((l(a).opacity - 0.4).abs() < 1e-3 && (l(b).opacity - 0.7).abs() < 1e-3, "the dragged ones keep theirs");
        let n = names(&s);
        let at = |name: &str| n.iter().position(|(m, _)| m == name).unwrap();
        // T1, its own clipped layer, then a copy of C clipped to T1; C itself is still on A.
        assert_eq!(n[at("T1") + 1], ("T1 own clip".to_string(), true), "{n:?}");
        assert_eq!(n[at("T1") + 2], ("C".to_string(), true), "{n:?}");
        assert_eq!(n[at("A") + 1], ("C".to_string(), true), "{n:?}");
        assert_eq!(n.iter().filter(|(m, _)| m == "C").count(), 2);
        // One step.
        s.undo();
        let doc = &s.active().unwrap().doc;
        assert!((doc.layer(t1).unwrap().opacity - 1.0).abs() < 1e-3);
        assert_eq!(names(&s).iter().filter(|(m, _)| m == "C").count(), 1);
    }

    /// A pixel layer takes a smart object's filters (a Camera Raw filter, say) by becoming a
    /// smart object itself, keeping its id and its pixels inside.
    #[test]
    fn a_pixel_layer_takes_smart_filters_by_becoming_a_smart_object() {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 16, "height": 16})).unwrap();
        let target = new_layer(&mut s, "Target", "#ff0000");
        let src = new_layer(&mut s, "Source", "#00ff00");
        s.execute("filter.convertForSmartFilters", json!({})).unwrap();
        s.execute("filter.blur.gaussianBlur", json!({"radius": 2})).unwrap();
        let src = s.active().unwrap().active_layer.unwrap_or(src);
        s.execute("layer.inheritProperties", json!({"layer": src.0, "target": target.0})).unwrap();
        let doc = &s.active().unwrap().doc;
        let l = doc.layer(target).expect("the target keeps its id");
        let LayerContent::Smart(sm) = &l.content else { panic!("a smart object now") };
        assert_eq!(sm.smart_filters.len(), 1);
        assert_eq!(l.name, "Target");
    }

    #[test]
    fn a_drop_on_itself_is_refused() {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 16, "height": 16})).unwrap();
        let a = new_layer(&mut s, "A", "#ff0000");
        assert!(s.execute("layer.inheritProperties", json!({"layer": a.0, "target": a.0})).is_err());
    }
}
