use super::*;

/// A 200 × 200 document: a white Background and "Lines", a T of 4 px black strokes (a bar along
/// y = 100 and a stem down from it at x = 100), which is active.
fn inked(depth: u32) -> (Session, LayerId) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 200, "height": 200, "depth": depth, "background": "white"})).unwrap();
    s.execute("layer.new.layer", json!({"name": "Lines"})).unwrap();
    let lines = s.active().unwrap().active_layer.unwrap();
    ink_rects(&mut s, lines, &[Rect::new(20, 98, 180, 102), Rect::new(98, 100, 102, 180)]);
    (s, lines)
}

fn ink_rects(s: &mut Session, id: LayerId, rects: &[Rect]) {
    s.edit("ink", |doc, _| {
        let surf = doc.layer_mut(id).unwrap().surface_mut().unwrap();
        for r in rects {
            surf.fill_rect(*r, &[0.0, 0.0, 0.0, 1.0]);
        }
        Ok(())
    })
    .unwrap();
}

/// The Line Weight mask's coverage summed over the disc of radius `r` at `(x, y)`.
fn added(s: &Session, id: LayerId, x: i32, y: i32, r: i32) -> f32 {
    let m = s.active().unwrap().doc.layer(id).unwrap().mask.clone().unwrap();
    let mut sum = 0.0;
    for yy in y - r..=y + r {
        for xx in x - r..=x + r {
            if (xx - x).pow(2) + (yy - y).pow(2) <= r * r {
                sum += m.surface.sample_channel(xx, yy, 0);
            }
        }
    }
    sum
}

fn new_weight(s: &mut Session, p: Value) -> LayerId {
    LayerId(s.execute(NEW_ID, p).unwrap()["layer"].as_u64().unwrap())
}

#[test]
fn a_new_line_weight_layer_thickens_the_join_and_sits_under_the_line_art() {
    for depth in [8, 16, 32] {
        let (mut s, lines) = inked(depth);
        let weight = new_weight(&mut s, json!({}));
        let d = s.active().unwrap();
        let l = d.doc.layer(weight).unwrap();
        // The line art's colours, as pixels made with the mask.
        assert!(matches!(l.content, LayerContent::Raster(_)), "{depth}");
        assert!(l.line_weight.as_ref().unwrap().color_from_line_art);
        assert_eq!(l.line_weight.as_ref().unwrap().source, lines);
        let c = weight_color(&s, weight, 96, 106);
        assert!(c[0] < 0.02 && c[1] < 0.02 && c[2] < 0.02 && c[3] > 0.99, "{depth}: black like the lines: {c:?}");
        let ids: Vec<LayerId> = d.doc.layers.iter().map(|l| l.id).collect();
        assert_eq!(ids.iter().position(|&i| i == weight).unwrap() + 1, ids.iter().position(|&i| i == lines).unwrap(), "{depth}: just under the line art");
        assert_eq!(d.active_layer, Some(weight));
        // Heavier in the join's corners than along the bar far from it.
        let (join, far) = (added(&s, weight, 96, 106, 6), added(&s, weight, 40, 104, 6));
        assert!(join > 4.0 && join > far * 3.0, "{depth}: join {join} far {far}");
    }
}

#[test]
fn the_mask_follows_edits_to_the_line_art_and_to_the_settings() {
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({}));
    // A second T far from the first: its join gets weight once it is drawn.
    assert!(added(&s, weight, 150, 46, 6) < 0.5);
    ink_rects(&mut s, lines, &[Rect::new(120, 38, 190, 42), Rect::new(148, 40, 152, 80)]);
    assert!(added(&s, weight, 146, 46, 6) > 4.0, "the new join");
    let before = added(&s, weight, 96, 106, 6);
    // No join weight: the first join loses most of it.
    s.execute(SET_ID, json!({"joins": 0.0})).unwrap();
    let after = added(&s, weight, 96, 106, 6);
    assert!(after < before * 0.5, "{before} → {after}");
    // Undo brings it back.
    s.execute("edit.undo", json!({})).unwrap();
    assert!((added(&s, weight, 96, 106, 6) - before).abs() < 0.01);
}

