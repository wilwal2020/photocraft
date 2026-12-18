use super::*;

/// A fill layer of `rgb` whose mask reveals where `inside` holds.
fn flat(name: &str, rgb: [f32; 3], inside: impl Fn(i32, i32) -> bool) -> Layer {
    let mut l = Layer::new(name, LayerContent::Fill(Fill::Solid(Color::rgb(rgb[0], rgb[1], rgb[2]))));
    let mut m = LayerMask::hide_all();
    let r = Rect::new(0, 0, 240, 240);
    let px: Vec<f32> = (0..240 * 240).map(|k| if inside(k % 240, k / 240) { 1.0 } else { 0.0 }).collect();
    m.surface.write_region(r, &px);
    l.mask = Some(m);
    l
}

/// The face disc's middle and radius: small enough on the page that, without the depth model,
/// its rounding (a few percent of the page) makes a dome.
const CX: f32 = 120.0;
const CY: f32 = 130.0;
const R: f32 = 16.0;

/// A point `r` from the disc's middle toward `angle` (degrees, 0 = right, 90 = up).
fn at(angle: f32, r: f32) -> (i32, i32) {
    let a = angle.to_radians();
    ((CX + r * a.cos()).round() as i32, (CY - r * a.sin()).round() as i32)
}

/// A 240 × 240 white page with a skin-coloured disc, a blue sleeve across its top (x 100..140,
/// y 120..126), and a thin black outline round the disc, as flats in groups of their own.
fn drawing() -> Session {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 240, "height": 240, "background": "white"})).unwrap();
    s.edit("flats", |doc, _| {
        let disc = |x: i32, y: i32| ((x as f32 - CX).powi(2) + (y as f32 - CY).powi(2)).sqrt() <= R;
        let sleeve = |x: i32, y: i32| (100..140).contains(&x) && (120..126).contains(&y);
        let body = Layer::group("Face", vec![flat("Color Fill 1", [0.98, 0.85, 0.75], disc)]);
        let arm = Layer::group("Sleeve", vec![flat("Color Fill 2", [0.3, 0.4, 0.8], sleeve)]);
        let mut lines = Layer::raster("Lines", doc.pixel_format());
        let surf = lines.surface_mut().unwrap();
        for y in 0..240 {
            for x in 0..240 {
                let d = ((x as f32 - CX).powi(2) + (y as f32 - CY).powi(2)).sqrt();
                if (d - R - 0.5).abs() < 0.5 {
                    surf.fill_rect(Rect::new(x, y, x + 1, y + 1), &[0.0, 0.0, 0.0, 1.0]);
                }
            }
        }
        doc.layers.extend([body, arm, lines]);
        Ok(())
    })
    .unwrap();
    s
}

fn new_lighting(s: &mut Session) -> LayerId {
    LayerId(s.execute(NEW_ID, json!({"localDepth": false})).unwrap()["layer"].as_u64().unwrap())
}

fn group(s: &Session, id: LayerId) -> Layer {
    s.active().unwrap().doc.layer(id).unwrap().clone()
}

fn by_role<'a>(g: &'a Layer, role: &str) -> Option<&'a Layer> {
    g.children().unwrap().iter().find(|l| role_of(l.xmp.as_deref()) == Some(role))
}

fn mask_at(g: &Layer, role: &str, x: i32, y: i32) -> f32 {
    by_role(g, role).unwrap().mask.as_ref().unwrap().surface.sample_channel(x, y, 0)
}

