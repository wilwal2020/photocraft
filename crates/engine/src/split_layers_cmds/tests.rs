use super::*;

/// A grey square with a 2 px black outline at 30..60 × 20..50 on white.
fn page(s: &mut Session) {
    s.execute("select.rect", json!({"x": 30, "y": 20, "width": 30, "height": 30})).unwrap();
    s.execute("edit.fill", json!({"contents": "color", "color": "#000000"})).unwrap();
    s.execute("select.rect", json!({"x": 32, "y": 22, "width": 26, "height": 26})).unwrap();
    s.execute("edit.fill", json!({"contents": "color", "color": "#808080"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
}

/// The model's map: blue, with the square red but 3 px too far right and 2 px too high.
fn map(page: Vec<f32>, (w, h): (u32, u32), extra: &str, _: &Interrupt) -> std::result::Result<Flats, MlError> {
    assert_eq!(page.len(), 3 * (w * h) as usize);
    assert_eq!(extra, "the box");
    let rgb = (0..w * h)
        .flat_map(|k| if (33..63).contains(&(k % w)) && (18..48).contains(&(k / w)) { [0.95, 0.05, 0.0] } else { [0.0, 0.05, 0.95] })
        .collect();
    Ok(Flats { rgb, size: (w as usize, h as usize), scale: 1.0, dx: 0.0, dy: 0.0 })
}

/// Only background.
fn empty(_: Vec<f32>, (w, h): (u32, u32), _: &str, _: &Interrupt) -> std::result::Result<Flats, MlError> {
    Ok(Flats { rgb: [0.0, 0.0, 1.0].repeat((w * h) as usize), size: (w as usize, h as usize), scale: 1.0, dx: 0.0, dy: 0.0 })
}

/// What is behind: the hole (which covers the square and its outline) light blue.
fn behind(req: &Request, _: &mut dyn FnMut(Rect) -> Vec<f32>, _: &Interrupt) -> std::result::Result<Vec<f32>, MlError> {
    let w = req.window.width() as usize;
    for (x, y) in [(30, 20), (59, 49), (45, 35)] {
        assert!(req.hole[y * w + x], "{x}, {y} is filled behind");
    }
    assert!(!req.hole[5 * w + 5]);
    let mut out = req.pixels.to_vec();
    for (px, h) in out.chunks_exact_mut(req.ch).zip(req.hole) {
        if *h {
            px[..3].copy_from_slice(&[0.6, 0.8, 1.0]);
        }
    }
    Ok(out)
}

fn no_layers(_: Vec<f32>, _: (u32, u32), _: &str, _: &Interrupt) -> std::result::Result<Decomposed, MlError> {
    panic!("the map was asked for")
}

/// With the map (`method` "map" unless the params say otherwise).
type Asker = fn(Vec<f32>, (u32, u32), &str, &Interrupt) -> std::result::Result<Flats, MlError>;

fn split(s: &mut Session, mut p: Value, ask: Asker) -> Result<Value> {
    if p.get("method").is_none() {
        p["method"] = json!("map");
    }
    split_with(s, &p, Ask { map: Box::new(ask), fill: Box::new(behind), layers: Box::new(no_layers) })
}

fn px(doc: &photocraft_doc::Document, x: i32, y: i32) -> [u8; 3] {
    let p = photocraft_compose::render(doc, Rect::new(x, y, x + 1, y + 1)).px[0];
    [0, 1, 2].map(|c| (p[c] * 255.0).round() as u8)
}

#[test]
fn a_figure_comes_off_its_background_which_is_filled_behind_it_in_one_step() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    page(&mut s);
    let before = s.active().unwrap().doc.clone();
    let r = split(&mut s, json!({"prompt": " the box "}), map).unwrap();
    assert_eq!((r["layers"].as_u64(), r["device"].as_str()), (Some(1), Some("Google")));
    let doc = s.active().unwrap().doc.clone();
    assert_eq!(doc.layers.len(), 2);
    assert!(!doc.layers[0].visible, "the original is hidden");
    let group = &doc.layers[1];
    assert_eq!(group.name, "Split Layers");
    let children = group.children().unwrap();
    assert_eq!(children.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Background", "Figure"]);
    assert!(children[0].mask.is_none() && children[1].mask.is_some());
    // The picture looks as it did: the figure keeps its whole outline, the paper around it stays.
    for (x, y) in [(45, 35), (30, 20), (31, 49), (59, 30), (5, 5), (62, 18), (70, 40)] {
        let (a, b) = (px(&doc, x, y), px(&before, x, y));
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "at {x}, {y}: {a:?} {b:?}");
    }
    // Without the figure, the background shows what is behind it.
    let mut bare = (*doc).clone();
    if let Some(c) = bare.layers[1].children_mut() {
        c[1].visible = false;
    }
    assert_eq!(px(&bare, 45, 35), [153, 204, 255]);
    assert_eq!(px(&bare, 5, 5), [255, 255, 255]);
    // One undo step.
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
    assert!(s.active().unwrap().doc.layers[0].visible);
}

#[test]
fn nothing_in_front_bad_params_and_other_modes_are_errors() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 60, "height": 40, "background": "white"})).unwrap();
    let e = split(&mut s, json!({}), empty).unwrap_err().to_string();
    assert!(e.contains("found nothing"), "{e}");
    assert!(split(&mut s, json!({"fillBehind": 1}), map).is_err());
    assert!(split(&mut s, json!({"method": "magic"}), map).is_err());
    assert_eq!(s.active().unwrap().doc.layers.len(), 1);
    let mut g = Session::new();
    g.execute("file.new", json!({"width": 60, "height": 40, "mode": "grayscale"})).unwrap();
    assert!(split(&mut g, json!({}), map).unwrap_err().to_string().contains("RGB"));
}

