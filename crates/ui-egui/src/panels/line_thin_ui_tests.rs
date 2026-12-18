use super::*;
use egui_kittest::{Harness, kittest::Queryable};

/// A page with a T of line art (active, named "Lines") and a Line Thinning layer made from it.
fn session() -> (photocraft_engine::Session, photocraft_doc::LayerId) {
    let mut session = photocraft_engine::Session::new();
    session.execute("prefs.set", json!({"path": "interface.language", "value": "en"})).unwrap();
    session.execute("file.new", json!({"width": 120, "height": 120, "background": "white"})).unwrap();
    session.execute("layer.new.layer", json!({"name": "Lines"})).unwrap();
    let lines = session.active().unwrap().active_layer.unwrap();
    session
        .edit("ink", |doc, _| {
            let surf = doc.layer_mut(lines).unwrap().surface_mut().unwrap();
            surf.fill_rect(photocraft_geom::Rect::new(10, 56, 110, 64), &[0.0, 0.0, 0.0, 1.0]);
            surf.fill_rect(photocraft_geom::Rect::new(56, 60, 64, 110), &[0.0, 0.0, 0.0, 1.0]);
            Ok(())
        })
        .unwrap();
    session.execute(photocraft_engine::line_thin_cmds::NEW_ID, json!({})).unwrap();
    (session, lines)
}

/// The Properties panel on the Line Thinning layer.
fn harness(theme: crate::theme::ThemeKind) -> Harness<'static, PhotocraftApp> {
    let mut app = PhotocraftApp::new(session().0, crate::Services::default());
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

fn settings(h: &Harness<'_, PhotocraftApp>) -> Option<photocraft_doc::LineThin> {
    let s = h.state().session.active().unwrap();
    s.doc.layer(s.active_layer.unwrap()).unwrap().line_thin.as_deref().cloned()
}

#[test]
fn the_line_thinning_section_shows_and_drives_the_settings_in_both_themes() {
    for theme in [crate::theme::ThemeKind::Pro, crate::theme::ThemeKind::Studio] {
        let mut h = harness(theme);
        for label in ["Thinner By", "Leave Lines Up To", "Curve", "Taper Length", "Keep Joins Heavy", "Hatching"] {
            assert!(h.query_all_by_label(label).next().is_some(), "{theme:?}: {label}");
        }
        assert!(!settings(&h).unwrap().skip_hatching);
        h.get_by_label("Hatching").click();
        h.run_steps(4);
        assert!(settings(&h).unwrap().skip_hatching, "{theme:?}: the checkbox runs layer.lineThinning.set");
    }
}

/// User request: presets in Line Thinning, as Line Weight's. Strong sets its settings at once;
/// Save… keeps the settings as a named preset in Preferences (apart from Line Weight's), which
/// the menu then offers and Delete removes.
#[test]
fn presets_set_the_thinning_and_saved_ones_can_be_deleted() {
    let mut h = harness(crate::theme::ThemeKind::Pro);
    h.get_all_by_label("Preset:").last().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Strong").click();
    h.run_steps(4);
    let s = settings(&h).unwrap();
    assert!((s.amount - 4.0).abs() < 1e-4 && (s.most - 0.7).abs() < 1e-4, "{s:?}");
    h.get_by_label("Save…").click();
    h.run_steps(3);
    let field = || egui_kittest::kittest::by().label("Name:").role(egui::accesskit::Role::TextInput);
    h.get(field()).click();
    h.run_steps(1);
    h.get(field()).type_text("Inks");
    h.run_steps(2);
    h.get_by_label("Save").click();
    h.run_steps(4);
    let saved = crate::dialog_memory::adjust_presets(h.state(), "lineThinning");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].0, "Inks");
    assert!(saved[0].1.get("source").is_none(), "the line art layer is not part of a preset");
    assert!(crate::dialog_memory::adjust_presets(h.state(), "lineWeight").is_empty(), "kept apart from Line Weight's");
    // Back to Default, then the saved one from the menu.
    h.get_all_by_label("Preset:").last().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Default").click();
    h.run_steps(4);
    assert!((settings(&h).unwrap().amount - 2.0).abs() < 1e-4);
    h.get_all_by_label("Preset:").last().unwrap().click();
    h.run_steps(3);
    h.get_by_label("Inks").click();
    h.run_steps(4);
    assert!((settings(&h).unwrap().amount - 4.0).abs() < 1e-4);
    h.get_by_label("Delete").click();
    h.run_steps(4);
    assert!(crate::dialog_memory::adjust_presets(h.state(), "lineThinning").is_empty());
}