#[test]
fn a_new_lighting_group_finds_the_parts_and_shades_away_from_the_light() {
    let mut s = drawing();
    let id = new_lighting(&mut s);
    // One light and soft shading to start with (user request, 2026-12-09); hard edges here.
    let first = group(&s, id).lighting.unwrap();
    assert!(!first.hard && first.lights.len() == 1, "{} {}", first.hard, first.lights.len());
    s.execute(SET_ID, json!({"hard": true})).unwrap();
    let g = group(&s, id);
    let d = s.active().unwrap();
    assert_eq!(d.active_layer, Some(id));
    assert_eq!(d.doc.layers.last().map(|l| l.id), Some(id), "on top");
    let rig = g.lighting.as_deref().unwrap();
    let names: Vec<&str> = rig.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Face", "Sleeve"]);
    assert_eq!(rig.parts[0].material, Material::Soft, "skin-coloured and called Face");
    // Maps, hidden, and the outputs.
    let maps = by_role(&g, MAPS).unwrap();
    assert!(!maps.visible);
    let roles: Vec<&str> = maps.children().unwrap().iter().filter_map(|l| role_of(l.xmp.as_deref())).collect();
    assert!(roles.contains(&PARTS) && roles.contains(&LINES) && roles.contains(&ROUND), "without the depth model the parts are puffed up: {roles:?}");
    assert!(matches!(by_role(&g, "shadow").unwrap().content, LayerContent::Adjustment(Adjustment::Shading(_))));
    // The sun is up and to the left by default: the disc's lower right is in shadow, its upper
    // left lit.
    let sun = rig.lights.iter().find(|l| l.kind == LightKind::Sun).unwrap();
    let ((lx, ly), (dx, dy)) = (at(sun.angle, 8.0), at(sun.angle + 180.0, R - 2.0));
    let (lit, dark) = (mask_at(&g, "shadow", lx, ly), mask_at(&g, "shadow", dx, dy));
    assert!(lit < 0.2 && dark > 0.8, "lit side {lit}, dark side {dark}");
    // The figure's shadow falls on the backdrop just past its dark side, not far away.
    let ((bx, by), (fx, fy)) = (at(sun.angle + 180.0, R + 4.0), at(sun.angle + 180.0, R + 60.0));
    // By default the shadow is white in the mask, as before 2026-12-10, and the ambient occlusion
    // is its own layer.
    let back = mask_at(&g, "shadow", bx, by);
    assert!(back > 0.8 && mask_at(&g, "shadow", fx, fy) < 0.05, "{back}");
    assert!(by_role(&g, "occlusion").is_some());
    // In tones it is the main shadow, grey in the mask (user request, 2026-12-10: their Shading
    // presets are made for that); the far part of the dark side goes on toward white. The
    // occlusion is in the Shadow layer then.
    s.execute(SET_ID, json!({"tones": 2})).unwrap();
    let g = group(&s, id);
    let back = mask_at(&g, "shadow", bx, by);
    assert!((0.4..0.6).contains(&back) && mask_at(&g, "shadow", fx, fy) < 0.05, "{back}");
    assert!(by_role(&g, "occlusion").is_none());
    // The outline is shaded as the face inside it is (user report, 2026-12-11: holding the
    // Shading off the lines left a light fringe round them in shade).
    let (ox, oy) = at(sun.angle + 180.0, R - 0.5);
    let (ix, iy) = at(sun.angle + 180.0, R - 2.5);
    assert!((mask_at(&g, "shadow", ox, oy) - mask_at(&g, "shadow", ix, iy)).abs() < 0.15);
    // A lighter main shadow and no deep tone: the dark side only as grey as asked.
    s.execute(SET_ID, json!({"shadowLevel": 0.3, "deep": 0.0, "creases": 0.0})).unwrap();
    let g = group(&s, id);
    let (back, dark) = (mask_at(&g, "shadow", bx, by), mask_at(&g, "shadow", dx, dy));
    assert!((0.22..0.38).contains(&back) && (0.22..0.38).contains(&dark), "{back} {dark}");
    assert_eq!(g.children().unwrap().iter().filter(|l| role_of(l.xmp.as_deref()).is_some_and(|r| r != MAPS)).count(), by_role(&g, "highlight").map_or(2, |_| 3), "one Shadow layer, no Shadow 2 or Creases");
}

