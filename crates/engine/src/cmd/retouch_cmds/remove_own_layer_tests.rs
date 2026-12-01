//! The AI works on any target (user report, 2026-11-28): where it can't fill the target in place
//! it fills what is visible onto a layer of its own, which shows as drawn.

use super::*;

/// Background, then "Paint" (a pixel layer with a square at 10..20), active.
fn session() -> (Session, LayerId, LayerId) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 40, "height": 40})).unwrap();
    let bg = s.active().unwrap().active_layer.unwrap();
    s.execute("layer.new.layer", json!({"name": "Paint"})).unwrap();
    s.execute("select.rect", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    s.execute("edit.fill", json!({"color": "#ff0000"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
    let paint = s.active().unwrap().active_layer.unwrap();
    (s, bg, paint)
}

fn needed(s: &Session, id: LayerId, p: Value, window: Rect, sample_all: bool) -> bool {
    own_layer_needed(&s.active().unwrap().doc, Some(id), &p, window, sample_all)
}

#[test]
fn a_mask_a_layer_without_pixels_a_locked_or_empty_one_needs_its_own_layer() {
    let (mut s, bg, paint) = session();
    let square = Rect::new(8, 8, 22, 22);
    let empty = Rect::new(25, 25, 35, 35);
    assert!(!needed(&s, paint, json!({}), square, false), "a pixel layer with pixels there is filled in place");
    assert!(needed(&s, paint, json!({}), empty, false), "nothing there to fill from");
    assert!(!needed(&s, paint, json!({}), empty, true), "Sample All Layers fills from the composite in place");
    assert!(!needed(&s, bg, json!({}), empty, false), "the opaque Background");
    assert!(needed(&s, paint, json!({"target": "mask"}), square, false), "a mask");
    s.execute("layer.setProps", json!({"layer": paint.0, "locks": {"pixels": true}})).unwrap();
    assert!(needed(&s, paint, json!({}), square, false), "locked pixels");
    s.execute("layer.newAdjustmentLayer.invert", json!({})).unwrap();
    let adj = s.active().unwrap().active_layer.unwrap();
    assert!(needed(&s, adj, json!({}), square, false), "an adjustment layer has no pixels");
}

/// The result sits above the whole clipping group, unclipped, and outside a hidden group.
#[test]
fn a_composite_layer_lands_unclipped_above_the_clipping_group() {
    let (mut s, _, paint) = session();
    s.execute("layer.new.layer", json!({"name": "Clipped"})).unwrap();
    let clipped = s.active().unwrap().active_layer.unwrap();
    s.execute("layer.setProps", json!({"layer": clipped.0, "clipped": true})).unwrap();
    let names = |s: &Session| s.active().unwrap().doc.layers.iter().map(|l| (l.name.clone(), l.clipped)).collect::<Vec<_>>();
    s.edit("t", |doc, _| {
        let mut l = Layer::raster("Fill", doc.pixel_format());
        l.clipped = true;
        insert_composite_layer(doc, Some(paint), l);
        Ok(())
    })
    .unwrap();
    let n = names(&s);
    assert_eq!(n.last().unwrap(), &("Fill".to_string(), false), "{n:?}");
    assert_eq!(n[n.len() - 2], ("Clipped".to_string(), true), "the clipped layer still clips to Paint");
    // In a hidden group: above the group, where it shows.
    s.execute("layer.select", json!({"layer": paint.0})).unwrap();
    s.execute("layer.groupLayers", json!({})).unwrap();
    let group = s.active().unwrap().active_layer.unwrap();
    s.execute("layer.setProps", json!({"layer": group.0, "visible": false})).unwrap();
    let shown = s
        .edit("t", |doc, _| Ok(insert_composite_layer(doc, Some(paint), Layer::raster("Shown", doc.pixel_format()))))
        .unwrap();
    let doc = &s.active().unwrap().doc;
    let (path, group_path) = (doc.path_of(shown).unwrap(), doc.path_of(group).unwrap());
    assert_eq!(path.len(), 1, "outside the hidden group");
    assert!(path[0] > group_path[0], "above it");
    assert!(!doc.layer(shown).unwrap().clipped);
}

/// LaMa fills a mask in place, from its greys (user request, 2026-11-30): no layer of its own.
#[test]
fn lama_fills_a_mask_in_place() {
    let (mut s, _, paint) = session();
    s.execute("layer.layerMask.revealAll", json!({})).unwrap();
    let stroke = json!({"target": "mask", "model": "lama", "generative": "auto", "size": 6, "points": [[14, 14], [16, 16]]});
    let pl = plan(&s, &stroke).unwrap();
    assert!(!pl.composite_layer && !pl.new_layer, "LaMa stays on the mask");
    assert_eq!(pl.generative, Generative::Auto, "the model, not the patch fill, when installed");
    assert_eq!(pl.id, Some(paint));
}
