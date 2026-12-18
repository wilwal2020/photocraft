use super::*;

/// The page in two colours: red left of the middle, blue right of it.
fn two(page: Vec<f32>, (w, h): (u32, u32), _: bool, _: &str, _: &Interrupt) -> std::result::Result<Flats, MlError> {
    assert_eq!(page.len(), 3 * (w * h) as usize);
    assert!(page.iter().all(|v| *v < 0.05 || *v > 0.95), "only the lines on white are sent");
    let rgb = (0..w * h).flat_map(|k| if k % w < w / 2 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] }).collect();
    Ok(Flats { rgb, size: (w as usize, h as usize), scale: 1.0, dx: 0.0, dy: 0.0 })
}

fn make(s: &mut Session, p: Value) -> Result<Value> {
    make_with(s, &p, Box::new(two))
}

fn line(s: &mut Session) {
    s.execute("select.rect", json!({"x": 48, "y": 0, "width": 4, "height": 80})).unwrap();
    s.execute("edit.fill", json!({"contents": "color", "color": "#000000"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
}

fn px(s: &Session, x: i32, y: i32) -> [u8; 3] {
    let p = photocraft_compose::render(&s.active().unwrap().doc, Rect::new(x, y, x + 1, y + 1)).px[0];
    [0, 1, 2].map(|c| (p[c] * 255.0).round() as u8)
}

fn names(s: &Session) -> Vec<String> {
    s.active().unwrap().doc.layers.iter().map(|l| l.name.clone()).collect()
}

#[test]
fn a_page_gets_a_group_with_a_masked_fill_per_colour_beneath_it_in_one_step() {
    for depth in [8, 16] {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 100, "height": 80, "background": "white", "depth": depth})).unwrap();
        line(&mut s);
        let before = s.active().unwrap().doc.clone();
        let r = make(&mut s, json!({})).unwrap();
        assert_eq!(r["colors"], 2);
        let doc = s.active().unwrap().doc.clone();
        assert_eq!(doc.layers.len(), 2);
        assert_eq!((doc.layers[0].name.as_str(), doc.layers[1].blend), (GROUP, BlendMode::Multiply));
        assert!(!doc.is_background(doc.layers[1].id));
        for g in doc.layers[0].children().unwrap() {
            let [fill] = g.children().unwrap() else { panic!("one layer per group") };
            assert!(g.blend == BlendMode::PassThrough && g.mask.is_none());
            assert!(matches!(fill.content, LayerContent::Fill(Fill::Solid(_))));
            assert_eq!(fill.mask.as_ref().unwrap().surface.format().sample, doc.depth);
        }
        assert_eq!((px(&s, 10, 40), px(&s, 90, 40), px(&s, 50, 40)), ([255, 0, 0], [0, 0, 255], [0, 0, 0]));
        s.execute("edit.undo", json!({})).unwrap();
        let after = s.active().unwrap().doc.clone();
        assert_eq!((after.layers.len(), after.layers[0].blend, after.is_background(after.layers[0].id)), (1, before.layers[0].blend, true));
    }
}

/// User request, 2026-12-11: a second look at the first picture. With `review` it is asked with the
/// page and the first answer, and its picture is the one used; failing, the first one is.
#[test]
fn a_second_look_corrects_the_first_picture() {
    let new = || {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
        line(&mut s);
        s
    };
    // The second look paints the right half green.
    let look = |page: Vec<f32>, (w, h): (u32, u32), first: &Flats, _: bool, _: &str, _: &Interrupt| {
        assert_eq!(page.len(), 3 * (w * h) as usize);
        assert_eq!(first.rgb[0..3], [1.0, 0.0, 0.0]);
        let rgb = (0..w * h).flat_map(|k| if k % w < w / 2 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }).collect();
        Ok(Flats { rgb, size: (w as usize, h as usize), scale: 1.0, dx: 0.0, dy: 0.0 })
    };
    let mut s = new();
    make_reviewed(&mut s, &json!({"review": true}), Box::new(two), Box::new(look)).unwrap();
    assert_eq!(px(&s, 90, 40), [0, 255, 0]);
    let mut s = new();
    make_reviewed(&mut s, &json!({}), Box::new(two), Box::new(|_, _, _, _, _, _| panic!("not asked"))).unwrap();
    assert_eq!(px(&s, 90, 40), [0, 0, 255]);
    let mut s = new();
    make_reviewed(&mut s, &json!({"review": true}), Box::new(two), Box::new(|_, _, _, _, _, _| Err(MlError::Inference("busy".into())))).unwrap();
    assert_eq!(px(&s, 90, 40), [0, 0, 255], "the first picture when the second look fails");
    let mut s = new();
    let cancelled = make_reviewed(&mut s, &json!({"review": true}), Box::new(two), Box::new(|_, _, _, _, _, _| Err(MlError::Cancelled)));
    assert!(matches!(cancelled, Err(EngineError::Cancelled)));
    assert!(make_reviewed(&mut new(), &json!({"review": "yes"}), Box::new(two), Box::new(look)).is_err());
}

