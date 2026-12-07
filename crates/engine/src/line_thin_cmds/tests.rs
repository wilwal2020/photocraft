use super::*;

/// A 200 × 200 document: a white Background and "Lines", a T of 8 px black strokes (a bar along
/// y = 100 and a stem down from it at x = 100), which is active.
fn inked() -> (Session, LayerId) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 200, "height": 200, "background": "white"})).unwrap();
    s.execute("layer.new.layer", json!({"name": "Lines"})).unwrap();
    let lines = s.active().unwrap().active_layer.unwrap();
    s.edit("ink", |doc, _| {
        let surf = doc.layer_mut(lines).unwrap().surface_mut().unwrap();
        for r in [Rect::new(20, 96, 180, 104), Rect::new(96, 100, 104, 180)] {
            surf.fill_rect(r, &[0.0, 0.0, 0.0, 1.0]);
        }
        Ok(())
    })
    .unwrap();
    (s, lines)
}

/// The ink the page shows down column `x` between `y0` and `y1` (darkness summed: a line's
/// width there).
fn shown_width(s: &Session, x: i32, y0: i32, y1: i32) -> f32 {
    let doc = &s.active().unwrap().doc;
    let buf = photocraft_compose::render(doc, Rect::new(x, y0, x + 1, y1));
    buf.px.iter().map(|p| 1.0 - (p[0] + p[1] + p[2]) / 3.0).sum()
}

fn new_thin(s: &mut Session, p: Value) -> LayerId {
    LayerId(s.execute(NEW_ID, p).unwrap()["layer"].as_u64().unwrap())
}

#[test]
fn a_new_line_thinning_layer_clips_above_the_line_art_and_thins_what_shows() {
    let (mut s, lines) = inked();
    let before = shown_width(&s, 40, 80, 120);
    let thin = new_thin(&mut s, json!({"amount": 4.0, "endTaper": 0.0}));
    let d = s.active().unwrap();
    let l = d.doc.layer(thin).unwrap();
    assert!(l.clipped, "clipped to the line art");
    assert_eq!(l.line_thin.as_ref().unwrap().source, lines);
    let ids: Vec<LayerId> = d.doc.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids.iter().position(|&i| i == thin).unwrap(), ids.iter().position(|&i| i == lines).unwrap() + 1, "just above the line art");
    let after = shown_width(&s, 40, 80, 120);
    assert!((before - after - 4.0).abs() < 1.0, "width {before} → {after}");
    // The line art's own pixels are as drawn.
    let px = d.doc.layer(lines).unwrap().surface().unwrap().read_region(Rect::new(40, 96, 41, 104));
    assert!(px.as_chunks::<4>().0.iter().all(|p| p[3] > 0.99));
    // Hidden, it takes nothing.
    let mut doc = (*s.active().unwrap().doc).clone();
    doc.layer_mut(thin).unwrap().visible = false;
    let buf = photocraft_compose::render(&doc, Rect::new(40, 80, 41, 120));
    let hidden: f32 = buf.px.iter().map(|p| 1.0 - (p[0] + p[1] + p[2]) / 3.0).sum();
    assert!((hidden - before).abs() < 0.01);
}

#[test]
fn the_thinning_follows_the_line_art_and_its_settings() {
    let (mut s, lines) = inked();
    new_thin(&mut s, json!({"amount": 4.0, "endTaper": 0.0}));
    // A new stroke far from the T is thinned once drawn.
    s.edit("ink", |doc, _| {
        doc.layer_mut(lines).unwrap().surface_mut().unwrap().fill_rect(Rect::new(20, 30, 180, 38), &[0.0, 0.0, 0.0, 1.0]);
        Ok(())
    })
    .unwrap();
    let new_line = shown_width(&s, 60, 20, 50);
    assert!((new_line - 4.0).abs() < 1.0, "{new_line}");
    s.execute(SET_ID, json!({"amount": 0.0})).unwrap();
    assert!((shown_width(&s, 60, 20, 50) - 8.0).abs() < 0.5);
    s.execute("edit.undo", json!({})).unwrap();
    assert!((shown_width(&s, 60, 20, 50) - new_line).abs() < 0.01);
}

#[test]
fn line_weight_works_from_the_thinned_line_art() {
    let (mut s, lines) = inked();
    s.execute(crate::line_weight_cmds::NEW_ID, json!({"layer": lines.0})).unwrap();
    let weight = s.active().unwrap().active_layer.unwrap();
    let mask_sum = |s: &Session| {
        let m = s.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
        let mut v = Vec::new();
        m.values_into(Rect::new(0, 0, 200, 200), &mut v);
        v.iter().sum::<f32>()
    };
    let unthinned = mask_sum(&s);
    s.execute("layer.select", json!({"layer": lines.0, "mode": "replace"})).unwrap();
    let thin = new_thin(&mut s, json!({"amount": 4.0}));
    let thinned = mask_sum(&s);
    // The weight is worked out again from thinner lines (it adds at most ¾ of a line's width, so
    // thinner lines take less).
    assert!((thinned - unthinned).abs() > 1.0, "{unthinned} → {thinned}");
    // Deleted, the thinning no longer feeds it.
    s.execute("layer.delete", json!({"layer": thin.0})).unwrap();
    assert!((mask_sum(&s) - unthinned).abs() < 1.0);
}

#[test]
fn clipped_line_art_and_line_work_are_refused() {
    let (mut s, lines) = inked();
    let thin = new_thin(&mut s, json!({"layer": lines.0}));
    assert!(s.execute(NEW_ID, json!({"layer": thin.0})).is_err(), "a Line Thinning layer");
    s.execute("layer.new.layer", json!({"name": "Clipped"})).unwrap();
    let clipped = s.active().unwrap().active_layer.unwrap();
    s.edit("clip", |doc, _| {
        doc.layer_mut(clipped).unwrap().clipped = true;
        Ok(())
    })
    .unwrap();
    assert!(s.execute(NEW_ID, json!({"layer": clipped.0})).is_err(), "clipped line art");
}

#[test]
fn settings_out_of_range_are_refused() {
    let (mut s, _) = inked();
    new_thin(&mut s, json!({}));
    assert!(s.execute(SET_ID, json!({"curve": 2.0})).is_err());
    assert!(s.execute(SET_ID, json!({"nonsense": 1})).is_err());
    assert!(s.execute(SET_ID, json!({"endThin": 1.0})).is_ok());
}