#[test]
fn settings_change_the_layers_and_make_layers_keeps_them() {
    let mut s = drawing();
    let id = new_lighting(&mut s);
    // Shadows as a Solid Color in Multiply, lights as Lighting adjustments; a rim light.
    s.execute(SET_ID, json!({"outputs": {"shadowAs": "solid", "lightAs": "lighting"}, "addLight": "rim"})).unwrap();
    let g = group(&s, id);
    let shadow = by_role(&g, "shadow").unwrap();
    assert!(matches!(shadow.content, LayerContent::Fill(Fill::Solid(_))) && shadow.blend == BlendMode::Multiply);
    let rim_id = g.lighting.as_deref().unwrap().lights.iter().find(|l| l.kind == LightKind::Rim).unwrap().id;
    // From the lower right, away from the sleeve.
    s.execute(SET_ID, json!({"light": {"id": rim_id, "angle": -60.0}})).unwrap();
    let g = group(&s, id);
    let rig = g.lighting.as_deref().unwrap().clone();
    let rim = rig.lights.iter().find(|l| l.kind == LightKind::Rim).unwrap();
    let rim_layer = by_role(&g, &format!("rim:{}", rim.id)).unwrap();
    assert!(matches!(rim_layer.content, LayerContent::Adjustment(Adjustment::Lighting(_))));
    // The rim is at the disc's edge toward the rim's angle, not in its middle.
    let (ex, ey) = at(rim.angle, R - 2.0);
    let (mx, my) = at(rim.angle + 180.0, 6.0);
    let rim_role = format!("rim:{}", rim.id);
    assert!(mask_at(&g, &rim_role, ex, ey) > 0.3 && mask_at(&g, &rim_role, mx, my) < 0.05, "{}", mask_at(&g, &rim_role, ex, ey));
    // Ignoring the face clears its shadow; turning a light off drops its layer.
    s.execute(SET_ID, json!({"part": {"index": 0, "material": "ignore"}, "light": {"id": rim.id, "on": false}})).unwrap();
    let g = group(&s, id);
    assert!(by_role(&g, &rim_role).is_none());
    let (dx, dy) = at(-45.0, 12.0);
    assert!(mask_at(&g, "shadow", dx, dy) < 0.01);
    // A user's own layer in the group stays put through changes.
    s.edit("own", |doc, _| {
        doc.layer_mut(id).unwrap().children_mut().unwrap().push(Layer::raster("Mine", photocraft_color::PixelFormat::RGBA8));
        Ok(())
    })
    .unwrap();
    s.execute(SET_ID, json!({"hard": false})).unwrap();
    let g = group(&s, id);
    assert_eq!(g.children().unwrap().last().unwrap().name, "Mine");
    // Make Layers: ordinary layers, no settings, no maps.
    s.execute(MAKE_LAYERS_ID, json!({})).unwrap();
    let g = group(&s, id);
    assert!(g.lighting.is_none() && by_role(&g, MAPS).is_none());
    assert!(g.children().unwrap().iter().any(|l| l.name == "Shadow" && l.xmp.is_none()));
    assert!(s.execute(SET_ID, json!({"hard": true})).is_err());
}

#[test]
fn lights_are_added_duplicated_removed_and_aimed() {
    let mut s = drawing();
    let id = new_lighting(&mut s);
    s.execute(SET_ID, json!({"addLight": "lamp"})).unwrap();
    let lamp = group(&s, id).lighting.unwrap().lights.iter().find(|l| l.kind == LightKind::Lamp).unwrap().id;
    s.execute(SET_ID, json!({"duplicateLight": lamp})).unwrap();
    let rig = group(&s, id).lighting.unwrap();
    assert_eq!(rig.lights.iter().filter(|l| l.kind == LightKind::Lamp).count(), 2);
    assert!(rig.lights.iter().any(|l| l.name.ends_with("Copy")));
    s.execute(SET_ID, json!({"removeLight": lamp})).unwrap();
    assert_eq!(group(&s, id).lighting.unwrap().lights.iter().filter(|l| l.kind == LightKind::Lamp).count(), 1);
    assert!(s.execute(SET_ID, json!({"nonsense": 1})).is_err());
    // Aim the sun at the disc's right edge: it now comes from the right.
    let sun = group(&s, id).lighting.unwrap().lights.iter().find(|l| l.kind == LightKind::Sun).unwrap().id;
    let (rx, ry) = at(0.0, R - 2.0);
    s.execute(AIM_ID, json!({"light": sun, "x": rx, "y": ry})).unwrap();
    let a = group(&s, id).lighting.unwrap().lights.iter().find(|l| l.id == sun).unwrap().angle;
    assert!(a.abs() < 40.0, "{a}");
    let g = group(&s, id);
    let ((lx, ly), (dx, dy)) = (at(0.0, R - 3.0), at(180.0, R - 2.0));
    assert!(mask_at(&g, "shadow", lx, ly) < 0.2 && mask_at(&g, "shadow", dx, dy) > 0.8, "{} {}", mask_at(&g, "shadow", lx, ly), mask_at(&g, "shadow", dx, dy));
}