#[test]
fn unlinking_keeps_the_mask_as_it_is() {
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({}));
    s.execute(UNLINK_ID, json!({})).unwrap();
    let l = s.active().unwrap().doc.layer(weight).unwrap().clone();
    assert!(l.line_weight.is_none() && l.mask.is_some());
    let before = added(&s, weight, 146, 46, 6);
    ink_rects(&mut s, lines, &[Rect::new(120, 38, 190, 42), Rect::new(148, 40, 152, 80)]);
    assert_eq!(added(&s, weight, 146, 46, 6), before, "no longer follows the line art");
    assert!(s.execute(SET_ID, json!({"joins": 0.5})).is_err());
}

#[test]
fn a_fill_layer_s_mask_can_be_the_line_art_and_gives_its_colour() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 200, "height": 200, "background": "white"})).unwrap();
    let blue = Color::rgb(0.1, 0.2, 0.6);
    let lines = s
        .edit("lines", |doc, active| {
            let mut l = Layer::new("Lines", LayerContent::Fill(Fill::Solid(blue)));
            let mut m = LayerMask::hide_all();
            m.surface.fill_rect(Rect::new(20, 98, 180, 102), &[1.0]);
            m.surface.fill_rect(Rect::new(98, 100, 102, 180), &[1.0]);
            l.mask = Some(m);
            let id = doc.insert_above(None, l);
            *active = Some(id);
            Ok(id)
        })
        .unwrap();
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    assert!(added(&s, weight, 96, 106, 6) > 4.0);
    let c = weight_color(&s, weight, 96, 106);
    assert!((c[0] - 0.1).abs() < 0.01 && (c[1] - 0.2).abs() < 0.01 && (c[2] - 0.6).abs() < 0.01, "{c:?}");
    // Without the line art's colours: a fill of its colour.
    let own = new_weight(&mut s, json!({"layer": lines.0, "colorFromLineArt": false}));
    assert_eq!(s.active().unwrap().doc.layer(own).unwrap().content, LayerContent::Fill(Fill::Solid(blue)));
}

/// The colour a Line Weight layer shows nearest `(x, y)` where its mask adds weight.
fn weight_color(s: &Session, id: LayerId, x: i32, y: i32) -> [f32; 4] {
    let l = s.active().unwrap().doc.layer(id).unwrap();
    let m = l.mask.as_ref().unwrap();
    let mut best = None;
    for yy in y - 8..=y + 8 {
        for xx in x - 8..=x + 8 {
            let d = (xx - x).pow(2) + (yy - y).pow(2);
            if m.surface.sample_channel(xx, yy, 0) > 0.01 && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, (xx, yy)));
            }
        }
    }
    let (_, (px, py)) = best.expect("weight near the point");
    match &l.content {
        LayerContent::Raster(surf) => surf.rgba(px, py),
        LayerContent::Fill(Fill::Solid(c)) => {
            let [r, g, b] = c.to_rgb();
            [r, g, b, 1.0]
        }
        other => panic!("{other:?}"),
    }
}

