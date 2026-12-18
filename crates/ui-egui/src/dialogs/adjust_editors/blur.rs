//! Blur (PhotoCraft's own adjustment layer): a blur of what is beneath that can leave what its
//! mask hides out of the blur and take its strength from the second mask (see
//! `photocraft_compose::adjust::blur`).

use super::basic::sliders;
use super::{Edit, LayerId, PhotocraftApp, RichText, Tokens, Value, flag, json, label, num, widgets};
use photocraft_doc::adjust::Blur;

/// The Type menu: (the `type` param, its name).
const TYPES: [(&str, &str); 6] =
    [("gaussian", "Gaussian"), ("lens", "Lens (Bokeh)"), ("motion", "Motion"), ("spin", "Radial: Spin"), ("zoom", "Radial: Zoom"), ("surface", "Surface")];

/// A checkbox on param `key`, with a tooltip.
pub(super) fn check(ui: &mut egui::Ui, v: &mut Value, key: &str, default: bool, text: &str, tip: &str) -> Edit {
    let mut on = flag(v, key, default);
    let r = widgets::checkbox(ui, &mut on, text);
    let changed = r.changed();
    if changed {
        v[key] = json!(on);
    }
    r.on_hover_text(tip);
    Edit::discrete(changed)
}

/// Spin's and Zoom's centre: a small picture of the canvas to drag it in.
fn center_pad(ui: &mut egui::Ui, v: &mut Value) -> Edit {
    let t = Tokens::get(ui.ctx());
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(120.0), 72.0), egui::Sense::click_and_drag());
    if let Some(p) = r.interact_pointer_pos() {
        let at = |v: f32, lo: f32, size: f32| f64::from(((v - lo) / size.max(1.0) * 100.0).clamp(0.0, 100.0).round());
        (v["centerX"], v["centerY"]) = (json!(at(p.x, rect.left(), rect.width())), json!(at(p.y, rect.top(), rect.height())));
    }
    let c = egui::pos2(rect.left() + num(v, "centerX", 50.0) / 100.0 * rect.width(), rect.top() + num(v, "centerY", 50.0) / 100.0 * rect.height());
    let p = ui.painter_at(rect.expand(1.0));
    p.rect_stroke(rect, 2.0, egui::Stroke::new(1.0, t.text_faint), egui::StrokeKind::Inside);
    for s in [8.0, 20.0, 34.0] {
        p.circle_stroke(c, s, egui::Stroke::new(1.0, t.text_faint));
    }
    p.circle_filled(c, 3.0, t.text);
    let moved = r.dragged() || r.clicked();
    let done = r.drag_stopped() || r.clicked();
    r.on_hover_text(tl!("Drag to move the centre of the blur"));
    Edit { changed: moved || done, commit: done, ..Default::default() }
}

/// Ready-made amount curves, in the graph's 0..255 units.
const SHAPES: [(&str, &[[f32; 2]]); 5] = [
    ("Linear", &[[0.0, 0.0], [255.0, 255.0]]),
    ("Slow Start", &[[0.0, 0.0], [128.0, 45.0], [255.0, 255.0]]),
    ("Fast Start", &[[0.0, 0.0], [128.0, 210.0], [255.0, 255.0]]),
    ("S-Curve", &[[0.0, 0.0], [64.0, 20.0], [191.0, 235.0], [255.0, 255.0]]),
    ("Wide Focus", &[[0.0, 0.0], [90.0, 0.0], [255.0, 255.0]]),
];