/// User request, 2026-12-11: keep the one layer with all the colours, before they become groups.
#[test]
fn all_the_colours_can_be_kept_on_one_layer_too() {
    for depth in [8, 32] {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 100, "height": 80, "background": "white", "depth": depth})).unwrap();
        line(&mut s);
        let shown = |s: &Session| [10, 50, 90].map(|x| px(s, x, 40));
        make(&mut s, json!({})).unwrap();
        let without = shown(&s);
        s.execute("edit.undo", json!({})).unwrap();
        make(&mut s, json!({"keepLayer": true})).unwrap();
        let doc = s.active().unwrap().doc.clone();
        let kids = doc.layers[0].children().unwrap();
        assert_eq!(kids.len(), 3, "the layer and a group per colour");
        assert_eq!(kids[0].name, ONE_LAYER);
        assert!(!kids[0].visible, "hidden");
        assert_eq!(shown(&s), without, "the page looks the same");
        // The model's own picture (red left of x 50, blue from it), also under the line, where
        // the flats meet halfway.
        let LayerContent::Raster(surface) = &kids[0].content else { panic!("a pixel layer") };
        let mut v = Vec::new();
        surface.read_region_into(Rect::new(0, 40, 100, 41), &mut v);
        let at = |x: usize| {
            let p = &v[4 * x..4 * x + 4];
            let p = if depth == 32 { [linear_to_srgb(p[0]), linear_to_srgb(p[1]), linear_to_srgb(p[2]), p[3]] } else { [p[0], p[1], p[2], p[3]] };
            p.map(|c| (c * 255.0).round() as u8)
        };
        assert_eq!([at(10), at(49), at(50), at(90)], [[255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]], "depth {depth}");
    }
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    line(&mut s);
    assert!(make(&mut s, json!({"keepLayer": 1})).is_err());
}

#[test]
fn lines_on_their_own_layer_stay_as_they_are_and_a_second_run_replaces_the_first() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    s.execute("layer.new.layer", json!({})).unwrap();
    line(&mut s);
    make(&mut s, json!({})).unwrap();
    assert_eq!(names(&s), ["Background", GROUP, "Layer 1"]);
    assert_eq!(s.active().unwrap().doc.layers[2].blend, BlendMode::Normal);
    assert_eq!(px(&s, 10, 40), [255, 0, 0]);
    make(&mut s, json!({"colors": "natural"})).unwrap();
    let doc = &s.active().unwrap().doc;
    assert_eq!(doc.layers.iter().map(|l| l.visible).collect::<Vec<_>>(), [true, false, true, true], "{:?}", names(&s));
    // Lines on transparency: the flats go to the bottom.
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "transparent"})).unwrap();
    line(&mut s);
    make(&mut s, json!({})).unwrap();
    assert_eq!(names(&s)[0], GROUP);
}

#[test]
fn a_selection_limits_it_and_nothing_to_colour_is_refused_before_asking() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    let e = make_with(&mut s, &json!({}), Box::new(|_, _, _, _, _| panic!("asked"))).unwrap_err().to_string();
    assert!(e.contains("no line art"), "{e}");
    line(&mut s);
    assert!(make(&mut s, json!({"colors": "loud"})).is_err());
    let gone = make_with(&mut s, &json!({}), Box::new(|_, _, _, _, _| Err(MlError::Inference("no credit".into()))));
    assert!(gone.unwrap_err().to_string().contains("no credit"));
    assert_eq!(names(&s), ["Background"]);
    s.execute("select.rect", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
    make(&mut s, json!({})).unwrap();
    assert_eq!((px(&s, 25, 40), px(&s, 75, 40), px(&s, 5, 40)), ([255, 0, 0], [0, 0, 255], [255, 255, 255]));
}

/// Saved answers of the model on real pages, `PHOTOCRAFT_FLATS=page|answer|natural?|out.psd;…`.
#[test]
#[ignore = "needs pages and saved answers"]
fn saved_answers_on_pages() {
    for job in std::env::var("PHOTOCRAFT_FLATS").unwrap().split(';') {
        let [page, answer, colors, out] = job.split('|').collect::<Vec<_>>()[..] else { panic!("{job}") };
        let mut s = Session::new();
        s.add_document(photocraft_io::import(page, &std::fs::read(page).unwrap()).unwrap().document, None);
        let bytes = std::fs::read(answer).unwrap();
        let t = std::time::Instant::now();
        let r = make_with(&mut s, &json!({"colors": colors}), Box::new(move |_, size, _, _, _| photocraft_ml::gemini::flats::saved_flats(&bytes, size))).unwrap();
        eprintln!("{out}: {r} in {:.1} s", t.elapsed().as_secs_f32());
        let saved = photocraft_io::export(&s.active().unwrap().doc, out, &Default::default()).unwrap();
        std::fs::write(out, saved.bytes).unwrap();
    }
}

