//! The dialogs of the Nano Banana features of 2026-12-09: Generative Fill's new object and
//! whole-page options, and Layer › Split into Layers.

use egui::vec2;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;

use crate::PhotocraftApp;

fn harness(select: bool) -> Harness<'static, PhotocraftApp> {
    let mut s = photocraft_engine::Session::new();
    s.execute("file.new", json!({"width": 100, "height": 60})).unwrap();
    if select {
        s.execute("select.rect", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64).build_eframe(move |cc| {
        PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
        PhotocraftApp::new(s, crate::Services::default())
    });
    h.run_steps(4);
    h
}

fn set(h: &mut Harness<'static, PhotocraftApp>, key: &str, v: serde_json::Value) {
    if let Some(d) = h.state_mut().ui.dialogs.last_mut() {
        d.fields.insert(key.into(), v);
    }
    h.run_steps(4);
}

/// The new-object checkbox shows only for Nano Banana 3, the keep-sharp dropdown for either Nano
/// Banana (not with a new object); hidden, they go back to their defaults, so a local model never
/// gets them.
#[test]
fn generative_fills_nano_banana_options_show_only_for_nano_banana() {
    let mut h = harness(true);
    let ctx = h.ctx.clone();
    crate::menus::invoke(h.state_mut(), &ctx, "edit.generativeFill", json!({})).unwrap();
    h.run_steps(6);
    let object = "New object on its own layer (cut out)";
    let sharp = "Keep unchanged parts sharp";
    let shown = |h: &Harness<'static, PhotocraftApp>, label: &str| h.query_all_by_label(label).next().is_some();
    set(&mut h, "model", json!("lama"));
    assert!(!shown(&h, object) && !shown(&h, sharp));
    set(&mut h, "model", json!("nanoBanana"));
    assert!(!shown(&h, object) && shown(&h, sharp));
    set(&mut h, "model", json!("nanoBanana3"));
    assert!(shown(&h, object));
    set(&mut h, "onlyChanged", json!("always"));
    set(&mut h, "object", json!(true));
    assert!(!shown(&h, sharp), "a new object keeps nothing of the page");
    set(&mut h, "model", json!("lama"));
    let fields = &h.state().ui.dialogs.last().unwrap().fields;
    assert_eq!((&fields["object"], &fields["onlyChanged"]), (&json!(false), &json!("auto")));
}

/// Split into Layers asks for notes and whether to fill behind, and says what it costs before
/// anything is sent.
#[test]
fn split_into_layers_opens_a_dialog_with_the_price() {
    let mut h = harness(false);
    let ctx = h.ctx.clone();
    crate::menus::invoke(h.state_mut(), &ctx, "layer.splitIntoLayers", json!({})).unwrap();
    h.run_steps(6);
    let fields = &h.state().ui.dialogs.last().expect("the dialog opened").fields;
    assert_eq!((fields.get("prompt"), fields.get("method"), fields.get("fillBehind")), (Some(&json!("")), Some(&json!("complete")), Some(&json!(true))));
    let note = fields["__note"].as_str().unwrap().to_string();
    let both = crate::ai_funds_ui::price(photocraft_engine::split_layers_cmds::price(true, (100, 60)).0);
    let complete = crate::ai_funds_ui::price(photocraft_engine::split_layers_cmds::price_layers().1);
    assert!(note.contains(&both) && note.contains(&complete) && note.contains("sent to Google"), "{note}");
    assert!(h.query_all_by_label("Notes (optional)").next().is_some());
    let fill = "Fill in behind the figures";
    assert!(h.query_all_by_label(fill).next().is_none(), "complete layers are always drawn behind");
    set(&mut h, "fillBehind", json!(false));
    assert_eq!(h.state().ui.dialogs.last().unwrap().fields["fillBehind"], json!(true));
    set(&mut h, "method", json!("map"));
    assert!(h.query_all_by_label(fill).next().is_some());
    if let Ok(path) = std::env::var("PHOTOCRAFT_DIALOG_SHOT") {
        h.render().unwrap().save(path).unwrap();
    }
}
