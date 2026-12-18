//! Clean Greys (PhotoCraft's own adjustment layer): every flat grey and grey gradient beneath white
//! at once, the lines kept (see `photocraft_compose::adjust::greys`).

use super::basic::sliders;
use super::blur::{add_second_mask, check};
use super::{Edit, LayerId, PhotocraftApp, RichText, Tokens, Value, flag, json, widgets};
use photocraft_doc::adjust::CleanGreys;

pub(crate) fn greys(ui: &mut egui::Ui, v: &mut Value) -> Edit {
    let t = Tokens::get(ui.ctx());
    let d = CleanGreys::default();
    let mut e = Edit::default();
    let hint = |ui: &mut egui::Ui, s: &str| ui.label(RichText::new(s).color(t.text_faint).size(11.0));
    ui.label(
        RichText::new(tl!("Turns every grey beneath white, dark and light ones and gradients, and keeps the lines. Paint the mask black to keep a grey."))
            .color(t.text_dim)
            .size(11.0),
    );
    ui.add_space(4.0);
    e.add(sliders(ui, v, &[("darkest", tl!("Darkest Grey"), 2.0, 90.0, d.darkest * 100.0, "%", None)]));
    hint(ui, tl!("Anything darker stays black. Lower it if a dark grey turns black, raise it if blacks turn white."));
    ui.add_space(4.0);
    e.add(sliders(ui, v, &[("lineWidth", tl!("Line Width"), 2.0, CleanGreys::MAX_LINE, d.line_width, " px", None)]));
    hint(ui, tl!("The widest grey line to keep. Raise it if thick lines come out hollow, lower it if greys stay between lines."));
    ui.add_space(4.0);
    e.add(sliders(ui, v, &[("faint", tl!("Remove Faint Marks"), 0.0, 100.0, d.faint * 100.0, "%", None)]));
    hint(ui, tl!("Fades grain, texture and leftovers. High values take faint lines too."));
    ui.add_space(4.0);
    e.add(check(
        ui,
        v,
        "complete",
        d.complete,
        tl!("Complete Clean"),
        tl!("Removes grain, speckles and texture altogether, and keeps only strokes and nearly black marks."),
    ));
    if flag(v, "complete", d.complete) {
        hint(
            ui,
            tl!("Works where the layer's second mask is white. Where you paint that mask black, the normal cleaning stays, so faint lines it would take are kept."),
        );
        ui.add_space(4.0);
        e.add(sliders(ui, v, &[("intensity", tl!("Intensity"), 0.0, 100.0, d.intensity * 100.0, "%", None)]));
        hint(ui, tl!("How much the complete clean takes. Raise it if grain or grey lines are left, lower it if thin lines break up."));
        ui.add_space(4.0);
        e.add(sliders(ui, v, &[("dots", tl!("Remove Dots"), 0.0, CleanGreys::MAX_DOT, d.dots, " px", None)]));
        hint(ui, tl!("Also takes black specks and screentone dots up to this size. At 0 they stay."));
    }
    ui.add_space(4.0);
    e.add(sliders(ui, v, &[("strength", tl!("Line Strength"), -100.0, 100.0, d.strength * 100.0, "%", None)]));
    ui.add_space(6.0);
    e.add(check(
        ui,
        v,
        "keepColors",
        d.keep_colors,
        tl!("Keep Colors"),
        tl!("Leaves coloured areas as they are. Off: everything becomes black lines on white, as for a yellowed scan."),
    ));
    e
}

/// While Complete Clean is on: Invert Complete Clean Mask, to paint in only the spots that need it
/// instead of painting out the others, or a button that adds the mask again if it was deleted.
pub(super) fn complete_row(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId, v: &Value) {
    if !flag(v, "complete", false) {
        return;
    }
    let Some(has) = app.session.active().and_then(|s| s.doc.layer(id)).map(|l| l.second_mask.is_some()) else { return };
    ui.add_space(4.0);
    let w = ui.available_width();
    if !has {
        if widgets::secondary_button(ui, tl!("Add Complete Clean Mask"), w).clicked() {
            add_second_mask(app, id);
        }
        return;
    }
    let invert = widgets::secondary_button(ui, tl!("Invert Complete Clean Mask"), w)
        .on_hover_text(tl!("Black becomes white and back: from everywhere to nowhere, then paint white where you want the complete clean."));
    if invert.clicked() {
        match app.run("image.adjustments.invert", json!({"layer": id.0, "target": "secondMask"})) {
            Ok(_) => target_second_mask(app, id),
            Err(err) => {
                app.ui.status = err;
                app.ui.status_error = true;
            }
        }
    }
}

/// The brush paints on layer `id`'s second mask, with its settings still in Properties.
pub(super) fn target_second_mask(app: &mut PhotocraftApp, id: LayerId) {
    (app.ui.mask_target, app.ui.second_mask_target, app.ui.vector_mask_target) = (true, true, false);
    app.ui.properties_layer = Some(id.0);
}

/// Under the settings: Auto, which fits Darkest Grey and Line Width to what is beneath.
pub(super) fn auto_row(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId) {
    ui.add_space(4.0);
    let auto = widgets::secondary_button(ui, tl!("Auto"), ui.available_width())
        .on_hover_text(tl!("Sets Darkest Grey and Line Width from the page beneath, as a new layer does."));
    if auto.clicked()
        && let Err(err) = app.run(photocraft_engine::greys_cmds::AUTO, json!({"layer": id.0}))
    {
        app.ui.status = err;
        app.ui.status_error = true;
    }
}
