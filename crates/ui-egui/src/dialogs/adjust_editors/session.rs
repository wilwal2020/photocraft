use super::basic::reset_color_balance;
use super::curves::curves_picker_slots_id;
use super::gradient_map::{gradient_presets, is_gray, swatches};
use super::{Adjustment, EditorCx, HistSource, LayerId, PhotocraftApp, RichText, Tokens, Value, adjust_params, editor, json, needs_histogram, space_of, tone};
use egui::Rect;

/// Root of an adjustment layer's Properties editor view state in egui memory.
pub fn layer_mem(id: LayerId) -> egui::Id {
    egui::Id::unique(("adjust-layer", id.0))
}

/// Kinds whose Properties edits follow Photoshop's history and Reset (measured for Color Balance,
/// Photoshop 25.4): consecutive edits of the layer make one history step, and Reset first returns
/// to the settings the layer had when the panel started showing it.
fn photoshop_session(kind: &str) -> bool {
    kind == "colorBalance"
}

/// The `coalesce` key of a layer's Properties edits (one history step while they follow each
/// other, like Photoshop's "Modify … Layer").
pub fn properties_coalesce(id: LayerId) -> String {
    format!("properties-adjustment:{}", id.0)
}

/// A layer's Properties session: document, last pass drawn, the settings the panel found, and
/// whether the panel edited them since (or since the last Reset).
type Session = (u64, u64, Value, bool);

fn session_key(id: LayerId) -> egui::Id {
    layer_mem(id).with("session")
}

/// Remember the settings `id` (in document `doc`) had when the panel started showing it: kept
/// while it is drawn pass after pass, taken anew after a pass without it (another layer,
/// document or panel state shown).
fn track_session(ctx: &egui::Context, doc: u64, id: LayerId, committed: &Value) {
    let pass = ctx.cumulative_pass_nr();
    let kept: Option<Session> = ctx.data(|d| d.get_temp(session_key(id)));
    let (start, edited) = match kept {
        Some((d, last, v, e)) if d == doc && last.saturating_add(1) >= pass => (v, e),
        _ => (committed.clone(), false),
    };
    ctx.data_mut(|d| d.insert_temp(session_key(id), (doc, pass, start, edited)));
}

fn set_edited(ctx: &egui::Context, id: LayerId, edited: bool) {
    let kept: Option<Session> = ctx.data(|d| d.get_temp(session_key(id)));
    if let Some((doc, pass, start, _)) = kept {
        ctx.data_mut(|d| d.insert_temp(session_key(id), (doc, pass, start, edited)));
    }
}

/// The settings layer `id` of document `doc` had when the Properties panel started showing it,
/// if the panel has edited them since (or since the last Reset).
pub fn session_start(ctx: &egui::Context, doc: u64, id: LayerId) -> Option<Value> {
    let kept: Option<Session> = ctx.data(|d| d.get_temp(session_key(id)));
    kept.filter(|k| k.0 == doc && k.3).map(|k| k.2)
}

/// The Properties panel's Reset for an adjustment layer whose kind follows Photoshop's session
/// ([`photoshop_session`]): the `layer.setAdjustment` params, or None for other kinds. Edited in
/// the panel since it started showing the layer (or since the last Reset): back to the settings it
/// found (Tone choice kept); otherwise the defaults (Color Balance: [`reset_color_balance`]).
/// Either way part of the layer's edit step.
pub fn properties_reset(ctx: &egui::Context, doc: u64, id: LayerId, adj: &Adjustment) -> Option<Value> {
    let kind = photocraft_engine::commands::adjustment_kind(adj);
    if !photoshop_session(kind) {
        return None;
    }
    let mut v = match session_start(ctx, doc, id) {
        Some(start) => start,
        None => {
            let mut v = adjust_params::to_params(adj);
            reset_color_balance(ctx, layer_mem(id), &mut v);
            v
        }
    };
    set_edited(ctx, id, false);
    v["layer"] = json!(id.0);
    v["coalesce"] = json!(properties_coalesce(id));
    Some(v)
}

/// The Properties-panel editor of an adjustment layer: previews live (`app.live_adjust`) while a
/// control moves and commits one `layer.setAdjustment` per gesture.
pub fn layer_editor(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId, adj: &Adjustment) {
    layer_editor_in(app, ui, id, adj, false);
}

/// Whether layer `id` of the active document is a Gradient Map adjustment layer.
pub fn is_gradient_map(app: &PhotocraftApp, id: LayerId) -> bool {
    app.session
        .active()
        .and_then(|s| s.doc.layer(id))
        .is_some_and(|l| matches!(l.content, photocraft_doc::LayerContent::Adjustment(Adjustment::GradientMap { .. })))
}

/// The Gradient Editor dialog on Gradient Map layer `id`, which its Properties swatch opens
/// (`gradient_map::gradient_map_editor`). Each gesture is a history step as in the panel; Cancel
/// puts back the gradient the dialog opened with (one more step), OK keeps the edits. Returns
/// whether it closed.
pub fn gradient_map_window(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId) -> bool {
    let Some(adj) = app.session.active().and_then(|s| s.doc.layer(id)).and_then(|l| match &l.content {
        photocraft_doc::LayerContent::Adjustment(a @ Adjustment::GradientMap { .. }) => Some(a.clone()),
        _ => None,
    }) else {
        return true;
    };
    // The gradient as the dialog opened, kept for Cancel (taken anew at each opening).
    let opened_key = layer_mem(id).with("gm-editor-opened");
    let opening = crate::gradient_ui::opened_pass(app);
    let original = match ui.data(|d| d.get_temp::<(Option<u64>, Value)>(opened_key)) {
        Some((pass, v)) if pass == opening => v,
        _ => {
            let v = adjust_params::to_params(&adj);
            ui.data_mut(|d| d.insert_temp(opened_key, (opening, v.clone())));
            v
        }
    };
    let (ok, cancel) = layer_editor_in(app, ui, id, &adj, true);
    // Esc is Cancel, as in Photoshop's dialog (not while typing a name or a value).
    let cancel = cancel || !ok && ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ui.ctx().text_edit_focused();
    if cancel {
        app.live_adjust = None;
        if adjust_params::to_params(&adj) != original {
            let mut p = original;
            p["layer"] = json!(id.0);
            if let Err(err) = app.run("layer.setAdjustment", p) {
                app.ui.status = err;
            }
        }
    }
    let close = ok || cancel;
    if close {
        ui.data_mut(|d| d.remove::<(Option<u64>, Value)>(opened_key));
    }
    close
}