#[test]
fn selected_flats_merge_into_the_bottom_one() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    line(&mut s);
    make(&mut s, json!({})).unwrap();
    let doc = s.active().unwrap().doc.clone();
    let groups: Vec<u64> = doc.layers[0].children().unwrap().iter().map(|g| g.id.0).collect();
    assert_eq!(groups.len(), 2);
    let select = |s: &mut Session, ids: &[u64]| {
        let d = s.active_mut().unwrap();
        d.selected_layers = ids.iter().map(|i| photocraft_doc::LayerId(*i)).collect();
        d.active_layer = d.selected_layers.first().copied();
    };
    select(&mut s, &groups[..1]);
    assert!(s.execute(MERGE_FLAT_COLORS, json!({})).is_err(), "one isn't enough");
    select(&mut s, &[groups[1], groups[0]]);
    let r = s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    assert_eq!((r["layer"].as_u64(), r["merged"].as_u64()), (Some(groups[0]), Some(2)));
    let doc = s.active().unwrap().doc.clone();
    assert_eq!(doc.layers[0].children().unwrap().len(), 1);
    // The bottom one's colour, everywhere both were.
    let bottom = px(&s, 10, 40);
    assert_eq!(px(&s, 90, 40), bottom);
    assert_eq!(s.active().unwrap().active_layer.map(|l| l.0), Some(groups[0]));
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers[0].children().unwrap().len(), 2);
    // The Color Fill layers selected, not their groups (user request, 2026-12-10: Ctrl+Shift-
    // clicking on the canvas selects them): the same merge.
    let doc = s.active().unwrap().doc.clone();
    let fills: Vec<u64> = doc.layers[0].children().unwrap().iter().map(|g| g.children().unwrap().iter().find(|c| !c.clipped).unwrap().id.0).collect();
    select(&mut s, &[fills[1], fills[0]]);
    let r = s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    assert_eq!((r["layer"].as_u64(), r["merged"].as_u64()), (Some(groups[0]), Some(2)));
    assert_eq!(s.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    assert_eq!(px(&s, 90, 40), bottom);
}

/// User request, 2026-12-11: with a selection on the canvas only the selected part of the flats
/// above joins the bottom one; a flat with nothing left goes.
#[test]
fn a_selection_merges_only_its_part() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    line(&mut s);
    make(&mut s, json!({})).unwrap();
    let groups: Vec<u64> = s.active().unwrap().doc.layers[0].children().unwrap().iter().map(|g| g.id.0).collect();
    let (bottom, top) = (px(&s, 10, 40), px(&s, 90, 40));
    assert_ne!(bottom, top);
    let select = |s: &mut Session| {
        let d = s.active_mut().unwrap();
        d.selected_layers = groups.iter().map(|i| photocraft_doc::LayerId(*i)).collect();
        d.active_layer = d.selected_layers.first().copied();
    };
    // The top right quarter of the right-hand flat.
    s.execute("select.rect", json!({"x": 60, "y": 0, "width": 40, "height": 40})).unwrap();
    select(&mut s);
    let r = s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    assert_eq!(r["removed"], 0);
    assert_eq!(s.active().unwrap().doc.layers[0].children().unwrap().len(), 2);
    assert_eq!((px(&s, 90, 20), px(&s, 90, 60), px(&s, 10, 40)), (bottom, top, bottom));
    // At the edge of the selection they meet, smoothly, with no paper between them.
    for y in 36..44 {
        let [r, g, b] = px(&s, 90, y);
        assert!(u16::from(r) + u16::from(b) >= 250 && g < 5, "{y}: {:?}", [r, g, b]);
    }
    s.execute("edit.undo", json!({})).unwrap();
    // A selection over all of the top flat: it goes, as in a merge without one.
    s.execute("select.rect", json!({"x": 40, "y": 0, "width": 60, "height": 80})).unwrap();
    select(&mut s);
    let r = s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    assert_eq!(r["removed"], 1);
    assert_eq!(s.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    assert_eq!(px(&s, 90, 60), bottom);
    s.execute("edit.undo", json!({})).unwrap();
    // User report: a part of the bottom flat selected, to be the colour of the one above it,
    // which the selection leaves out: it takes that colour; the rest of the bottom one stays.
    s.execute("select.rect", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    select(&mut s);
    let r = s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    assert_eq!((r["layer"].as_u64(), r["removed"].as_u64()), (Some(groups[1]), Some(0)));
    assert_eq!((px(&s, 10, 10), px(&s, 10, 60), px(&s, 90, 60)), (top, bottom, top));
}

/// Red on the left, blue on the right with a green square in it.
fn three(_: Vec<f32>, (w, h): (u32, u32), _: bool, _: &str, _: &Interrupt) -> std::result::Result<Flats, MlError> {
    let rgb = (0..w * h)
        .flat_map(|k| {
            let (x, y) = (k % w, k / w);
            if x < w / 2 { [1.0, 0.0, 0.0] } else if (70..90).contains(&x) && (30..50).contains(&y) { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] }
        })
        .collect();
    Ok(Flats { rgb, size: (w as usize, h as usize), scale: 1.0, dx: 0.0, dy: 0.0 })
}