/// User request: the weight takes the line art's colour when it changes, and paint on a layer
/// clipped to the line art colours the weight beside the lines it covers, as if clipped to it.
#[test]
fn the_weight_takes_the_line_arts_colour_and_its_clipped_paint() {
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({}));
    let rgb = |c: [f32; 4]| [c[0], c[1], c[2]];
    let near = |c: [f32; 3], want: [f32; 3]| c.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.02);
    // The lines painted red (as with Lock Transparent Pixels): the weight is red too.
    s.edit("red", |doc, _| {
        let surf = doc.layer_mut(lines).unwrap().surface_mut().unwrap();
        for r in [Rect::new(20, 98, 180, 102), Rect::new(98, 100, 102, 180)] {
            surf.fill_rect(r, &[1.0, 0.0, 0.0, 1.0]);
        }
        Ok(())
    })
    .unwrap();
    assert!(near(rgb(weight_color(&s, weight, 96, 106)), [1.0, 0.0, 0.0]), "{:?}", weight_color(&s, weight, 96, 106));
    // Green clipped to the line art over the stem only: the weight beside the stem goes green,
    // along the bar far from it stays red.
    s.execute("layer.select", json!({"layer": lines.0})).unwrap();
    s.execute("layer.new.layer", json!({"name": "Paint"})).unwrap();
    let paint = s.active().unwrap().active_layer.unwrap();
    s.execute("layer.createClippingMask", json!({})).unwrap();
    assert!(s.active().unwrap().doc.layer(paint).unwrap().clipped);
    s.edit("green", |doc, _| {
        doc.layer_mut(paint).unwrap().surface_mut().unwrap().fill_rect(Rect::new(90, 110, 110, 200), &[0.0, 1.0, 0.0, 1.0]);
        Ok(())
    })
    .unwrap();
    assert!(near(rgb(weight_color(&s, weight, 104, 150)), [0.0, 1.0, 0.0]), "beside the stem: {:?}", weight_color(&s, weight, 104, 150));
    assert!(near(rgb(weight_color(&s, weight, 40, 104)), [1.0, 0.0, 0.0]), "along the bar: {:?}", weight_color(&s, weight, 40, 104));
    // Hidden, it colours nothing.
    s.execute("layer.setProps", json!({"layer": paint.0, "visible": false})).unwrap();
    assert!(near(rgb(weight_color(&s, weight, 104, 150)), [1.0, 0.0, 0.0]));
    s.execute("edit.undo", json!({})).unwrap();
    assert!(near(rgb(weight_color(&s, weight, 104, 150)), [0.0, 1.0, 0.0]), "undo");
    // A stroke on the clipped layer recolours the weight while it is drawn.
    assert!(LiveWeight::new(&s.active().unwrap().doc, Some(paint), false).is_some());
    // Off: a fill of the line art's colour; on again: its colours.
    s.execute(SET_ID, json!({"layer": weight.0, "colorFromLineArt": false})).unwrap();
    assert!(matches!(s.active().unwrap().doc.layer(weight).unwrap().content, LayerContent::Fill(Fill::Solid(_))));
    s.execute(SET_ID, json!({"layer": weight.0, "colorFromLineArt": true})).unwrap();
    assert!(near(rgb(weight_color(&s, weight, 104, 150)), [0.0, 1.0, 0.0]));
    assert!(near(rgb(weight_color(&s, weight, 40, 104)), [1.0, 0.0, 0.0]));
}

#[test]
fn the_detection_view_is_a_layer_of_its_own() {
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({}));
    let view = LayerId(s.execute(DETECTION_ID, json!({})).unwrap()["layer"].as_u64().unwrap());
    let d = s.active().unwrap();
    let px = d.doc.layer(view).unwrap().surface().unwrap().rgba(60, 100);
    let green = lw::Class::Line.color().map(|v| f32::from(v) / 255.0);
    assert!(px.iter().zip(green).all(|(a, b)| (a - b).abs() < 0.02), "{px:?}");
    assert!(d.doc.layer(view).unwrap().surface().unwrap().rgba(60, 60)[3] < 0.01, "off the ink");
    assert!(d.doc.layer(weight).is_some() && d.doc.layer(lines).is_some());
}

#[test]
fn bad_params_are_refused_without_a_crash() {
    let (mut s, lines) = inked(8);
    for p in [json!({"strength": -1}), json!({"maxAdd": "lots"}), json!({"wobble": 1}), json!({"joins": f64::NAN}), json!({"grow": "sideways"}), json!({"layer": 999_999})] {
        assert!(s.execute(NEW_ID, p.clone()).is_err(), "{p}");
    }
    // Settings and unlinking need a Line Weight layer.
    assert!(s.execute(SET_ID, json!({"layer": lines.0, "joins": 0.5})).is_err());
    assert!(s.execute(UNLINK_ID, json!({"layer": lines.0})).is_err());
    assert!(s.execute(DETECTION_ID, json!({"layer": lines.0})).is_err());
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    // A Line Weight layer is not line art, not even its own.
    assert!(s.execute(NEW_ID, json!({"layer": weight.0})).is_err());
    assert!(s.execute(SET_ID, json!({"source": weight.0})).is_err());
    assert!(s.execute(SET_ID, json!({"curveSide": 3})).is_err());
    // The line art deleted: the layer keeps its mask and edits still go through.
    let before = added(&s, weight, 96, 106, 6);
    s.execute("layer.delete", json!({"layer": lines.0})).unwrap();
    assert_eq!(added(&s, weight, 96, 106, 6), before);
    s.execute(SET_ID, json!({"joins": 0.2})).unwrap();
}

