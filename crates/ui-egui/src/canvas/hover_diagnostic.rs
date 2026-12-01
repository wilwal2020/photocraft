//! Why the canvas isn't hovered when the pointer is over it (user report, 2026-11-30: after the
//! PC sat idle, the canvas showed the arrow instead of the tool's cursor and the wheel didn't
//! zoom until a restart; drawing and the menus still worked). The canvas takes the tool cursor
//! and the wheel only while egui says it is hovered, so something sat over it or held the
//! input: a dialog, a modal, a popup, another layer. This logs what, once the pointer has rested
//! over the canvas unhovered for a moment, at most every 30 seconds.

use egui::{Context, Rect, Response};

/// Seconds the pointer stays over the canvas, unhovered and with no button down, before a report.
const AFTER_SECS: f64 = 1.5;
/// Seconds between reports.
const EVERY_SECS: f64 = 30.0;

#[derive(Clone, Copy, Default)]
struct Watch {
    since: Option<f64>,
    reported: Option<f64>,
}

/// What [`check`] reports: the state that keeps the canvas from being hovered.
pub(crate) fn describe(app: &crate::PhotocraftApp, ctx: &Context, pos: egui::Pos2) -> String {
    let dialogs: Vec<String> = app
        .ui
        .dialogs
        .iter()
        .map(|d| {
            let label = d.fields.get("__label").and_then(serde_json::Value::as_str).unwrap_or("");
            let keys: Vec<&str> = d.fields.keys().filter(|k| k.starts_with("__")).map(String::as_str).take(6).collect();
            format!("{:?} #{} {label:?} {keys:?}", d.kind, d.id)
        })
        .collect();
    let layer = ctx.layer_id_at(pos);
    let (focused, viewport_focused, any_down) = ctx.input(|i| (i.focused, i.viewport().focused, i.pointer.any_down()));
    format!(
        "canvas not hovered under the pointer at {pos:?}: top layer {layer:?}; dialogs {dialogs:?}; modal {}; popup {}; dragged {:?}; \
         focused widget {:?}; text edit {}; window focused {focused} (viewport {viewport_focused:?}); button down {any_down}; \
         layers dialog {}; discard {}; camera raw {}; workspace {}",
        !ctx.memory(|m| m.is_above_modal_layer(egui::LayerId::background())),
        egui::Popup::is_any_open(ctx),
        ctx.dragged_id(),
        ctx.memory(|m| m.focused()),
        ctx.text_edit_focused(),
        app.ui.layers_panel_dialog.is_some(),
        app.discard.is_some(),
        app.camera_raw.is_some(),
        crate::distort_ui::modal_workspace(app).is_some(),
    )
}

/// Log, now and then, why the canvas `response` (over `rect`) isn't hovered while the pointer
/// rests over it.
/// Only the active document's canvas (`idx`) is watched.
pub(crate) fn check(app: &crate::PhotocraftApp, ctx: &Context, idx: usize, rect: Rect, response: &Response) {
    if app.session.active_index() != Some(idx) {
        return;
    }
    let key = egui::Id::unique("pc-canvas-hover-diagnostic");
    let (pos, now, any_down) = ctx.input(|i| (i.pointer.hover_pos(), i.time, i.pointer.any_down()));
    let mut w = ctx.data(|d| d.get_temp::<Watch>(key)).unwrap_or_default();
    let stuck = pos.filter(|p| rect.contains(*p) && !any_down && !response.hovered());
    match stuck {
        None => w.since = None,
        Some(p) => {
            let since = *w.since.get_or_insert(now);
            if now - since >= AFTER_SECS && w.reported.is_none_or(|t| now - t >= EVERY_SECS) {
                w.reported = Some(now);
                log::warn!("{}", describe(app, ctx, p));
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(key, w));
}

#[cfg(test)]
mod tests {
    /// The report names an open dialog and the window's focus, the states that leave the canvas
    /// unhovered.
    #[test]
    fn the_report_names_open_dialogs_and_focus() {
        let mut app = crate::PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        let mut fields = serde_json::Map::new();
        fields.insert("__label".into(), serde_json::json!("Save"));
        app.ui.open_dialog(crate::state::DialogKind::Command, fields);
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| text = super::describe(&app, ui.ctx(), egui::pos2(10.0, 10.0)));
        out.textures_delta.clear();
        assert!(text.contains("Command #1") && text.contains("Save"), "{text}");
        assert!(text.contains("window focused"), "{text}");
    }
}