#[test]
fn a_flat_between_the_merged_ones_does_not_cover_what_moved_down() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    line(&mut s);
    make_with(&mut s, &json!({}), Box::new(three)).unwrap();
    let (red, green, blue) = ([255, 0, 0], [0, 255, 0], [0, 0, 255]);
    assert_eq!((px(&s, 10, 40), px(&s, 60, 40), px(&s, 80, 40)), (red, blue, green));
    let doc = s.active().unwrap().doc.clone();
    let groups: Vec<u64> = doc.layers[0].children().unwrap().iter().map(|g| g.id.0).collect();
    assert_eq!(groups.len(), 3, "red at the bottom, blue, green on top");
    {
        let d = s.active_mut().unwrap();
        d.selected_layers = vec![photocraft_doc::LayerId(groups[0]), photocraft_doc::LayerId(groups[2])];
        d.active_layer = Some(photocraft_doc::LayerId(groups[0]));
    }
    s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
    // The square is red now, not the blue that reached under it.
    assert_eq!((px(&s, 10, 40), px(&s, 60, 40), px(&s, 80, 40), px(&s, 73, 33)), (red, blue, red, red));
    assert_eq!(s.active().unwrap().doc.layers[0].children().unwrap().len(), 2);
    // Erasing the blue shows red under it, as before.
    let doc = s.active().unwrap().doc.clone();
    let blue_fill = doc.layers[0].children().unwrap()[1].children().unwrap()[0].mask.as_ref().unwrap();
    let mut v = Vec::new();
    blue_fill.surface.read_region_into(Rect::new(60, 10, 61, 11), &mut v);
    assert!(v[0] > 0.9);
    let red_fill = doc.layers[0].children().unwrap()[0].children().unwrap()[0].mask.as_ref().unwrap();
    red_fill.surface.read_region_into(Rect::new(60, 10, 61, 11), &mut v);
    assert!(v[0] > 0.9, "red reaches under blue");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(px(&s, 80, 40), green);
}

#[test]
fn a_flat_reaches_under_others_only_as_far_as_asked_and_merging_keeps_that() {
    let mask_at = |s: &Session, g: usize, x: i32, y: i32| {
        let doc = &s.active().unwrap().doc;
        let m = doc.layers[0].children().unwrap()[g].children().unwrap()[0].mask.as_ref().unwrap();
        let mut v = Vec::new();
        m.surface.read_region_into(Rect::new(x, y, x + 1, y + 1), &mut v);
        v[0]
    };
    for (reach, far) in [(json!(1000), true), (json!(5), false)] {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
        line(&mut s);
        make_with(&mut s, &json!({"reach": reach}), Box::new(three)).unwrap();
        // Red (the bottom) under blue: right past their border always, far from it only with the long reach.
        assert!(mask_at(&s, 0, 53, 10) > 0.9, "reach {reach}");
        assert_eq!(mask_at(&s, 0, 95, 10) > 0.9, far, "reach {reach}");
        let groups: Vec<u64> = s.active().unwrap().doc.layers[0].children().unwrap().iter().map(|g| g.id.0).collect();
        {
            let d = s.active_mut().unwrap();
            d.selected_layers = vec![photocraft_doc::LayerId(groups[1]), photocraft_doc::LayerId(groups[2])];
            d.active_layer = Some(photocraft_doc::LayerId(groups[1]));
        }
        s.execute(MERGE_FLAT_COLORS, json!({})).unwrap();
        assert_eq!(mask_at(&s, 0, 95, 10) > 0.9, far, "after merging, reach {reach}");
    }
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    line(&mut s);
    assert!(make_with(&mut s, &json!({"reach": -1}), Box::new(three)).is_err());
}