#[test]
fn without_filling_behind_only_the_map_is_asked_for() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    page(&mut s);
    let r = split_with(
        &mut s,
        &json!({"prompt": "the box", "fillBehind": false, "method": "map"}),
        Ask { map: Box::new(map), fill: Box::new(|_, _, _| panic!("no fill")), layers: Box::new(no_layers) },
    )
    .unwrap();
    assert_eq!(r["layers"], 1);
    let doc = s.active().unwrap().doc.clone();
    let mut bare = (*doc).clone();
    if let Some(c) = bare.layers[1].children_mut() {
        c[1].visible = false;
    }
    assert_eq!(px(&bare, 45, 35), [128, 128, 128], "the background is the page as it was");
    assert!(price(true, (100, 80)).0 > price(false, (100, 80)).1);
    assert_eq!(price(true, (100, 80)).0, price(true, (100, 80)).1);
    assert!(price(true, (2296, 3000)).1 > price(true, (2296, 3000)).0);
}

/// Google's layers of a page with a grey square (outlined) partly behind a red bar: the
/// background light blue, the square whole (its hidden corner drawn in a lighter grey), the bar.
/// Seen, everything is the page's own pixels; hiding the bar shows Google's corner of the square;
/// hiding the square too shows the background drawn behind.
#[test]
fn complete_layers_keep_the_page_where_seen_and_draw_the_hidden_parts() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    page(&mut s);
    s.execute("select.rect", json!({"x": 50, "y": 40, "width": 30, "height": 20})).unwrap();
    s.execute("edit.fill", json!({"contents": "color", "color": "#e01010"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let layers = |_: Vec<f32>, (w, h): (u32, u32), extra: &str, _: &Interrupt| -> std::result::Result<Decomposed, MlError> {
        assert_eq!(extra, "the box");
        let (w, h) = (w as usize, h as usize);
        let at = |f: &dyn Fn(usize, usize) -> [f32; 4]| -> Vec<f32> { (0..w * h).flat_map(|k| f(k % w, k / w)).collect() };
        let bg = at(&|_, _| [0.6, 0.8, 1.0, 1.0]);
        let square = at(&|x, y| {
            if (50..60).contains(&x) && (40..50).contains(&y) {
                [0.7, 0.7, 0.7, 1.0]
            } else if (30..60).contains(&x) && (20..50).contains(&y) {
                [0.5, 0.5, 0.5, 1.0]
            } else {
                [0.0; 4]
            }
        });
        let bar = at(&|x, y| if (50..80).contains(&x) && (40..60).contains(&y) { [0.88, 0.06, 0.06, 1.0] } else { [0.0; 4] });
        Ok(Decomposed { layers: vec![bg, square, bar], matched: 0.98 })
    };
    let r = split_with(
        &mut s,
        &json!({"prompt": "the box"}),
        Ask { map: Box::new(|_, _, _, _| panic!("the layers were asked for")), fill: Box::new(|_, _, _| panic!("no fill")), layers: Box::new(layers) },
    )
    .unwrap();
    assert_eq!(r["layers"], 2);
    let doc = s.active().unwrap().doc.clone();
    let names: Vec<String> = doc.layers[1].children().unwrap().iter().map(|l| l.name.clone()).collect();
    assert_eq!(names, ["Background", "Layer 1 (back)", "Layer 2 (front)"]);
    for (x, y) in [(45, 35), (30, 20), (31, 49), (55, 45), (77, 57), (5, 5), (62, 18), (90, 70)] {
        let (a, b) = (px(&doc, x, y), px(&before, x, y));
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "at {x}, {y}: {a:?} {b:?}");
    }
    let hide = |doc: &photocraft_doc::Document, which: &[usize]| {
        let mut d = doc.clone();
        if let Some(c) = d.layers[1].children_mut() {
            for k in which {
                c[*k].visible = false;
            }
        }
        d
    };
    let no_bar = hide(&doc, &[2]);
    assert_eq!(px(&no_bar, 54, 45), [179, 179, 179], "the square's hidden corner, drawn by Google");
    assert_eq!(px(&no_bar, 45, 35), [128, 128, 128], "the square's seen part is the page's");
    assert_eq!(px(&no_bar, 70, 55), [153, 204, 255], "the background behind the bar");
    let bare = hide(&doc, &[1, 2]);
    assert_eq!(px(&bare, 45, 35), [153, 204, 255]);
    assert_eq!(px(&bare, 5, 5), [255, 255, 255], "the paper away from the layers is the page's");
    assert!(price_layers().1 > price_layers().0 && price_layers().0 > price(true, (100, 80)).0 * 0.9);
}

/// Google drew the figure (its nearer layer) whole, also where a bag (its farther layer) hides
/// it, as with the rider's leg behind the saddle bag (live, 2026-12-09). Where the bag is seen it
/// stays the bag's: without the figure the bag is whole, not holed.
#[test]
fn where_layers_overlap_the_one_seen_is_the_one_matching_the_page() {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 100, "height": 80, "background": "white"})).unwrap();
    page(&mut s);
    s.execute("select.rect", json!({"x": 20, "y": 35, "width": 25, "height": 25})).unwrap();
    s.execute("edit.fill", json!({"contents": "color", "color": "#e01010"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
    let before = s.active().unwrap().doc.clone();
    let layers = |_: Vec<f32>, (w, h): (u32, u32), _: &str, _: &Interrupt| -> std::result::Result<Decomposed, MlError> {
        let (w, h) = (w as usize, h as usize);
        let at = |f: &dyn Fn(usize, usize) -> [f32; 4]| -> Vec<f32> { (0..w * h).flat_map(|k| f(k % w, k / w)).collect() };
        let bg = at(&|_, _| [1.0, 1.0, 1.0, 1.0]);
        let bag = at(&|x, y| if (20..45).contains(&x) && (35..60).contains(&y) { [0.88, 0.06, 0.06, 1.0] } else { [0.0; 4] });
        let figure = at(&|x, y| if (30..60).contains(&x) && (20..50).contains(&y) { [0.5, 0.5, 0.5, 1.0] } else { [0.0; 4] });
        Ok(Decomposed { layers: vec![bg, bag, figure], matched: 0.98 })
    };
    split_with(
        &mut s,
        &json!({}),
        Ask { map: Box::new(|_, _, _, _| panic!("the layers were asked for")), fill: Box::new(|_, _, _| panic!("no fill")), layers: Box::new(layers) },
    )
    .unwrap();
    let doc = s.active().unwrap().doc.clone();
    for (x, y) in [(40, 45), (35, 30), (55, 45), (22, 58), (5, 5)] {
        let (a, b) = (px(&doc, x, y), px(&before, x, y));
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "at {x}, {y}: {a:?} {b:?}");
    }
    let mut no_figure = (*doc).clone();
    if let Some(c) = no_figure.layers[1].children_mut() {
        c[2].visible = false;
    }
    for (x, y) in [(40, 45), (35, 40), (43, 37)] {
        assert_eq!(px(&no_figure, x, y), [224, 16, 16], "the bag at {x}, {y} is whole without the figure");
    }
}