/// The layer's second mask says how much weight each line gains (user request: masking a Line
/// Weight layer with a soft brush only faded it). Hidden over the bar's left half, the bar there
/// gains nothing and its right half all it did; half-hidden, it gains less, not a fainter copy;
/// and the second mask isn't drawn as the layer's opacity as well.
#[test]
fn the_second_mask_thins_the_weight_instead_of_fading_it() {
    let (mut s, _) = inked(8);
    let weight = new_weight(&mut s, json!({"straight": 1.0}));
    let (left, right) = (added(&s, weight, 50, 105, 4), added(&s, weight, 150, 105, 4));
    assert!(left > 4.0 && right > 4.0, "{left} {right}");
    // How far below the bar the weight reaches (rows with any, summed over columns).
    let below = |s: &Session| {
        let m = s.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
        (40..60).map(|x| (102..120).filter(|&y| m.surface.sample_channel(x, y, 0) > 0.05).count()).sum::<usize>()
    };
    let full = below(&s);
    let paint = |s: &mut Session, value: f32| {
        s.edit("mask", |doc, _| {
            let l = doc.layer_mut(weight).unwrap();
            let mut m = LayerMask::reveal_all();
            m.surface.fill_rect(Rect::new(0, 0, 80, 200), &[value]);
            l.second_mask = Some(m);
            Ok(())
        })
        .unwrap();
    };
    paint(&mut s, 0.0);
    let (l0, r0) = (added(&s, weight, 50, 105, 4), added(&s, weight, 150, 105, 4));
    assert!(l0 < left * 0.05, "hidden: {left} → {l0}");
    assert!((r0 - right).abs() < right * 0.05, "shown: {right} → {r0}");
    let l = s.active().unwrap().doc.layer(weight).unwrap().clone();
    assert!(l.drawn_second_mask().is_none() && !photocraft_compose::masks::has_second_mask(&l), "not drawn as a mask");
    s.execute("edit.undo", json!({})).unwrap();
    paint(&mut s, 0.5);
    let half = added(&s, weight, 50, 105, 4);
    assert!(half > left * 0.25 && half < left * 0.75, "half: {left} → {half}");
    // Thinner, not fainter: the weight reaches less far below the bar.
    assert!(below(&s) < full, "{} rows, at full {full}", below(&s));
}

/// A brush stroke on a Line Weight layer's second mask: while it is drawn the weight under it
/// thins (worked out on a thread and brought in by `poll_weight`), and once it commits from the
/// live pixels the canvas's redraw area holds every pixel of weight that changed, not only the
/// stroke's dabs (user report: the second mask often didn't update after a stroke; the canvas
/// had shown the live stroke and redrew nothing more).
#[test]
fn a_stroke_on_the_second_mask_thins_the_weight_while_drawn_and_redraws_all_of_it_at_the_commit() {
    let (mut s, _) = inked(8);
    let weight = new_weight(&mut s, json!({"straight": 1.0}));
    s.execute(crate::second_mask_cmds::ADD, json!({"layer": weight.0})).unwrap();
    let left = added(&s, weight, 50, 105, 4);
    let before = s.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
    // A thin hard black brush along the bar's left end: the weight it takes off lies beside it.
    let p = json!({"layer": weight.0, "target": "secondMask", "points": [[30.0, 100.0, 1.0], [70.0, 100.0, 1.0]], "size": 5, "hardness": 1.0, "smoothing": 0.0});
    let mut live = crate::brush_cmds::LiveStroke::begin(&s, &p).unwrap();
    let start = std::time::Instant::now();
    while live.weight_busy() && start.elapsed().as_secs() < 30 {
        live.poll_weight();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!live.weight_busy(), "the live weight finished");
    let shown = live.doc.layer(weight).unwrap().mask.clone().unwrap();
    let near = |m: &LayerMask| (46..=54).flat_map(|x| (101..=109).map(move |y| (x, y))).map(|(x, y)| m.surface.sample_channel(x, y, 0)).sum::<f32>();
    assert!(near(&shown) < near(&before) * 0.2, "thinned while drawn: {} → {}", near(&before), near(&shown));
    assert!(!live.weight_shown().is_empty());
    let mut commit = p.clone();
    commit["seed"] = json!(live.seed);
    s.offer_live_stroke(live).unwrap();
    let r = s.execute("paint.stroke", commit).unwrap();
    s.clear_live_stroke();
    assert_eq!(r["fromLive"], true, "the commit took the live pixels");
    assert!(added(&s, weight, 50, 105, 4) < left * 0.2, "thinned at the commit");
    let st = s.active().unwrap();
    let after = st.doc.layer(weight).unwrap().mask.clone().unwrap();
    let redraw = st.last_damage.expect("a bounded redraw");
    let changed: Vec<(i32, i32)> =
        (0..200).flat_map(|y| (0..200).map(move |x| (x, y))).filter(|&(x, y)| (before.surface.sample_channel(x, y, 0) - after.surface.sample_channel(x, y, 0)).abs() > 0.002).collect();
    assert!(!changed.is_empty());
    for &(x, y) in &changed {
        assert!(redraw.contains(x, y) && st.derived_damage.contains(x, y), "weight changed at ({x}, {y}) outside {redraw:?} / {:?}", st.derived_damage);
    }
}

