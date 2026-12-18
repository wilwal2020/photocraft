//! A Ctrl+Alt drag of layer rows onto another row gives that layer (and, for several, the ones
//! above it) the dragged layers' properties, leaving the dragged layers where they are (user
//! request, 2026-11-30).

use egui::{Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use photocraft_doc::LayerId;
use serde_json::json;

use crate::PhotocraftApp;
use crate::layer_row_ui::{RowRects, recorded};

/// `t1`, `t2`, then `a` (40 %, Multiply) and `b` (70 %, Screen) above them; `a` and `b` selected.
fn harness() -> (Harness<'static, PhotocraftApp>, [LayerId; 4]) {
    let mut s = photocraft_engine::Session::new();
    s.execute("file.new", json!({"width": 64, "height": 48})).unwrap();
    let id = |s: &mut photocraft_engine::Session, name: &str| LayerId(s.execute("layer.new.layer", json!({"name": name})).unwrap()["layer"].as_u64().unwrap());
    let t1 = id(&mut s, "t1");
    let t2 = id(&mut s, "t2");
    let a = id(&mut s, "a");
    s.execute("layer.setProps", json!({"layer": a.0, "opacity": 0.4, "blend": "multiply"})).unwrap();
    let b = id(&mut s, "b");
    s.execute("layer.setProps", json!({"layer": b.0, "opacity": 0.7, "blend": "screen"})).unwrap();
    photocraft_engine::layer_multi_cmds::set_selection(&mut s, vec![a, b], Some(b), Some(a)).unwrap();
    let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_max_steps(64).build_eframe(move |cc| {
        PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
        PhotocraftApp::new(s, crate::Services::default())
    });
    h.run_steps(8);
    (h, [t1, t2, a, b])
}

fn row(h: &Harness<'_, PhotocraftApp>, id: LayerId) -> RowRects {
    recorded(&h.ctx).into_iter().find(|r| r.layer == id.0).unwrap()
}

fn drag(h: &mut Harness<'_, PhotocraftApp>, from: Pos2, to: Pos2, modifiers: Modifiers) {
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.hover_at(from);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers });
    h.run_steps(1);
    for i in 1..=6 {
        h.hover_at(from + (to - from) * (i as f32 / 6.0));
        h.run_steps(1);
    }
    h.event(egui::Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers });
    h.run_steps(1);
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(3);
}

#[test]
fn ctrl_alt_dragging_two_layers_onto_another_gives_it_and_the_one_above_their_properties() {
    let (mut h, [t1, t2, a, b]) = harness();
    let order = |h: &Harness<'_, PhotocraftApp>| h.state().session.active().unwrap().doc.layers.iter().map(|l| l.id).collect::<Vec<_>>();
    let before = order(&h);
    let steps = h.state().session.active().unwrap().history.past_len();
    let from = row(&h, a).row.center();
    let to = row(&h, t1).row.center();
    drag(&mut h, from, to, Modifiers::COMMAND | Modifiers::ALT);
    let doc = &h.state().session.active().unwrap().doc;
    let op = |id: LayerId| doc.layer(id).unwrap().opacity;
    assert!(
        (op(t1) - 0.4).abs() < 1e-3,
        "t1 takes a's opacity, got {}; status {:?}; selected {:?}",
        op(t1),
        h.state().ui.status,
        h.state().session.active().unwrap().selected_layers()
    );
    assert!((op(t2) - 0.7).abs() < 1e-3, "t2 takes b's opacity, got {}", op(t2));
    assert_eq!(doc.layer(t1).unwrap().blend, photocraft_color::BlendMode::Multiply);
    assert!((op(a) - 0.4).abs() < 1e-3 && (op(b) - 0.7).abs() < 1e-3, "a and b keep theirs");
    assert_eq!(order(&h), before, "nothing moved");
    assert_eq!(h.state().session.active().unwrap().history.past_len(), steps + 1, "one history step");
}
