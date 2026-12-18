//! Live painting tools show this frame's pointer input in this frame (no extra frame of delay),
//! and the deferred image follows the animated camera.

use super::*;
use serde_json::json;

#[test]
fn live_brush_texture_includes_this_frames_press_and_moves() {
    for tool in [Tool::Brush, Tool::MixerBrush] {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 128, "height": 64, "background": "white"})).unwrap();
        app.run("tools.setColors", json!({"foreground": "#ff0000"})).unwrap();
        app.run("tools.setBrush", json!({"brush": {"size": 12, "hardness": 1.0, "smoothing": {"amount": 0.0}}})).unwrap();
        app.ui.tool = tool;
        app.sync_views();
        let mut h = egui_kittest::Harness::builder().with_size(vec2(900.0, 640.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                if !ui.ctx().fonts(|fonts| fonts.families().contains(&egui::FontFamily::Name("medium".into()))) {
                    return;
                }
                egui::CentralPanel::default().show(ui, |ui| document_area(app, ui));
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, Default::default());
        h.run_steps(3);
        let p = h.state().last_canvas_rect.center();
        h.input_mut().events.push(egui::Event::PointerMoved(p));
        h.input_mut().events.push(egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        let shown = |h: &mut egui_kittest::Harness<'_, PhotocraftApp>| {
            let app = h.state_mut();
            let live = app.live_stroke.as_ref().expect("painting starts on press");
            let key = live.display_key();
            let doc = live.stroke.doc().clone();
            let (_, display) = canvas_display(app, &doc, None);
            assert_eq!(app.canvases.values().next().unwrap().tex_preview_key, key ^ display, "{tool:?}: texture includes this frame's input");
        };
        shown(&mut h);
        h.input_mut().events.push(egui::Event::PointerMoved(p + vec2(25.0, 0.0)));
        h.run_steps(1);
        shown(&mut h);
        let end = p + vec2(25.0, 0.0);
        h.input_mut().events.push(egui::Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        assert!(h.state().live_stroke.is_none());
        // The Brush keeps the shown pixels as its committed stroke; the Mixer Brush commits the
        // pixels its live preview rendered (`gesture.rs`).
        if tool == Tool::Brush {
            assert!(h.state().committed_stroke.is_some(), "release reuses the shown pixels");
        }
        let label = h.state().session.active().and_then(|st| st.history.undo_label()).map(str::to_owned);
        assert_eq!(label.as_deref(), Some(if tool == Tool::MixerBrush { "Mixer Brush" } else { "Brush Tool" }));
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
    }
}

#[test]
fn live_tools_paint_the_interpolated_camera_during_zoom_animation() {
    for tool in [Tool::Brush, Tool::MixerBrush] {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 64, "height": 64, "background": "white"})).unwrap();
        app.run("prefs.set", json!({"values": {"general.animatedZoom": true}})).unwrap();
        app.sync_views();
        app.ui.tool = tool;
        let v = &mut app.ui.views[0];
        v.fit_pending = false;
        v.zoom = 2.0;
        v.center = [32.0, 32.0];
        v.doc_size = [64, 64];
        v.zoom_animating = true;
        v.display_camera = Some((1.0, [32.0, 32.0]));
        v.zoom_transition = Some(crate::state::ZoomTransition { from: (1.0, [32.0, 32.0]), target: (2.0, [32.0, 32.0]), started: 0.0 });
        let view = v.clone();
        let ctx = egui::Context::default();
        let tex = ensure_texture(&mut app, &ctx, 0, None).unwrap().0;
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(500.0, 400.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(rect), time: Some(0.1), ..Default::default() }, |ui| {
            canvas_view(&mut app, ui, 0, rect, view.clone(), true);
        });
        out.textures_delta.clear();
        let mesh = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == tex => Some(mesh),
                _ => None,
            })
            .unwrap();
        let min = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::INFINITY, f32::min);
        let max = mesh.vertices.iter().map(|v| v.pos.x).fold(f32::NEG_INFINITY, f32::max);
        let shown = app.ui.views[0].display_camera.unwrap().0;
        assert!(shown > 1.0 && shown < 2.0, "{tool:?}: animation is between endpoints");
        assert!(((max - min) - 64.0 * shown).abs() < 0.01, "{tool:?}: image must use the animated camera, width {} at zoom {shown}", max - min);
    }
}