/// The outer outline (user request: an outer outline from a selection of the flats): Set from
/// Selection keeps the flats in an alpha channel and turns the outline on; the bar along their
/// edge gains weight on its outer side only, and the stem leaving it gains some by the bar. A new
/// selection set again replaces the channel, and the weight follows.
#[test]
fn the_outer_outline_goes_round_the_flats_set_from_a_selection() {
    let (mut s, _) = inked(8);
    let weight = new_weight(&mut s, json!({"joins": 0.0, "curves": 0.0, "straight": 0.0}));
    // The bar's ink is rows 98..=101: two rows each side, a pixel off its soft edge.
    let rows = |s: &Session, ys: std::ops::RangeInclusive<i32>| {
        let m = s.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
        ys.flat_map(|y| (58..=62).map(move |x| (x, y))).map(|(x, y)| m.surface.sample_channel(x, y, 0)).sum::<f32>()
    };
    let above = |s: &Session| rows(s, 95..=96);
    let below = |s: &Session| rows(s, 103..=104);
    let stem = |s: &Session| added(s, weight, 96, 110, 1) + added(s, weight, 104, 110, 1);
    assert!(above(&s) < 0.1 && below(&s) < 0.1, "nothing without the outline");
    assert!(s.execute(OUTLINE_ID, json!({"layer": weight.0})).is_err(), "no selection, no outline");
    // The flats: under the bar, down to the stem's end.
    s.execute("select.rect", json!({"x": 20, "y": 100, "width": 160, "height": 80})).unwrap();
    let r = s.execute(OUTLINE_ID, json!({"layer": weight.0})).unwrap();
    let name = r["channel"].as_str().unwrap().to_string();
    let st = s.active().unwrap();
    assert!(st.doc.channels.iter().any(|c| c.name == name), "kept in an alpha channel");
    let lw = st.doc.layer(weight).unwrap().line_weight.clone().unwrap();
    assert_eq!(lw.outline_area.as_deref(), Some(name.as_str()));
    assert!(lw.outline > 0.0, "turned on");
    assert!(above(&s) > 5.0, "the bar's outer side: {}", above(&s));
    assert!(below(&s) < 0.3, "its inner side: {}", below(&s));
    assert!(stem(&s) > 0.5, "the stem leaving the outline, by it: {}", stem(&s));
    // The flats above the bar instead: the outline moves to the bar's underside.
    s.execute("select.rect", json!({"x": 20, "y": 20, "width": 160, "height": 80})).unwrap();
    s.execute(OUTLINE_ID, json!({"layer": weight.0})).unwrap();
    assert_eq!(s.active().unwrap().doc.channels.len(), 1, "the same channel, set again");
    assert!(below(&s) > 5.0 && above(&s) < 0.3, "now under it: above {} below {}", above(&s), below(&s));
    // The stem now leaves the outline outward, out of the flats: it stays as drawn.
    assert!(stem(&s) < 0.1, "a line leaving the outline outward: {}", stem(&s));
    // Switched off: no outline, the area kept; back on, as it was.
    s.execute(SET_ID, json!({"layer": weight.0, "outlineEnabled": false})).unwrap();
    assert!(above(&s) < 0.1 && below(&s) < 0.1, "switched off: above {} below {}", above(&s), below(&s));
    assert!(s.active().unwrap().doc.layer(weight).unwrap().line_weight.as_ref().unwrap().outline_area.is_some(), "the area kept");
    s.execute(SET_ID, json!({"layer": weight.0, "outlineEnabled": true})).unwrap();
    assert!(below(&s) > 5.0, "back on: {}", below(&s));
    // Heavier away from the light: lit from below, the underside's outline thins.
    let full = below(&s);
    s.execute(SET_ID, json!({"layer": weight.0, "outlineLight": -90.0, "outlineShade": 0.8})).unwrap();
    assert!(below(&s) < full * 0.6, "lit from below: {} (was {full})", below(&s));
    assert!(s.execute(SET_ID, json!({"layer": weight.0, "outlineShade": 2.0})).is_err(), "out of range");
    // Removed: no outline.
    s.execute(SET_ID, json!({"layer": weight.0, "outlineArea": null})).unwrap();
    assert!(above(&s) < 0.1 && below(&s) < 0.1, "removed");
}