#[test]
fn a_preset_replaces_the_lights_and_undo_restores_them() {
    let mut s = drawing();
    let id = new_lighting(&mut s);
    let before = group(&s, id).lighting.unwrap().lights.len();
    let preset = json!([{"id": 1, "name": "Key", "kind": "sun", "angle": 135.0, "height": 40.0}, {"id": 2, "name": "Back", "kind": "rim", "angle": -45.0}]);
    s.execute(SET_ID, json!({"lights": preset})).unwrap();
    let rig = group(&s, id).lighting.unwrap();
    assert_eq!(rig.lights.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Key", "Back"]);
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(group(&s, id).lighting.unwrap().lights.len(), before);
}



#[test]
fn clipped_fills_chosen_layers_and_line_art_fills_are_read_right() {
    // The jojo file's way: a pixel layer per thing with a Color Fill clipped on it; a painted
    // flat; line art drawn as a thin, near-black fill.
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 240, "height": 240, "background": "white"})).unwrap();
    let disc = |x: i32, y: i32| ((x as f32 - CX).powi(2) + (y as f32 - CY).powi(2)).sqrt() <= R;
    let ring = |x: i32, y: i32| (((x as f32 - CX).powi(2) + (y as f32 - CY).powi(2)).sqrt() - R - 1.0).abs() < 1.5;
    let ids = s
        .edit("flats", |doc, _| {
            let mut base = Layer::raster("Layer 1", doc.pixel_format());
            let mut paint = Layer::raster("Paint", doc.pixel_format());
            for y in 0..240 {
                for x in 0..240 {
                    if disc(x, y) {
                        base.surface_mut().unwrap().fill_rect(Rect::new(x, y, x + 1, y + 1), &[0.5, 0.5, 0.5, 1.0]);
                    }
                    if (20..60).contains(&x) && (20..60).contains(&y) {
                        paint.surface_mut().unwrap().fill_rect(Rect::new(x, y, x + 1, y + 1), &[0.2, 0.6, 0.2, 1.0]);
                    }
                }
            }
            let mut fill = Layer::new("Color Fill 1", LayerContent::Fill(Fill::Solid(Color::rgb(0.98, 0.85, 0.75))));
            fill.clipped = true;
            let skin = Layer::group("skin", vec![base, fill]);
            let painted = Layer::group("paint", vec![paint]);
            let lines = Layer::group("main", vec![flat("4", [0.05, 0.05, 0.05], ring)]);
            let ids = (skin.id, painted.id, lines.id);
            doc.layers.extend([skin, painted, lines]);
            Ok(ids)
        })
        .unwrap();
    let doc = Arc::clone(&s.active().unwrap().doc);
    // By themselves: the clipped fill is the skin; the painted square isn't a flat; the black
    // ring is the line art.
    let (part, parts, _, _, lines) = flats(&doc, &RigLayers::default());
    let names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["skin"]);
    assert_eq!(part[130 * 240 + 120], 1);
    let lines = lines.expect("the ring is line art");
    assert!(lines[130 * 240 + (120 + 17)] > 0.9 && lines[130 * 240 + 120] < 0.1);
    // Chosen: the painted square is a flat (its own colour), and the chosen line art the lines.
    let pick = RigLayers { line_art: vec![ids.2.0], flats: vec![ids.0.0, ids.1.0], background: vec![] };
    let (part, parts, colors, _, lines) = flats(&doc, &pick);
    let names: Vec<&str> = parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["skin", "paint"]);
    assert_eq!(part[40 * 240 + 40], 2);
    assert!((colors[1][1] - 0.6).abs() < 0.02, "{:?}", colors[1]);
    assert!(lines.is_some_and(|l| l[130 * 240 + (120 + 17)] > 0.9));
    // A chosen background is background.
    let pick = RigLayers { background: vec![ids.1.0], ..pick };
    let (_, parts, _, _, _) = flats(&doc, &pick);
    assert_eq!(parts.iter().find(|p| p.name == "paint").map(|p| p.material), Some(Material::Background));
}