/// [`layer_editor`]; `window`: the Gradient Map's Gradient Editor dialog rather than the
/// Properties panel's compact editor. Returns the dialog's OK and Cancel.
fn layer_editor_in(app: &mut PhotocraftApp, ui: &mut egui::Ui, id: LayerId, adj: &Adjustment, window: bool) -> (bool, bool) {
    let t = Tokens::get(ui.ctx());
    let kind = photocraft_engine::commands::adjustment_kind(adj);
    match adj {
        Adjustment::ColorLookup { .. } => {
            crate::adjust_ui::color_lookup_editor(app, ui, id, adj);
            return (false, false);
        }
        Adjustment::Invert => {
            ui.label(RichText::new(tl!("Invert has no settings.")).color(t.text_faint));
            return (false, false);
        }
        Adjustment::Unsupported { psd_key, .. } => {
            let template = "This adjustment ({key}) is kept as imported and can't be edited yet.";
            ui.label(RichText::new(crate::i18n::fmt(tl!(template), &[("key", psd_key)])).color(t.text_faint));
            return (false, false);
        }
        _ => {}
    }
    let committed = adjust_params::to_params(adj);
    let session = photoshop_session(kind);
    if session && let Some(doc) = app.session.active().map(|s| s.doc.id.0) {
        track_session(ui.ctx(), doc, id, &committed);
    }
    let mut values = match &app.live_adjust {
        Some((l, v)) if *l == id => v.clone(),
        _ => committed.clone(),
    };
    let gray = app.session.active().is_some_and(|s| is_gray(s.doc.mode));
    let hist = needs_histogram(kind).then(|| tone::histograms(app, ui.ctx(), HistSource::BelowLayer(id), space_of(&values)));
    let cx = EditorCx {
        mem: layer_mem(id),
        hist,
        gray,
        swatches: swatches(app),
        gradients: gradient_presets(app, kind),
        dialog: false,
        dynamic_color_sliders: app.session.prefs().interface.dynamic_color_sliders,
        isolated_curve: None,
        presets: super::saved_presets(app, kind),
    };
    if kind == "levels" {
        crate::layer_picker::controls(app, ui, id);
    }
    let (mut ok, mut cancel) = (false, false);
    let e = match (kind, window) {
        ("gradientMap", false) => super::gradient_map::gradient_map_compact(ui, &mut values, &cx),
        ("gradientMap", true) => {
            let out = super::gradient_map::gradient_map_editor(ui, &mut values, &cx);
            (ok, cancel) = (out.ok, out.cancel);
            if let Some(p) = out.new_preset {
                match app.run("gradient.presets.new", p) {
                    Ok(r) => {
                        app.ui.status =
                            crate::i18n::fmt(tl!("Saved the gradient as \"{name}\""), &[("name", r.get("name").and_then(Value::as_str).unwrap_or(""))])
                    }
                    Err(err) => {
                        app.ui.status = err;
                        app.ui.status_error = true;
                    }
                }
            }
            crate::gradient_ui::preset_list::apply(app, ui.ctx(), super::gradient_map::MAP_LIST, &out.presets);
            out.edit
        }
        _ => editor(ui, kind, &mut values, &cx),
    };
    if kind == "blur" {
        super::blur::second_mask_row(app, ui, id, &values);
    }
    if kind == "cleanGreys" {
        super::greys::complete_row(app, ui, id, &values);
        super::greys::auto_row(app, ui, id);
    }
    if e.open_gradient_editor {
        crate::gradient_ui::toggle_editor(app, ui.ctx(), crate::gradient_ui::EditorMode::Map(id));
    }
    if kind == "curves"
        && let Some(slots) = ui.data(|d| d.get_temp::<Rect>(curves_picker_slots_id(cx.mem)))
    {
        // Curves: the eyedroppers stand at the top of the graph's tool column.
        crate::layer_picker::controls_in(app, ui, id, slots);
    }
    if e.import_gradients {
        crate::preset_files_ui::import_gradients_dialog(app);
    }
    super::apply_pending_preset(app, ui.ctx());
    if e.changed {
        app.live_adjust = Some((id, values.clone()));
    }
    if e.commit {
        if values != committed {
            let rev = app.session.active().map(|s| s.revision);
            let mut p = values;
            p["layer"] = json!(id.0);
            if session {
                p["coalesce"] = json!(properties_coalesce(id));
                set_edited(ui.ctx(), id, true);
            }
            let second = |app: &PhotocraftApp| app.session.active().and_then(|s| s.doc.layer(id)).is_some_and(|l| l.second_mask.is_some());
            let had = second(app);
            if let Err(err) = app.run("layer.setAdjustment", p) {
                app.ui.status = err;
            }
            if !had && second(app) {
                // Complete Clean's new mask: the brush paints on it.
                super::greys::target_second_mask(app, id);
            }
            tone::keep_after_commit(app, id, rev);
        }
        app.live_adjust = None;
    }
    (ok, cancel)
}