/// How the blur grows from the value that stays sharp (left) to its full size (top): a menu of
/// shapes and the graph they set, whose points are dragged (user request).
fn amount_curve(ui: &mut egui::Ui, v: &mut Value, mem: egui::Id) -> Edit {
    let t = Tokens::get(ui.ctx());
    let mut e = Edit::default();
    let mut pts = super::read_curve(v, "amountCurve");
    let same = |p: &[[f32; 2]]| p.len() == pts.len() && p.iter().zip(&pts).all(|(a, b)| (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5);
    let now = SHAPES.iter().position(|(_, p)| same(p)).unwrap_or(SHAPES.len());
    let mut items: Vec<(usize, &str)> = SHAPES.iter().enumerate().map(|(i, (n, _))| (i, *n)).collect();
    if now == SHAPES.len() {
        items.push((now, "Custom"));
    }
    label(ui, tl!("Blur Curve"));
    let mut pick = now;
    let state_id = mem.with("blur-curve-state");
    let mut st: crate::state::PointCurveState = ui.data(|d| d.get_temp(state_id)).unwrap_or_default();
    if widgets::dropdown(ui, &format!("{mem:?}-blur-curve"), tl!("Blur Curve:"), &mut pick, &items, ui.available_width().min(150.0))
        && let Some((_, p)) = SHAPES.get(pick)
    {
        pts = p.to_vec();
        v["amountCurve"] = json!(pts);
        st = Default::default();
        e.add(Edit::discrete(true));
    }
    ui.add_space(4.0);
    let side = ui.available_width().clamp(120.0, 200.0);
    let (full, resp) = ui.allocate_exact_size(egui::vec2(side, side * 0.75), egui::Sense::click_and_drag());
    let graph = full.shrink(5.0);
    ui.data_mut(|d| d.insert_temp(mem.with("blur-curve-graph"), graph));
    let it = crate::point_curve::interact(ui, &resp, graph, &mut pts, &mut st);
    ui.data_mut(|d| d.insert_temp(state_id, st));
    if it.changed {
        v["amountCurve"] = json!(pts);
        e.changed = true;
    }
    e.commit |= it.commit;

    let p = ui.painter_at(full);
    p.rect_filled(graph, 0.0, t.field);
    let at = |x: f32, y: f32| egui::pos2(graph.left() + x * graph.width(), graph.bottom() - y * graph.height());
    let grid = egui::Stroke::new(1.0, t.separator);
    for f in [0.25, 0.5, 0.75] {
        p.line_segment([at(f, 0.0), at(f, 1.0)], grid);
        p.line_segment([at(0.0, f), at(1.0, f)], grid);
    }
    let border = if resp.has_focus() { t.accent } else { t.field_border };
    p.rect_stroke(graph, 0.0, egui::Stroke::new(1.0, border), egui::StrokeKind::Outside);
    let small = egui::FontId::proportional(10.0);
    p.text(at(0.0, 1.0) + egui::vec2(4.0, 2.0), egui::Align2::LEFT_TOP, tl!("full blur"), small.clone(), t.text_faint);
    p.text(at(1.0, 0.0) - egui::vec2(4.0, 2.0), egui::Align2::RIGHT_BOTTOM, tl!("farther from focus"), small, t.text_faint);
    let points = pts.iter().map(|q| photocraft_doc::adjust::CurvePoint { input: q[0] / 255.0, output: q[1] / 255.0 }).collect();
    let line = match (Blur { amount_curve: points, ..Blur::default() }).amount_table(129) {
        Some(y) => y.iter().enumerate().map(|(i, y)| at(i as f32 / 128.0, *y)).collect(),
        None => vec![at(0.0, 0.0), at(1.0, 1.0)],
    };
    p.add(egui::Shape::line(line, egui::Stroke::new(1.5, t.text)));
    for (i, q) in pts.iter().enumerate() {
        let r = egui::Rect::from_center_size(at(q[0] / 255.0, q[1] / 255.0), egui::Vec2::splat(super::curves::CURVE_HANDLE_SIZE));
        p.rect_filled(r, 0.0, if st.selected == Some(i) { t.text } else { t.field });
        p.rect_stroke(r, 0.0, egui::Stroke::new(1.0, t.text), egui::StrokeKind::Inside);
    }
    resp.on_hover_text(tl!(
        "How the blur builds up, from what is in focus (left) to what is farthest from it (right). Click to add a point, drag to move it, right-click to remove it. Along the bottom stays sharp."
    ));
    e
}

pub(crate) fn blur(ui: &mut egui::Ui, v: &mut Value, mem: egui::Id) -> Edit {
    let t = Tokens::get(ui.ctx());
    let d = Blur::default();
    let mut e = Edit::default();
    ui.label(RichText::new(tl!("Blurs what is beneath. Paint the mask black where it should stay sharp.")).color(t.text_dim).size(11.0));
    ui.add_space(4.0);
    let mut kind = v.get("type").and_then(Value::as_str).unwrap_or("gaussian").to_string();
    let types = TYPES.map(|(k, n)| (k.to_string(), n));
    if widgets::dropdown(ui, &format!("{mem:?}-blur-type"), tl!("Type:"), &mut kind, &types, ui.available_width().min(170.0)) {
        v["type"] = json!(kind);
        e.add(Edit::discrete(true));
    }
    ui.add_space(4.0);
    let kind = kind.as_str();
    if matches!(kind, "motion" | "spin" | "zoom") {
        let name = if kind == "motion" { tl!("Distance") } else { tl!("Amount") };
        e.add(sliders(ui, v, &[("distance", name, 0.0, Blur::MAX_DISTANCE, d.distance, " px", None)]));
        if kind == "motion" {
            e.add(sliders(ui, v, &[("angle", tl!("Angle"), -180.0, 180.0, d.angle, "°", None)]));
        } else {
            label(ui, tl!("Centre"));
            e.add(center_pad(ui, v));
        }
    } else {
        let linked = flag(v, "linked", true);
        if linked {
            e.add(sliders(ui, v, &[("radius", tl!("Radius"), 0.0, Blur::MAX_RADIUS, d.radius, " px", Some(1))]));
        }
        let mut apart = !linked;
        if widgets::checkbox(ui, &mut apart, tl!("Separate Horizontal and Vertical")).changed() {
            v["linked"] = json!(!apart);
            if apart {
                // Start from the radius both had.
                v["radiusY"] = v.get("radius").cloned().unwrap_or(json!(d.radius));
            }
            e.add(Edit::discrete(true));
        }
        // The two open under the switch (user request).
        if !linked {
            e.add(sliders(
                ui,
                v,
                &[
                    ("radius", tl!("Horizontal"), 0.0, Blur::MAX_RADIUS, d.radius, " px", Some(1)),
                    ("radiusY", tl!("Vertical"), 0.0, Blur::MAX_RADIUS, d.radius_y, " px", Some(1)),
                ],
            ));
        }
    }
    if kind == "surface" {
        e.add(sliders(ui, v, &[("surfaceThreshold", tl!("Threshold"), 1.0, 255.0, d.surface_threshold, "", None)]));
    }
    if kind == "lens" {
        ui.add_space(6.0);
        label(ui, tl!("Aperture"));
        let mut blades = num(v, "blades", d.blades as f32) as u32;
        let shapes = [
            (0, "Round"),
            (3, "Triangle (3)"),
            (4, "Square (4)"),
            (5, "Pentagon (5)"),
            (6, "Hexagon (6)"),
            (7, "Heptagon (7)"),
            (8, "Octagon (8)"),
            (9, "9 Blades"),
        ];
        if widgets::dropdown(ui, &format!("{mem:?}-blur-blades"), tl!("Shape:"), &mut blades, &shapes, ui.available_width().min(150.0)) {
            v["blades"] = json!(blades);
            e.add(Edit::discrete(true));
        }
        if blades > 0 {
            e.add(sliders(
                ui,
                v,
                &[
                    ("bladeCurvature", tl!("Curvature"), 0.0, 100.0, d.blade_curvature * 100.0, "%", None),
                    ("bladeRotation", tl!("Rotation"), -180.0, 180.0, d.blade_rotation, "°", None),
                ],
            ));
        }
        ui.add_space(6.0);
        label(ui, tl!("Highlights"));
        e.add(sliders(
            ui,
            v,
            &[
                ("highlightBoost", tl!("Brightness"), 0.0, 100.0, d.highlight_boost * 100.0, "%", None),
                ("highlightThreshold", tl!("From"), 0.0, 100.0, d.highlight_threshold * 100.0, "%", None),
            ],
        ));
    }
    ui.add_space(6.0);
    label(ui, tl!("Mask Edge"));
    e.add(check(
        ui,
        v,
        "excludeMasked",
        d.exclude_masked,
        tl!("Exclude Masked Areas"),
        tl!(
            "What the mask hides takes no part in the blur, so a subject masked out of a blurred background leaves no halo: the visible pixels fill in across its edge. Off: a plain blur that the mask mixes in."
        ),
    ));
    if flag(v, "excludeMasked", d.exclude_masked) {
        e.add(sliders(
            ui,
            v,
            &[
                ("edgeThreshold", tl!("Edge Threshold"), 0.0, 100.0, d.edge_threshold * 100.0, "%", None),
                ("fillReach", tl!("Fill Reach"), 0.0, Blur::MAX_FILL, d.fill_reach, " px", None),
            ],
        ));
        ui.label(RichText::new(tl!("Raise Edge Threshold if soft edges (hair) still leave a haze.")).color(t.text_faint).size(11.0));
    }
    ui.add_space(6.0);
    label(ui, tl!("Grain"));
    e.add(sliders(ui, v, &[("noise", tl!("Noise"), 0.0, 100.0, d.noise * 100.0, "%", None)]));
    if num(v, "noise", 0.0) > 0.0 {
        e.add(check(ui, v, "noiseGaussian", d.noise_gaussian, tl!("Gaussian"), tl!("Film-like noise. Off: uniform noise.")));
        e.add(check(ui, v, "noiseMono", d.noise_mono, tl!("Monochromatic"), tl!("The same noise in every channel. Off: coloured noise.")));
    }
    ui.add_space(6.0);
    if kind != "surface" {
        e.add(check(
            ui,
            v,
            "linear",
            d.linear,
            tl!("Blur in Linear Light"),
            tl!("Blurs light as a lens does: highlights spread, and bright against dark leaves no muddy band."),
        ));
        e.add(check(
            ui,
            v,
            "blurAlpha",
            d.blur_alpha,
            tl!("Blur Transparency"),
            tl!("Softens the outline of what is beneath too. A clipped Blur keeps the shape it is clipped to."),
        ));
    }
    e.add(check(
        ui,
        v,
        "secondMaskAmount",
        d.second_mask_amount,
        tl!("Second Mask Sets Blur Amount"),
        tl!("The layer's second mask says how strong the blur is, instead of hiding the layer: white blurs fully, black stays sharp, grey is in between."),
    ));
    if flag(v, "secondMaskAmount", false) {
        e.add(sliders(ui, v, &[("focalDistance", tl!("Focal Distance"), 0.0, 100.0, d.focal_distance * 100.0, "%", None)]));
        ui.label(RichText::new(tl!("The grey that stays sharp: 0% is black, 100% is white.")).color(t.text_faint).size(11.0));
        ui.add_space(4.0);
        e.add(amount_curve(ui, v, mem));
    }
    e
}

/// Under the settings: Make Depth Map (user request), and while the second mask sets the blur's
/// strength and the layer has none, a button that adds an empty one.
pub(super) fn second_mask_row(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId, v: &Value) {
    ui.add_space(4.0);
    let map = widgets::secondary_button(ui, tl!("Make Depth Map"), ui.available_width()).on_hover_text(tl!(
        "An AI model on this computer guesses how far away everything beneath is and puts it in the second mask, replacing what was there: near stays sharp, far blurs. Focal Distance then moves the focus."
    ));
    if map.clicked()
        && let Err(err) = app.run(photocraft_engine::depth_map_cmds::DEPTH_MAP, json!({"layer": id.0}))
    {
        app.ui.status = err;
        app.ui.status_error = true;
    }
    let missing = app.session.active().and_then(|s| s.doc.layer(id)).is_some_and(|l| l.second_mask.is_none());
    if !missing || !flag(v, "secondMaskAmount", false) {
        return;
    }
    ui.add_space(4.0);
    if widgets::secondary_button(ui, tl!("Add Second Mask"), ui.available_width()).clicked() {
        add_second_mask(app, id);
    }
}

/// Gives layer `id` a second mask and targets it.
pub(super) fn add_second_mask(app: &mut PhotocraftApp, id: LayerId) {
    // Add Mask makes the layer mask first where there is none.
    let has_mask = app.session.active().and_then(|s| s.doc.layer(id)).is_some_and(|l| l.mask.is_some());
    let steps: &[&str] =
        if has_mask { &[photocraft_engine::second_mask_cmds::ADD] } else { &["layer.layerMask.revealAll", photocraft_engine::second_mask_cmds::ADD] };
    for cmd in steps {
        if let Err(err) = app.run(cmd, json!({"layer": id.0})) {
            app.ui.status = err;
            return;
        }
    }
    super::greys::target_second_mask(app, id);
}