/// User report: line art and its Line Weight copied into another document (or duplicated, or
/// copied and pasted, or in a duplicated group) come with the weight linked to the copy of the
/// line art, so the copy's settings save (they "could not be written": the weight still named
/// the original line art, not in that document).
#[test]
fn copied_with_its_line_art_the_weight_follows_the_copy() {
    let source_of = |s: &Session, l: LayerId| s.active().unwrap().doc.layer(l).unwrap().line_weight.as_ref().unwrap().source;
    let name_of = |s: &Session, l: LayerId| s.active().unwrap().doc.layer(l).unwrap().name.clone();
    let weighted_copies = |s: &Session| -> Vec<(LayerId, LayerId)> {
        s.active().unwrap().doc.walk().into_iter().filter_map(|(_, _, l)| l.line_weight.as_ref().map(|w| (l.id, w.source))).collect()
    };
    // Into another document.
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    s.active_mut().unwrap().selected_layers = vec![lines, weight];
    s.execute("file.new", json!({"width": 200, "height": 200})).unwrap();
    s.execute("layer.copyToDocument", json!({"source": 0, "document": 1})).unwrap();
    let [(w, src)] = weighted_copies(&s)[..] else { panic!("one weight: {:?}", weighted_copies(&s)) };
    assert_ne!(src, lines, "not the original");
    assert_eq!(name_of(&s, src), "Lines", "the copy of the line art in this document");
    let warnings = photocraft_io::export(&s.active().unwrap().doc, "psd", &Default::default()).unwrap().warnings;
    assert!(!warnings.iter().any(|m| m.contains("Line Weight settings")), "{warnings:?}");
    assert_eq!(source_of(&s, w), src);
    // Duplicated together in the same document.
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    s.active_mut().unwrap().selected_layers = vec![lines, weight];
    s.execute("layer.duplicate", json!({})).unwrap();
    let pairs = weighted_copies(&s);
    assert_eq!(pairs.len(), 2);
    assert!(pairs.iter().any(|(w, src)| *w != weight && *src != lines), "the copy follows the copied line art: {pairs:?}");
    // A group duplicated: its weight follows the group's copy of the line art.
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    s.active_mut().unwrap().selected_layers = vec![lines, weight];
    s.execute("layer.groupLayers", json!({})).unwrap();
    let group = s.active().unwrap().active_layer.unwrap();
    let doc = &s.active().unwrap().doc;
    let copy = doc.layer(group).unwrap().duplicate();
    let copied_lines = copy.children().unwrap().iter().find(|l| l.name == "Lines").unwrap().id;
    let copied_weight = copy.children().unwrap().iter().find(|l| l.line_weight.is_some()).unwrap();
    assert_eq!(copied_weight.line_weight.as_ref().unwrap().source, copied_lines);
    // The weight alone keeps its link to the line art it was copied from.
    let (mut s, lines) = inked(8);
    let weight = new_weight(&mut s, json!({"layer": lines.0}));
    s.active_mut().unwrap().selected_layers = vec![weight];
    s.execute("layer.duplicate", json!({})).unwrap();
    assert!(weighted_copies(&s).iter().all(|(_, src)| *src == lines));
}