/// Painting a Line Weight layer's second mask: the weight under the stroke thins on the canvas
/// while the stroke is drawn (its thread's result comes in as a step of the live stroke), and the
/// commit, which reuses the shown pixels, redraws every pixel of weight that changed (user
/// report: the second mask often didn't update after a stroke, and should while it is drawn).
#[test]
fn painting_a_line_weight_layer_s_second_mask_updates_the_weight_while_drawn_and_after() {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "background": "white"})).unwrap();
    app.run("layer.new.layer", json!({"name": "Lines"})).unwrap();
    let lines = app.session.active().unwrap().active_layer.unwrap();
    app.session
        .edit("ink", |doc, _| {
            let surf = doc.layer_mut(lines).unwrap().surface_mut().unwrap();
            surf.fill_rect(photocraft_geom::Rect::new(20, 98, 180, 102), &[0.0, 0.0, 0.0, 1.0]);
            surf.fill_rect(photocraft_geom::Rect::new(98, 100, 102, 180), &[0.0, 0.0, 0.0, 1.0]);
            Ok(())
        })
        .unwrap();
    let r = app.run(photocraft_engine::line_weight_cmds::NEW_ID, json!({"straight": 1.0})).unwrap();
    let weight = photocraft_doc::LayerId(r["layer"].as_u64().unwrap());
    app.run(photocraft_engine::second_mask_cmds::ADD, json!({"layer": weight.0})).unwrap();
    app.run("tools.setColors", json!({"foreground": "#000000"})).unwrap();
    app.run("tools.setBrush", json!({"brush": {"size": 5, "hardness": 1.0, "smoothing": {"amount": 0.0}}})).unwrap();
    app.ui.tool = Tool::Brush;
    app.ui.mask_target = true;
    app.ui.second_mask_target = true;
    assert_eq!(paint_target(&app), json!("secondMask"));
    let before = app.session.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
    app.sync_views();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(900.0, 640.0)).build_ui_state(
        |ui, app: &mut PhotocraftApp| {
            if !ui.ctx().fonts(|fonts| fonts.families().contains(&egui::FontFamily::Name("medium".into()))) {
                return;
            }
            egui::CentralPanel::default().show(ui, |ui| document_area(app, ui));
        },
        app,
    );
    PhotocraftApp::setup_context(&h.ctx, Default::default());
    h.run_steps(3);
    // Black hides: targeting a mask may have set the colours.
    h.state_mut().run("tools.setColors", json!({"foreground": "#000000"})).unwrap();
    h.run_steps(1);
    // The bar's left part, in screen points.
    let xf = ViewXform::active(h.state()).unwrap();
    let (a, b) = (xf.to_screen(30.5, 100.5), xf.to_screen(70.5, 100.5));
    h.input_mut().events.push(egui::Event::PointerMoved(a));
    h.input_mut().events.push(egui::Event::PointerButton { pos: a, button: PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run_steps(1);
    for k in 1..=8 {
        h.input_mut().events.push(egui::Event::PointerMoved(a + (b - a) * (k as f32 / 8.0)));
        h.run_steps(1);
    }
    let near =
        |m: &photocraft_doc::LayerMask| (40..=60).flat_map(|x| (102..=108).map(move |y| (x, y))).map(|(x, y)| m.surface.sample_channel(x, y, 0)).sum::<f32>();
    let full = near(&before);
    // The pen held still: the weight comes in as its thread finishes.
    let start = std::time::Instant::now();
    let live_weight = |h: &egui_kittest::Harness<'_, PhotocraftApp>| {
        let live = h.state().live_stroke.as_ref().expect("still painting");
        near(&live.stroke.doc().layer(weight).unwrap().mask.clone().unwrap())
    };
    while live_weight(&h) > full * 0.2 && start.elapsed().as_secs() < 30 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.run_steps(1);
    }
    assert!(live_weight(&h) < full * 0.2, "thinned while drawn: {full} → {}", live_weight(&h));
    // The canvas shows the step that brought it in.
    let key = h.state().live_stroke.as_ref().unwrap().display_key();
    let doc = h.state().live_stroke.as_ref().unwrap().stroke.doc().clone();
    let (_, display) = canvas_display(h.state_mut(), &doc, None);
    assert_eq!(h.state().canvases.values().next().unwrap().tex_preview_key, key ^ display, "the canvas shows the live weight");
    h.input_mut().events.push(egui::Event::PointerButton { pos: b, button: PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(1);
    let app = h.state();
    let c = app.committed_stroke.as_ref().expect("release reuses the shown pixels");
    let after = app.session.active().unwrap().doc.layer(weight).unwrap().mask.clone().unwrap();
    assert!(near(&after) < full * 0.2, "thinned at the commit");
    for y in 0..200 {
        for x in 0..200 {
            if (before.surface.sample_channel(x, y, 0) - after.surface.sample_channel(x, y, 0)).abs() > 0.002 {
                assert!(c.relayout.contains(x, y), "weight changed at ({x}, {y}) outside the redraw {:?}", c.relayout);
            }
        }
    }
}

/// Painting a Blur layer's mask changes the blur as far as it reads past the stroke: the live
/// stroke's redraw covers that, for the layer mask and for a second mask that sets the strength. So
/// does it for Clean Greys, whose second mask says where its Complete Clean goes.
#[test]
fn painting_a_blur_layer_s_masks_redraws_what_the_blur_reads() {
    for (greys, second) in [(false, false), (false, true), (true, true)] {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200, "background": "white"})).unwrap();
        app.session
            .edit("stripes", |doc, _| {
                let surf = doc.layers[0].surface_mut().unwrap();
                for x in (0..200).step_by(6) {
                    if greys {
                        // Grain: gone with Complete Clean, left without it.
                        (0..200).step_by(6).for_each(|y| surf.fill_rect(photocraft_geom::Rect::new(x, y, x + 2, y + 2), &[0.5, 0.5, 0.5, 1.0]));
                        continue;
                    }
                    surf.fill_rect(photocraft_geom::Rect::new(x, 0, x + 2, 200), &[0.0, 0.0, 0.0, 1.0]);
                }
                Ok(())
            })
            .unwrap();
        if greys {
            app.run("layer.newAdjustmentLayer.cleanGreys", json!({"darkest": 15, "lineWidth": 10, "complete": true})).unwrap();
        } else {
            app.run("layer.newAdjustmentLayer.blur", json!({"radius": 8, "secondMaskAmount": second})).unwrap();
        }
        if second && !greys {
            let id = app.session.active().unwrap().active_layer.unwrap();
            app.run(photocraft_engine::second_mask_cmds::ADD, json!({"layer": id.0})).unwrap();
        }
        app.run("tools.setBrush", json!({"brush": {"size": 12, "hardness": 1.0, "smoothing": {"amount": 0.0}}})).unwrap();
        app.ui.tool = Tool::Brush;
        (app.ui.mask_target, app.ui.second_mask_target) = (true, second);
        app.sync_views();
        let mut h = egui_kittest::Harness::builder().with_size(vec2(900.0, 640.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                if !ui.ctx().fonts(|fonts| fonts.families().contains(&egui::FontFamily::Name("medium".into()))) {
                    return;
                }
                egui::CentralPanel::default().show(ui, |ui| document_area(app, ui));
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, Default::default());
        h.run_steps(3);
        h.state_mut().run("tools.setColors", json!({"foreground": "#000000"})).unwrap();
        h.run_steps(1);
        let before = h.state().session.active().unwrap().doc.clone();
        let revision = h.state().session.active().unwrap().revision;
        let xf = ViewXform::active(h.state()).unwrap();
        let at = xf.to_screen(100.5, 100.5);
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.input_mut().events.push(egui::Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        let app = h.state();
        let live = app.live_stroke.as_ref().expect("painting");
        let redraw = damage_since(app, 0, (revision, 0), (revision, live.display_key()), 0, (revision, None)).expect("only a part is redrawn");
        let (a, b) = (photocraft_compose::flatten(&before), photocraft_compose::flatten(live.stroke.doc()));
        let mut changed = 0;
        for y in 0..200 {
            for x in 0..200 {
                if a.get(x, y) != b.get(x, y) {
                    changed += 1;
                    assert!(redraw.contains(x, y), "second {second}: ({x}, {y}) changed outside the redraw {redraw:?}");
                }
            }
        }
        let least = if greys { 10 } else { 100 };
        assert!(changed > least, "greys {greys}, second {second}: the stroke shows ({changed} px)");
    }
}