#[test]
fn light_on_the_lines_lights_the_lines_on_the_lit_side() {
    let mut s = drawing();
    let id = new_lighting(&mut s);
    assert!(by_role(&group(&s, id), "lines").is_none());
    s.execute(SET_ID, json!({"lightOnLines": 1.0, "hard": true})).unwrap();
    let g = group(&s, id);
    let sun = g.lighting.as_deref().unwrap().lights[0].clone();
    let (lx, ly) = at(sun.angle, R + 0.5);
    let (dx, dy) = at(sun.angle + 180.0, R + 0.5);
    let (lit, dark) = (mask_at(&g, "lines", lx, ly), mask_at(&g, "lines", dx, dy));
    assert!(lit > 0.4 && dark < 0.1, "lit {lit} dark {dark}");
}

/// Timing (ignored; run with --nocapture): relighting a 3000 × 4000 page while a light is dragged
/// (preview) and when it's let go, split into its stages.
#[test]
#[ignore]
fn relight_timing_probe() {
    let (w, h) = (3000i32, 4000i32);
    let mut s = Session::new();
    s.execute("file.new", json!({"width": w, "height": h, "background": "white"})).unwrap();
    s.edit("flats", |doc, _| {
        let mut parts = Vec::new();
        for (i, (cx, cy, r)) in [(1500.0, 1200.0, 500.0), (1100.0, 2600.0, 700.0), (2100.0, 2700.0, 600.0), (1500.0, 3500.0, 450.0)].into_iter().enumerate() {
            let mut l = Layer::new(format!("Color Fill {i}"), LayerContent::Fill(Fill::Solid(Color::rgb(0.3 + 0.15 * i as f32, 0.5, 0.7))));
            let mut m = LayerMask::hide_all();
            let px: Vec<f32> = (0..w * h).map(|k| if ((k % w) as f32 - cx).hypot((k / w) as f32 - cy) <= r { 1.0 } else { 0.0 }).collect();
            m.surface.write_region(Rect::new(0, 0, w, h), &px);
            l.mask = Some(m);
            parts.push(Layer::group(format!("Part {i}"), vec![l]));
        }
        doc.layers.extend(parts);
        Ok(())
    })
    .unwrap();
    let t = std::time::Instant::now();
    let id = new_lighting(&mut s);
    eprintln!("new lighting: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    for (preview, angle) in [(true, 30.0), (true, 40.0), (false, 50.0), (false, 60.0)] {
        let rig = group(&s, id).lighting.unwrap();
        let sun = rig.lights.iter().find(|l| l.kind == LightKind::Sun).unwrap().id;
        let t = std::time::Instant::now();
        s.execute(SET_ID, json!({"layer": id.0, "preview": preview, "lights": [{"id": sun, "angle": angle}]})).unwrap();
        eprintln!("relight preview={preview}: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    // The stages of one preview relight.
    let mut doc = (*s.active().unwrap().doc).clone();
    let t = std::time::Instant::now();
    render(&mut doc, id, true).unwrap();
    eprintln!("render(preview) alone: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
}

/// User report, 2026-12-11: a light fringe round the lines in shade. A grey line on the shadow
/// side is shaded as that spot is without it, by the Shading layer (which leaves black black).
#[test]
fn lines_in_shadow_are_shaded_like_whats_beside_them() {
    let (lx, ly) = at(-45.0, 14.0);
    let shade = |line: bool| {
        let mut s = drawing();
        if line {
            s.edit("grey line", |doc, _| {
                let lines = doc.layers.iter_mut().find(|l| l.name == "Lines").unwrap();
                lines.surface_mut().unwrap().fill_rect(Rect::new(lx - 1, ly, lx + 2, ly + 1), &[0.0, 0.0, 0.0, 0.5]);
                Ok(())
            })
            .unwrap();
        }
        let id = new_lighting(&mut s);
        s.execute(SET_ID, json!({"hard": true})).unwrap();
        mask_at(&group(&s, id), "shadow", lx, ly)
    };
    let (without, with) = (shade(false), shade(true));
    assert!(without > 0.8, "the spot is in shade: {without}");
    assert!((with - without).abs() < 0.1, "with the line {with}, without {without}");
}

#[test]
fn generate_occlusion_map_makes_a_layer_on_top_and_ignores_earlier_maps() {
    let mut s = drawing();
    // Nano Banana's unless asked: no key in the tests.
    if photocraft_ml::gemini::availability().is_err() {
        assert!(s.execute(OCCLUSION_MAP_ID, json!({})).is_err());
    }
    let r = s.execute(OCCLUSION_MAP_ID, json!({"source": "local"})).unwrap();
    let id = LayerId(r["layer"].as_u64().unwrap());
    assert!(r.get("pictures").is_none(), "free");
    let read = |s: &Session, id: LayerId| -> Vec<f32> {
        let d = s.active().unwrap();
        let l = d.doc.layer(id).unwrap();
        let mut v = Vec::new();
        l.surface().unwrap().read_region_into(Rect::new(0, 0, 240, 240), &mut v);
        v.as_chunks::<4>().0.iter().map(|c| c[0]).collect()
    };
    let (first, top) = {
        let d = s.active().unwrap();
        let l = d.doc.layer(id).unwrap();
        assert!(l.name == "Occlusion Map" && l.visible);
        assert_eq!(d.active_layer, Some(id));
        (read(&s, id), d.doc.layers.last().map(|l| l.id))
    };
    assert_eq!(top, Some(id), "on top");
    assert!((first[0] - 1.0).abs() < 1e-4, "the paper is open: {}", first[0]);
    let darkest = first.iter().copied().fold(1.0f32, f32::min);
    assert!(darkest < 0.95, "something is shut in: {darkest}");
    // The first map is not looked at when making the second.
    let again = LayerId(s.execute(OCCLUSION_MAP_ID, json!({"source": "local"})).unwrap()["layer"].as_u64().unwrap());
    assert_eq!(s.active().unwrap().doc.layer(again).unwrap().name, "Occlusion Map 1");
    let second = read(&s, again);
    assert!(first.iter().zip(&second).all(|(a, b)| (a - b).abs() < 1e-4));
    // A depth map needs the depth model (or Nano Banana).
    if photocraft_ml::depth::availability().is_err() {
        assert!(s.execute(DEPTH_MAP_ID, json!({"source": "local"})).is_err());
    }
    assert!(s.execute(DEPTH_MAP_ID, json!({"source": "elsewhere"})).is_err());
}

#[test]
fn a_map_from_the_lighting_group_is_its_own_ambient_occlusion() {
    let mut s = drawing();
    let gid = new_lighting(&mut s);
    s.execute(SET_ID, json!({"creases": 1.0})).unwrap();
    let ao: Vec<f32> = {
        let g = group(&s, gid);
        let m = by_role(&g, "occlusion").unwrap().mask.as_ref().unwrap();
        let mut v = Vec::new();
        m.surface.read_region_into(Rect::new(0, 0, 240, 240), &mut v);
        v.iter().map(|a| 1.0 - a).collect()
    };
    assert!(ao.iter().any(|v| *v < 0.95), "the group shades something");
    let id = LayerId(s.execute(OCCLUSION_MAP_ID, json!({"source": "lighting"})).unwrap()["layer"].as_u64().unwrap());
    let d = s.active().unwrap();
    let mut v = Vec::new();
    d.doc.layer(id).unwrap().surface().unwrap().read_region_into(Rect::new(0, 0, 240, 240), &mut v);
    let map: Vec<f32> = v.as_chunks::<4>().0.iter().map(|c| c[0]).collect();
    assert!(ao.iter().zip(&map).all(|(a, b)| (a - b).abs() < 1e-3), "the same as the group's");
    // Made without the depth model, the group has no depth map to give.
    assert!(s.execute(DEPTH_MAP_ID, json!({"source": "lighting"})).is_err());
}