/// The graph's curve: no change up to the least width, all of the amount from the full width,
/// never more than the share allowed.
#[test]
fn the_width_graph_follows_the_settings() {
    let s = photocraft_doc::LineThin { amount: 4.0, most: 0.5, min_width: 2.0, full_width: 10.0, ..Default::default() };
    assert_eq!(crate::line_thin_ui::thinned_width(&s, 2.0), 2.0);
    assert!((crate::line_thin_ui::thinned_width(&s, 12.0) - 8.0).abs() < 1e-4);
    assert!((crate::line_thin_ui::thinned_width(&s, 6.0) - 4.0).abs() < 1e-4, "halfway: half the amount");
    let steep = photocraft_doc::LineThin { curve: 1.0, ..s.clone() };
    assert!(crate::line_thin_ui::thinned_width(&steep, 6.0) > 5.0, "a steeper curve spares thinner lines");
    let capped = photocraft_doc::LineThin { amount: 20.0, ..s };
    assert!((crate::line_thin_ui::thinned_width(&capped, 12.0) - 6.0).abs() < 1e-4, "at most half the width");
}

/// Line Thinning follows Line Weight in Layer › New Fill Layer, enabled on line art and not on
/// a Line Thinning layer.
#[test]
fn line_thinning_sits_after_line_weight_in_new_fill_layer() {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 32, "height": 32})).unwrap();
    app.run("layer.new.layer", json!({})).unwrap();
    let items = crate::menus::menu_items(&app);
    let at = |id: &str| items.iter().position(|i| i.id == id).unwrap_or_else(|| panic!("{id} missing"));
    let (weight, thin) = (at(photocraft_engine::line_weight_cmds::NEW_ID), at(photocraft_engine::line_thin_cmds::NEW_ID));
    assert_eq!(thin, weight + 1);
    assert_eq!(items[thin].path, ["Layer", "New Fill Layer"]);
    assert!(items[thin].enabled);
    app.run(photocraft_engine::line_thin_cmds::NEW_ID, json!({})).unwrap();
    let items = crate::menus::menu_items(&app);
    assert!(!items.iter().find(|i| i.id == photocraft_engine::line_thin_cmds::NEW_ID).unwrap().enabled);
}

/// The line art, its Line Thinning and its Line Weight layer each show the line-art link, in the
/// same colour; the Background doesn't.
#[test]
fn connected_layers_show_the_line_art_link() {
    let (mut session, lines) = session();
    session.execute("layer.select", json!({"layer": lines.0, "mode": "replace"})).unwrap();
    session.execute(photocraft_engine::line_weight_cmds::NEW_ID, json!({})).unwrap();
    let mut h = Harness::builder().with_size(vec2(360.0, 300.0)).build_ui_state(
        |ui, app: &mut PhotocraftApp| {
            if !ui.ctx().fonts(|fonts| fonts.families().contains(&egui::FontFamily::Name("medium".into()))) {
                return;
            }
            crate::i18n::with_language(crate::i18n::Lang::EN, || {
                app.ppp = ui.ctx().pixels_per_point();
                super::layers(app, ui);
            });
        },
        PhotocraftApp::new(session, Default::default()),
    );
    PhotocraftApp::setup_context(&h.ctx, crate::theme::ThemeKind::Pro);
    h.run_steps(4);
    let doc = h.state().session.active().unwrap().doc.clone();
    let rows = crate::layer_row_ui::recorded(&h.ctx);
    let linked =
        |id: u64| rows.iter().find(|r| r.layer == id).is_some_and(|r| r.indicators.iter().any(|(k, _)| *k == crate::layer_row_ui::Indicator::LineLink));
    let mut colors = Vec::new();
    for l in &doc.layers {
        let expect = l.name != "Background";
        assert_eq!(linked(l.id.0), expect, "{}", l.name);
        if expect {
            colors.push(crate::layer_row_ui::line_link(&h.ctx, &doc, l).unwrap().color);
        }
    }
    assert_eq!(colors.len(), 3);
    assert!(colors.windows(2).all(|w| w[0] == w[1]), "one colour for the set");
    let art = crate::layer_row_ui::line_link(&h.ctx, &doc, doc.layer(lines).unwrap()).unwrap();
    assert!(art.tip.contains("Line Thinning") && art.tip.contains("Line Weight"), "{}", art.tip);
    h.run_steps(1);
}
