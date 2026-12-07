use super::*;
use egui_kittest::{Harness, kittest::Queryable};

/// A page with a T of line art and a Line Weight layer made from it, active, in the Properties
/// panel.
fn harness(theme: crate::theme::ThemeKind) -> Harness<'static, PhotocraftApp> {
    let mut session = photocraft_engine::Session::new();
    session.execute("file.new", json!({"width": 120, "height": 120, "background": "white"})).unwrap();
    session.execute("layer.new.layer", json!({"name": "Lines"})).unwrap();
    let lines = session.active().unwrap().active_layer.unwrap();
    session
        .edit("ink", |doc, _| {
            let surf = doc.layer_mut(lines).unwrap().surface_mut().unwrap();
            surf.fill_rect(photocraft_geom::Rect::new(10, 58, 110, 62), &[0.0, 0.0, 0.0, 1.0]);
            surf.fill_rect(photocraft_geom::Rect::new(58, 60, 62, 110), &[0.0, 0.0, 0.0, 1.0]);
            Ok(())
        })
        .unwrap();
    session.execute(photocraft_engine::line_weight_cmds::NEW_ID, json!({})).unwrap();
    let mut app = PhotocraftApp::new(session, crate::Services::default());
    app.ui.panels.properties = true;
    app.last_canvas_rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 1800.0));
    let mut h = Harness::builder().with_size(vec2(800.0, 1800.0)).with_step_dt(1.0 / 60.0).build_ui_state(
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

fn settings(h: &Harness<'_, PhotocraftApp>) -> Option<photocraft_doc::LineWeight> {
    let s = h.state().session.active().unwrap();
    s.doc.layer(s.active_layer.unwrap()).unwrap().line_weight.as_deref().cloned()
}

#[test]
fn the_line_weight_section_shows_and_drives_the_settings_in_both_themes() {
    for theme in [crate::theme::ThemeKind::Pro, crate::theme::ThemeKind::Studio] {
        let mut h = harness(theme);
        for label in ["Joins", "Curves", "Keep Points Sharper Than", "Hatching", "Show Detection", "Unlink"] {
            assert!(h.query_all_by_label(label).next().is_some(), "{theme:?}: {label}");
        }
        assert!(settings(&h).unwrap().skip_hatching);
        h.get_by_label("Hatching").click();
        h.run_steps(4);
        assert!(!settings(&h).unwrap().skip_hatching, "{theme:?}: the checkbox runs layer.lineWeight.set");
        h.get_by_label("Unlink").click();
        h.run_steps(4);
        assert!(settings(&h).is_none(), "{theme:?}: unlinked");
        assert!(h.query_all_by_label("Show Detection").next().is_none());
    }
}

/// Line Weight joins Photoshop's Layer › New Fill Layer submenu after Pattern, enabled on line
/// art and not on a Line Weight layer.
#[test]
fn line_weight_sits_in_new_fill_layer_after_pattern() {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 32, "height": 32})).unwrap();
    app.run("layer.new.layer", json!({})).unwrap();
    let items = crate::menus::menu_items(&app);
    let at = |id: &str| items.iter().position(|i| i.id == id).unwrap_or_else(|| panic!("{id} missing"));
    let (pattern, weight) = (at("layer.newFillLayer.pattern"), at(photocraft_engine::line_weight_cmds::NEW_ID));
    assert_eq!(weight, pattern + 1);
    assert_eq!(items[weight].path, ["Layer", "New Fill Layer"]);
    assert!(items[weight].enabled);
    app.run(photocraft_engine::line_weight_cmds::NEW_ID, json!({})).unwrap();
    let items = crate::menus::menu_items(&app);
    assert!(!items.iter().find(|i| i.id == photocraft_engine::line_weight_cmds::NEW_ID).unwrap().enabled);
}

/// Bold sets every setting at once; Save… keeps the settings as a named preset in Preferences,
/// which the menu then shows by name and Delete removes.
#[test]
fn presets_set_the_settings_and_saved_ones_can_be_deleted() {
    let mut h = harness(crate::theme::ThemeKind::Pro);
    assert!(h.query_all_by_label("Smoothing").next().is_some());
    assert!(h.query_all_by_label("Corner Fill").next().is_none(), "Corner Fill is gone");
    // The row's label, then its menu.
    h.get_all_by_label("Preset:").last().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Bold").click();
    h.run_steps(4);
    let s = settings(&h).unwrap();
    assert!((s.strength - 1.6).abs() < 1e-4 && (s.max_add - 5.0).abs() < 1e-4, "{s:?}");
    h.get_by_label("Save…").click();
    h.run_steps(3);
    let field = || egui_kittest::kittest::by().label("Name:").role(egui::accesskit::Role::TextInput);
    h.get(field()).click();
    h.run_steps(1);
    h.get(field()).type_text("Mine");
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(4);
    let saved = crate::dialog_memory::adjust_presets(h.state(), "lineWeight");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].0, "Mine");
    assert!(saved[0].1.get("source").is_none(), "the line art layer is not part of a preset");
    assert!(h.query_by_label("Delete").is_some(), "the row shows the saved preset: Delete is offered only for one");
    h.get_by_label("Delete").click();
    h.run_steps(4);
    assert!(crate::dialog_memory::adjust_presets(h.state(), "lineWeight").is_empty());
}
