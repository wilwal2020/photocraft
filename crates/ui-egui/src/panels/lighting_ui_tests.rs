use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use photocraft_doc::lighting::{LightKind, LightRig};

use crate::canvas::ToolEvent;
use crate::state::Tool;

/// A page with a skin-coloured disc as a flat (radius 16 at (60, 60)) and a Lighting group over
/// it (no depth model: the flats alone), active.
fn session() -> photocraft_engine::Session {
    let mut session = photocraft_engine::Session::new();
    session.execute("file.new", json!({"width": 120, "height": 120, "background": "white"})).unwrap();
    session
        .edit("flat", |doc, _| {
            let mut l = photocraft_doc::Layer::new(
                "Face",
                photocraft_doc::LayerContent::Fill(photocraft_doc::Fill::Solid(photocraft_color::Color::rgb(0.95, 0.8, 0.7))),
            );
            let mut m = photocraft_doc::LayerMask::hide_all();
            let px: Vec<f32> = (0..120 * 120).map(|k| if ((k % 120 - 60) as f32).hypot((k / 120 - 60) as f32) <= 16.0 { 1.0 } else { 0.0 }).collect();
            m.surface.write_region(photocraft_geom::Rect::new(0, 0, 120, 120), &px);
            l.mask = Some(m);
            doc.layers.push(l);
            Ok(())
        })
        .unwrap();
    session.execute(photocraft_engine::lighting_cmds::NEW_ID, json!({"localDepth": false})).unwrap();
    session
}

fn rig(app: &PhotocraftApp) -> Option<LightRig> {
    let s = app.session.active().unwrap();
    s.doc.layer(s.active_layer.unwrap()).unwrap().lighting.as_deref().cloned()
}

fn harness(theme: crate::theme::ThemeKind) -> Harness<'static, PhotocraftApp> {
    let mut app = PhotocraftApp::new(session(), crate::Services::default());
    app.ui.panels.properties = true;
    app.last_canvas_rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 2400.0));
    let mut h = Harness::builder().with_size(vec2(800.0, 2400.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, app: &mut PhotocraftApp| {
            if ui.ctx().fonts(|f| f.families().contains(&egui::FontFamily::Name("semibold".into()))) {
                if Tokens::get(ui.ctx()).pro {
                    properties_body(app, ui);
                } else {
                    properties_window(app, ui.ctx());
                }
            }
        },
        app,
    );
    PhotocraftApp::setup_context(&h.ctx, theme);
    h.run_steps(4);
    h
}

#[test]
fn the_lighting_section_shows_and_drives_the_settings_in_both_themes() {
    for theme in [crate::theme::ThemeKind::Pro, crate::theme::ThemeKind::Studio] {
        let mut h = harness(theme);
        for label in ["Shadow Size", "Shadow Tones", "Ambient Occlusion", "Occlusion From", "Refresh Maps", "Make Layers", "+ Rim", "Highlights"] {
            assert!(h.query_all_by_label(label).next().is_some(), "{theme:?}: {label}");
        }
        h.get_by_label("+ Rim").click();
        h.run_steps(4);
        assert!(rig(h.state()).unwrap().lights.iter().any(|l| l.kind == LightKind::Rim), "{theme:?}: a rim light");
        assert!(rig(h.state()).unwrap().highlights);
        h.get_by_label("Highlights").click();
        h.run_steps(4);
        assert!(!rig(h.state()).unwrap().highlights, "{theme:?}");
        h.get_by_label("Make Layers").click();
        h.run_steps(4);
        assert!(rig(h.state()).is_none(), "{theme:?}: made into layers");
    }
}

#[test]
fn dragging_the_sun_on_the_ring_aims_it_and_is_one_history_step() {
    let mut app = PhotocraftApp::new(session(), crate::Services::default());
    app.sync_views();
    app.ui.tool = Tool::Move;
    let r = rig(&app).unwrap();
    let (layer, sun) = (app.session.active().unwrap().active_layer.unwrap().0, r.lights[0].clone());
    let [cx, cy, rad] = r.ring;
    assert!(rad > 10.0, "the ring is placed round the figure: {:?}", r.ring);
    // Grab the sun's dot where it is drawn, and drag it to the ring's right edge: from the right,
    // from the side.
    let a = sun.angle.to_radians();
    let d = rad * (1.0 - sun.height / 90.0);
    let m = egui::Modifiers::NONE;
    let states = app.session.active().unwrap().history.past_len();
    crate::canvas::tool_event(&mut app, ToolEvent::Down { x: f64::from(cx + d * a.cos()), y: f64::from(cy - d * a.sin()), pressure: 1.0 }, m);
    for x in [cx, cx + rad * 0.5, cx + rad] {
        crate::canvas::tool_event(&mut app, ToolEvent::Move { x: f64::from(x), y: f64::from(cy), pressure: 1.0 }, m);
    }
    crate::canvas::tool_event(&mut app, ToolEvent::Up { x: f64::from(cx + rad), y: f64::from(cy) }, m);
    let now = rig(&app).unwrap().lights.into_iter().find(|l| l.id == sun.id).unwrap();
    assert!(now.angle.abs() < 1.0 && now.height.abs() < 1.0, "{} {}", now.angle, now.height);
    assert_eq!(app.session.active().unwrap().history.past_len(), states + 1, "one step");
    // Right-click on its dot: it casts no shadows, its shadow side stays; again: it casts them
    // again (user request, 2026-12-10).
    assert!(now.shades && now.shadows);
    assert!(crate::light_ring::right_click(&mut app, [cx + rad, cy], m));
    let off = rig(&app).unwrap().lights.into_iter().find(|l| l.id == sun.id).unwrap();
    assert!(off.shades && !off.shadows);
    assert!(crate::light_ring::right_click(&mut app, [cx + rad, cy], m));
    let on = rig(&app).unwrap().lights.into_iter().find(|l| l.id == sun.id).unwrap();
    assert!(on.shades && on.shadows);
    // Away from the dots, the ring takes no right-click (the canvas menu opens).
    assert!(!crate::light_ring::right_click(&mut app, [cx + rad * 0.3, cy + rad * 0.3], m));
    // A drag away from the ring's handles does nothing of the Move tool's (user request,
    // 2026-12-10: moving and scaling layers got in the way of the lights).
    assert!(crate::light_ring::owns_move(&app));
    let states = app.session.active().unwrap().history.past_len();
    // Clear of the middle, the edge and the dots, at this zoom's grab distance.
    let tol = 9.0 / app.point_zoom().max(0.01);
    let off = (rad + 3.0 * tol) * std::f32::consts::FRAC_1_SQRT_2;
    let (fx, fy) = (f64::from(cx - off), f64::from(cy + off));
    crate::canvas::tool_event(&mut app, ToolEvent::Down { x: fx, y: fy, pressure: 1.0 }, m);
    crate::canvas::tool_event(&mut app, ToolEvent::Move { x: fx + 30.0, y: fy + 20.0, pressure: 1.0 }, m);
    crate::canvas::tool_event(&mut app, ToolEvent::Up { x: fx + 30.0, y: fy + 20.0 }, m);
    assert_eq!(app.session.active().unwrap().history.past_len(), states, "nothing moved: {:?}", app.session.active().unwrap().history.undo_label());
    assert!(app.drag.is_none());
    assert_eq!(app.session.active().unwrap().active_layer.map(|l| l.0), Some(layer));
}
