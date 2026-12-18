//! Live-gradient Properties controls laid out as Photoshop's (Gradient Controls, then Opacity
//! Controls, each with its own stops), sharing the editor's stop interaction.

#[cfg(test)]
use super::strip_key;
use super::{
    Color32, EditorMode, Fill, GradientStyle, Layer, LayerId, Marker, PhotocraftApp, Rect, Sense, Sink, StripKind, Stroke, StrokeKind, Tokens, cmds, fill_of,
    gf, json, paint_ramp, selection_after_edit, stops_editor_of, toggle_editor, vec2, widgets,
};
use crate::{icons, props_layout, theme};

const STYLES: [(GradientStyle, &str); 5] = [
    (GradientStyle::Linear, "Linear Gradient"),
    (GradientStyle::Radial, "Radial Gradient"),
    (GradientStyle::Angle, "Angle Gradient"),
    (GradientStyle::Reflected, "Reflected Gradient"),
    (GradientStyle::Diamond, "Diamond Gradient"),
];

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui, layer: &Layer) {
    let document = app.session.active().map(|s| s.doc.id);
    ui.push_id(("gradient-properties", document, layer.id.0), |ui| {
        layer_controls(app, ui, layer);
    });
}

/// Photoshop's Properties for a gradient fill (user request): Gradient Controls (the Presets
/// swatch, which opens the presets, style, angle, scale, Reverse and Dither, method and
/// smoothness, the colour stops with the selected one's location) and Opacity Controls (the
/// opacity stops with the selected one's opacity and location).
fn layer_controls(app: &mut PhotocraftApp, ui: &mut egui::Ui, layer: &Layer) {
    let Some(fill @ Fill::Gradient { angle, scale, style, reverse, dither, align, blend, .. }) = fill_of(layer).cloned() else { return };
    if props_layout::section(ui, "gradient-fill-controls", "Gradient Controls") {
        ui.horizontal(|ui| {
            row_label(ui, "Presets");
            if presets_swatch(ui, &fill).clicked() {
                toggle_editor(app, ui.ctx(), EditorMode::Presets);
            }
        });
        ui.horizontal(|ui| {
            row_label(ui, "Style");
            ui.spacing_mut().item_spacing.x = 3.0;
            for (value, name) in STYLES {
                if style_button(ui, value, value == style, name).clicked() {
                    let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "style": cmds::style_name(value)}));
                }
            }
        });
        if let Some(value) = numeric_row(ui, "angle", "Angle", angle, -180.0..=180.0, "°") {
            let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "angle": value}));
        }
        // Photoshop's field takes 1–1000 %; a gradient drawn shorter or longer with its handles
        // shows its own scale without the field clamping (and so rewriting) it.
        let (min, max) = cmds::SCALE_RANGE;
        let (min, max) = (min * 100.0, max * 100.0);
        let pct = scale * 100.0;
        let range = if pct.is_finite() { min.min(pct)..=max.max(pct) } else { min..=max };
        if let Some(value) = numeric_row(ui, "scale", "Scale", pct, range, "%") {
            let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "scale": value}));
        }
        ui.horizontal_wrapped(|ui| {
            let mut value = reverse;
            if widgets::checkbox(ui, &mut value, "Reverse").changed() {
                let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "reverse": value}));
            }
            let mut value = dither;
            if widgets::checkbox(ui, &mut value, "Dither").changed() {
                let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "dither": value}));
            }
            let mut value = align;
            if widgets::checkbox(ui, &mut value, "Align with layer").changed() {
                let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "align": value}));
            }
        });
        if widgets::secondary_button(ui, "Reset Alignment", ui.available_width()).on_hover_text(tl!("Center the gradient (offset 0, 0)")).clicked() {
            let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "offset": [0, 0]}));
        }
        ui.add_space(theme::ROW_GAP);
        widgets::hairline(ui);
        ui.add_space(theme::ROW_GAP);
        // Photoshop's interpolation: how the colours blend between the stops (a gradient from
        // Photoshop keeps its stops and its method, user report).
        ui.horizontal(|ui| {
            row_label(ui, "Method");
            use photocraft_doc::effects::GradientMethod as M;
            let mut method = blend.method;
            let opts = [(M::Classic, tl!("Classic")), (M::Perceptual, tl!("Perceptual")), (M::Linear, tl!("Linear")), (M::Smooth, tl!("Smooth"))];
            if widgets::dropdown(ui, "gradient-fill-method", tl!("Method:"), &mut method, &opts, ui.available_width().min(120.0)) {
                let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "method": method.name()}));
            }
        });
        if let Some(value) = numeric_row(ui, "smoothness", "Smoothness", blend.smooth() * 100.0, 0.0..=100.0, "%") {
            let _ = app.run(cmds::SET, json!({"layer": layer.id.0, "smoothness": value}));
        }
        ui.add_space(theme::ROW_GAP);
        if let Some(fill) = current_fill(app, layer.id) {
            stops_editor_of(app, ui, Sink::Layer(layer.id), fill, StripKind::Color);
        }
    }
    if props_layout::section(ui, "gradient-fill-opacity", "Opacity Controls")
        && let Some(fill) = current_fill(app, layer.id)
    {
        stops_editor_of(app, ui, Sink::Layer(layer.id), fill, StripKind::Opacity);
    }
}

/// The Presets row's swatch: the layer's gradient with a menu arrow. A click opens the presets.
fn presets_swatch(ui: &mut egui::Ui, fill: &Fill) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let w = ui.available_width().clamp(80.0, 220.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    let ramp_rect = Rect::from_min_max(r.min, egui::pos2(r.right() - 20.0, r.bottom()));
    let mut shown = fill.clone();
    if let Fill::Gradient { reverse, .. } = &mut shown {
        *reverse = false;
    }
    if let Some(ramp) = gf::Ramp::new(&shown) {
        paint_ramp(ui.painter(), ramp_rect, |u| ramp.sample(u));
    }
    let arrow = Rect::from_min_max(egui::pos2(ramp_rect.right(), r.top()), r.max);
    ui.painter().rect_filled(arrow, 0.0, if resp.hovered() { t.hover } else { t.field });
    widgets::chevron_icon(ui, arrow, &ui.style().visuals.widgets.inactive, false);
    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, if resp.hovered() { t.text_dim } else { t.field_border }), StrokeKind::Inside);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Gradient presets")));
    resp.on_hover_text(tl!("Click to open the gradient presets"))
}

fn current_fill(app: &PhotocraftApp, id: LayerId) -> Option<Fill> {
    fill_of(app.session.active()?.doc.layer(id)?).cloned()
}

fn row_label(ui: &mut egui::Ui, name: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.add_sized(vec2(72.0, 24.0), egui::Label::new(egui::RichText::new(tl!(name)).color(t.text_dim)).halign(egui::Align::Min))
}

/// Scrubbing/typing commits once, as the existing Properties fields do.
fn numeric_row(ui: &mut egui::Ui, id: &str, name: &str, current: f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> Option<f32> {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            let label = row_label(ui, name);
            let key = ui.scope_id().with("draft");
            let mut value = ui.data(|d| d.get_temp::<f32>(key)).unwrap_or(current);
            let response = widgets::value_field(ui, &mut value, range, suffix, ui.available_width().min(88.0)).labelled_by(label.id);
            if response.dragged() || response.has_focus() {
                ui.data_mut(|d| d.insert_temp(key, value));
                return None;
            }
            ui.data_mut(|d| d.remove::<f32>(key));
            (response.drag_stopped() || response.lost_focus() || response.changed()).then_some(value).filter(|v| (*v - current).abs() > 1e-3)
        })
        .inner
    })
    .inner
}

/// The gradient presets as Photoshop's picker lists them ([`super::preset_list`]): a click selects
/// one (`gradient.presets.select`), which also puts it on the selected gradient fill layer. Beside
/// the list, as in Photoshop, the settings menu (New Gradient Preset…, New Group, Delete Selected,
/// Import Gradients…, Export Selected Gradients…), New Gradient Preset (named in a popup; the
/// selected gradient fill layer's gradient, else the tool's, into the selected group), New Group
/// (the selected gradients go in it; named in place) and Delete Selected.
pub(super) fn presets(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    const SALT: &str = "picker";
    let colors = (app.session.tools.foreground, app.session.tools.background);
    let groups = app.session.presets.gradients.clone();
    let current = app.session.presets.gradient.name.clone();
    let mut list = super::preset_list::ListOut::default();
    let (mut import, mut name_new) = (false, false);
    let any = !super::preset_list::selection(ui.ctx(), SALT).is_empty();
    let mut plus = None;
    ui.horizontal_top(|ui| {
        // Leave the button column its full width (buttons and the gap before them): leaving it
        // less made the resizable window grow to fit, every frame (user report, 2026-12-06).
        let side = 24.0 + ui.spacing().item_spacing.x;
        let size = vec2((ui.available_width() - side).max(60.0), ui.available_height());
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            // The window's height is the user's: the presets take all of it.
            egui::ScrollArea::vertical().id_salt("gradient-presets").auto_shrink([false, false]).show(ui, |ui| {
                list = super::preset_list::show(ui, SALT, &groups, colors, Some(&current), false);
            });
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let gear = icons::button(ui, "settings", 24.0, false, tl!("Gradient Preset Options"));
            egui::Popup::menu(&gear).show(|ui| {
                if ui.button(tl!("New Gradient Preset…")).clicked() {
                    name_new = true;
                    ui.close();
                }
                if ui.button(tl!("New Group")).clicked() {
                    list.new_group = true;
                    ui.close();
                }
                if ui.add_enabled(any, egui::Button::new(tl!("Delete Selected"))).clicked() {
                    list.delete = true;
                    ui.close();
                }
                ui.separator();
                if ui.button(tl!("Import Gradients…")).clicked() {
                    import = true;
                    ui.close();
                }
                if ui.add_enabled(any, egui::Button::new(tl!("Export Selected Gradients…"))).clicked() {
                    list.export = true;
                    ui.close();
                }
            });
            plus = Some(icons::button(ui, "square-plus", 24.0, false, tl!("New Gradient Preset")));
            list.new_group |= icons::button(ui, "folder-plus", 24.0, false, tl!("New Group")).clicked();
            ui.add_enabled_ui(any, |ui| {
                let trash = icons::button(ui, "trash", 24.0, false, tl!("Delete Selected"));
                trash.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Delete Selected")));
                list.delete |= trash.clicked();
            });
        });
    });
    if let Some(plus) = plus {
        if name_new {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&plus));
        }
        // The selected gradient fill layer's gradient, else the tool's.
        super::preset_list::new_preset_popup(app, &plus, SALT, |app| {
            super::selected_gradient(app).and_then(|l| fill_of(&l).map(preset_params)).unwrap_or_else(|| json!({}))
        });
    }
    if let Some((gi, ii)) = list.picked
        && let Err(e) = app.run("gradient.presets.select", json!({"preset": groups[gi].items[ii].name, "group": groups[gi].name}))
    {
        app.ui.status = e;
        app.ui.status_error = true;
    }
    super::preset_list::apply(app, ui.ctx(), SALT, &list);
    if import {
        crate::preset_files_ui::import_gradients_dialog(app);
    }
}

/// `gradient.presets.new`'s stops for a gradient fill.
fn preset_params(f: &Fill) -> serde_json::Value {
    let Fill::Gradient { stops, opacity_stops, .. } = f else { return json!({}) };
    let hex = |c: [f32; 3]| {
        format!(
            "#{:02x}{:02x}{:02x}",
            (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[2].clamp(0.0, 1.0) * 255.0).round() as u8
        )
    };
    let mut p = json!({"stops": stops.iter().map(|(t, c)| { let c = c.to_rgb(); json!([t, hex([c[0], c[1], c[2]])]) }).collect::<Vec<_>>()});
    if !opacity_stops.is_empty() {
        p["transparency"] = json!(opacity_stops.iter().map(|(t, o)| json!([t, o * 100.0])).collect::<Vec<_>>());
    }
    p
}

/// Small procedural previews: no proprietary icon assets, colours follow the theme.
fn style_button(ui: &mut egui::Ui, style: GradientStyle, selected: bool, name: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(25.0, 25.0), Sense::click());
    icons::button_chrome(ui, rect, selected, response.hovered());
    let preview = rect.shrink(5.0);
    // One mesh avoids antialiased seams between the small preview's cells.
    let mut mesh = egui::Mesh::default();
    const N: usize = 16;
    for y in 0..N {
        for x in 0..N {
            let (u, v) = ((x as f32 + 0.5) / N as f32, (y as f32 + 0.5) / N as f32);
            let (dx, dy) = ((u - 0.5) * 2.0, (v - 0.5) * 2.0);
            let amount = match style {
                GradientStyle::Linear => u,
                GradientStyle::Radial => dx.hypot(dy).min(1.0),
                GradientStyle::Angle => (dy.atan2(dx) / std::f32::consts::TAU + 1.0).fract(),
                GradientStyle::Reflected => dx.abs(),
                GradientStyle::Diamond => (dx.abs() + dy.abs()).min(1.0),
            };
            let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * amount) as u8;
            let color = Color32::from_rgb(channel(t.field.r(), t.text.r()), channel(t.field.g(), t.text.g()), channel(t.field.b(), t.text.b()));
            let min = preview.min + vec2(x as f32, y as f32) * preview.size() / N as f32;
            mesh.add_colored_rect(Rect::from_min_size(min, preview.size() / N as f32), color);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(preview, 0.0, Stroke::new(1.0, t.text_dim), StrokeKind::Outside);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, tl!(name)));
    response.on_hover_text(tl!(name))
}

/// The selected marker of a single-kind strip, if it is still there.
fn selected_marker(ui: &egui::Ui, key: egui::Id) -> Option<Marker> {
    ui.data(|d| d.get_temp::<Marker>(key))
}

/// The Gradient Controls' selected colour stop: its location and the delete button (a midpoint:
/// its position). Double-click a stop for its colour, as in Photoshop.
pub(super) fn color_fields(app: &mut PhotocraftApp, ui: &mut egui::Ui, sink: Sink, key: egui::Id) {
    let Some(Fill::Gradient { mut stops, midpoints, .. }) = sink.fill(app) else { return };
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    match selected_marker(ui, key) {
        Some(Marker::Color(i)) => {
            let Some((location, _)) = stops.get(i) else {
                ui.data_mut(|d| d.remove::<Marker>(key));
                return;
            };
            location_row(app, ui, sink, key, Marker::Color(i), *location, stops.len());
        }
        Some(Marker::Mid(i)) if stops.get(i.saturating_add(1)).is_some() => {
            if let Some(value) = numeric_row(ui, &format!("midpoint-{i}"), "Midpoint", midpoints.get(i).copied().unwrap_or(0.5) * 100.0, 5.0..=95.0, "%") {
                let _ = app.run(sink.cmd(), sink.params(json!({"action": "midpoint", "index": i, "location": value / 100.0})));
            }
        }
        _ => {
            ui.data_mut(|d| d.insert_temp(key, Marker::Color(0)));
        }
    }
}

/// The Opacity Controls' selected opacity stop: its opacity, location and delete button.
pub(super) fn opacity_fields(app: &mut PhotocraftApp, ui: &mut egui::Ui, sink: Sink, key: egui::Id) {
    let Some(Fill::Gradient { mut opacity_stops, .. }) = sink.fill(app) else { return };
    if opacity_stops.is_empty() {
        opacity_stops = vec![(0.0, 1.0), (1.0, 1.0)];
    }
    opacity_stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(Marker::Opacity(i)) = selected_marker(ui, key) else {
        ui.data_mut(|d| d.insert_temp(key, Marker::Opacity(0)));
        return;
    };
    let Some((location, opacity)) = opacity_stops.get(i).copied() else {
        ui.data_mut(|d| d.remove::<Marker>(key));
        return;
    };
    if let Some(value) = numeric_row(ui, &format!("opacity-{i}"), "Opacity", opacity * 100.0, 0.0..=100.0, "%") {
        let _ = app.run(sink.cmd(), sink.params(json!({"action": "opacity", "kind": "opacity", "index": i, "opacity": value})));
    }
    location_row(app, ui, sink, key, Marker::Opacity(i), location, opacity_stops.len());
}

/// Location of the selected stop, with Photoshop's delete button beside it.
fn location_row(app: &mut PhotocraftApp, ui: &mut egui::Ui, sink: Sink, key: egui::Id, marker: Marker, location: f32, count: usize) {
    let (index, kind) = match marker {
        Marker::Opacity(i) => (i, "opacity"),
        Marker::Color(i) | Marker::Mid(i) => (i, "color"),
    };
    ui.push_id((kind, "location", index), |ui| {
        ui.horizontal(|ui| {
            let label = row_label(ui, "Location");
            let draft = ui.scope_id().with("draft");
            let current = location * 100.0;
            let mut value = ui.data(|d| d.get_temp::<f32>(draft)).unwrap_or(current);
            let response = widgets::value_field(ui, &mut value, 0.0..=100.0, "%", ui.available_width().min(88.0) - 30.0).labelled_by(label.id);
            let commit = if response.dragged() || response.has_focus() {
                ui.data_mut(|d| d.insert_temp(draft, value));
                None
            } else {
                ui.data_mut(|d| d.remove::<f32>(draft));
                (response.drag_stopped() || response.lost_focus() || response.changed()).then_some(value).filter(|v| (*v - current).abs() > 1e-3)
            };
            ui.add_enabled_ui(count > 2, |ui| {
                let delete = icons::button(ui, "trash", 24.0, false, "Delete");
                delete.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Delete")));
                if delete.clicked() {
                    let _ = app.run(sink.cmd(), sink.params(json!({"action": "delete", "kind": kind, "index": index})));
                    ui.data_mut(|d| d.remove::<Marker>(key));
                }
            });
            if let Some(value) = commit {
                let p = sink.params(json!({"action": "move", "kind": kind, "index": index, "location": value / 100.0}));
                let selection = sink.fill(app).and_then(|f| selection_after_edit(&f, &p, Some(marker)));
                if app.run(sink.cmd(), p).is_ok()
                    && let Some(marker) = selection
                {
                    ui.data_mut(|d| d.insert_temp(key, marker));
                }
            }
        });
    });
    ui.add_space(theme::ROW_GAP);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    fn app() -> PhotocraftApp {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 200, "height": 120})).unwrap();
        app.run(cmds::CREATE, json!({"from": [20, 60], "to": [180, 60], "stops": [[0, "#ff0000"], [1, "#0000ff"]], "transparency": [[0, 20], [1, 100]]}))
            .unwrap();
        app
    }

    fn panel(ui: &mut egui::Ui, app: &mut PhotocraftApp) {
        if ui.ctx().cumulative_pass_nr() == 0 {
            // Font definitions take effect on the next pass, before section headers draw.
            PhotocraftApp::setup_context(ui.ctx(), theme::ThemeKind::ProMedium);
            return;
        }
        let state = app.session.active().unwrap();
        let layer = state.doc.layer(state.active_layer.unwrap()).unwrap().clone();
        show(app, ui, &layer);
    }

    fn fill(app: &PhotocraftApp) -> Fill {
        let state = app.session.active().unwrap();
        current_fill(app, state.active_layer.unwrap()).unwrap()
    }

    /// The y of a single strip's markers, from its top.
    const MARKER_Y: f32 = 39.0;

    fn click_strip(h: &mut Harness<'_, PhotocraftApp>, strip: &str, location: f32, y: f32) {
        let rect = h.get_by_label(strip).rect();
        let pos = pos2(rect.left() + 8.0 + (rect.width() - 16.0) * location, rect.top() + y);
        h.event(egui::Event::PointerMoved(pos));
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(3);
    }

    /// User request (2026-12-07): new gradient groups. New Group makes one with the selected
    /// gradients in it, named in place; Rename Group… renames one; Move to Group moves the
    /// selected gradients. None of it goes in the document's history.
    #[test]
    fn new_group_takes_the_selected_gradients_and_is_named_in_place() {
        let mut app = app();
        app.session.presets.gradients.truncate(1);
        let first: Vec<String> = app.session.presets.gradients[0].items.iter().take(2).map(|i| i.name.clone()).collect();
        let mut h = Harness::builder().with_size(vec2(700.0, 700.0)).with_step_dt(1.0 / 60.0).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.state_mut().ui.panels.gradient_editor = true;
        h.state_mut().gradient.editor = EditorMode::Presets;
        h.run_steps(3);
        // Two gradients selected, the second with Ctrl.
        h.get_by_label(&first[0]).click();
        h.run_steps(2);
        h.get_by_label(&first[1]).click_modifiers(egui::Modifiers::COMMAND);
        h.run_steps(2);
        // (A click on a gradient puts it on the selected gradient layer: a history step.)
        let past = h.state().session.active().unwrap().history.past_len();
        h.get_by_label("New Group").click();
        h.run_steps(3);
        let groups = |h: &Harness<'_, PhotocraftApp>| {
            h.state().session.presets.gradients.iter().map(|g| (g.name.clone(), g.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>())).collect::<Vec<_>>()
        };
        let g = groups(&h);
        assert_eq!(g.len(), 2, "{g:?}");
        assert_eq!(g[1].1, first, "the selected gradients moved in: {g:?}");
        assert!(!g[0].1.contains(&first[0]));
        // Named in place: type and Enter.
        assert_eq!(super::super::preset_list::renaming(&h.ctx, "picker").as_deref(), Some(g[1].0.as_str()));
        h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::Text("Skies".into()));
        h.run_steps(1);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(groups(&h)[1].0, "Skies", "{:?}", groups(&h));
        // Renamed again from its right-click menu.
        h.get_by_label("Skies").click_secondary();
        h.run_steps(2);
        h.get_by_label("Rename Group…").click();
        h.run_steps(2);
        assert_eq!(super::super::preset_list::renaming(&h.ctx, "picker").as_deref(), Some("Skies"));
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert_eq!(super::super::preset_list::renaming(&h.ctx, "picker"), None);
        assert_eq!(groups(&h)[1].0, "Skies", "Escape keeps the name");
        assert_eq!(h.state().session.active().unwrap().history.past_len(), past, "groups are not document history");
        // Move to Group from a gradient's right-click menu.
        h.get_by_label(&first[0]).click();
        h.run_steps(2);
        h.get_by_label(&first[0]).click_secondary();
        h.run_steps(2);
        h.get_by_label("Move to Group").hover();
        h.run_steps(3);
        let home = g[0].0.clone();
        h.query_all_by_label(&home).last().unwrap().click();
        h.run_steps(3);
        let g = groups(&h);
        assert!(g[0].1.contains(&first[0]) && g[1].1 == [first[1].clone()], "{g:?}");
    }

    /// User request (2026-12-07): with a gradient clicked the arrow keys step to the next one and
    /// use it (and don't nudge the layer); gradients drag to another place, and groups too,
    /// without dragging the window.
    #[test]
    fn arrow_keys_step_through_the_gradients_and_dragging_reorders_them() {
        let mut app = app();
        app.session.presets.gradients.truncate(1);
        let names = |h: &Harness<'_, PhotocraftApp>| h.state().session.presets.gradients[0].items.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        let mut h = Harness::builder().with_size(vec2(700.0, 700.0)).with_step_dt(1.0 / 60.0).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.state_mut().ui.panels.gradient_editor = true;
        h.state_mut().gradient.editor = EditorMode::Presets;
        h.run_steps(3);
        let first = names(&h);
        h.get_by_label(&first[0]).click();
        h.run_steps(2);
        let selected = |h: &Harness<'_, PhotocraftApp>| super::super::preset_list::selection(&h.ctx, "picker").presets;
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        assert_eq!(selected(&h), vec![(h.state().session.presets.gradients[0].name.clone(), first[1].clone())], "Right: the next one");
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(2);
        assert_eq!(selected(&h)[0].1, first[1], "Left: back one");
        let below = first.iter().position(|n| h.get_by_label(n).rect().top() > h.get_by_label(&first[1]).rect().bottom());
        if let Some(below) = below {
            h.key_press(egui::Key::ArrowDown);
            h.run_steps(2);
            let row: Vec<&String> =
                first.iter().filter(|n| (h.get_by_label(n).rect().top() - h.get_by_label(&first[below]).rect().top()).abs() < 1.0).collect();
            assert!(row.contains(&&selected(&h)[0].1), "Down: the row below");
        }
        // Drag the first gradient onto the right half of the third.
        let window = h.ctx.memory(|m| m.area_rect(egui::Id::unique("gradient-editor")));
        let (a, b) = (h.get_by_label(&first[0]).rect(), h.get_by_label(&first[2]).rect());
        let to = egui::pos2(b.right() - 3.0, b.center().y);
        h.event(egui::Event::PointerMoved(a.center()));
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: a.center(), button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        for k in 1..=8 {
            h.event(egui::Event::PointerMoved(a.center() + (to - a.center()) * (k as f32 / 8.0)));
            h.run_steps(1);
        }
        h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(3);
        let now = names(&h);
        assert_eq!(&now[..3], &[first[1].clone(), first[2].clone(), first[0].clone()], "{now:?}");
        assert!(window.is_some());
        assert_eq!(h.ctx.memory(|m| m.area_rect(egui::Id::unique("gradient-editor"))), window, "the window stays put");
    }

    /// The Gradient Editor's presets in a harness (the picker's list, salt "picker").
    fn presets_harness(app: PhotocraftApp) -> Harness<'static, PhotocraftApp> {
        let mut h = Harness::builder().with_size(vec2(700.0, 900.0)).with_step_dt(1.0 / 60.0).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.state_mut().ui.panels.gradient_editor = true;
        h.state_mut().gradient.editor = EditorMode::Presets;
        h.run_steps(3);
        h
    }

    /// Press at `from`, move to `to` in steps, release there.
    fn drag(h: &mut Harness<'_, PhotocraftApp>, from: egui::Pos2, to: egui::Pos2) {
        h.event(egui::Event::PointerMoved(from));
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        for k in 1..=8 {
            h.event(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
            h.run_steps(1);
        }
        h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(3);
    }

    /// User report (2026-12-08): "you can't move the groups around". A group dragged by its row
    /// goes above or below the row it is dropped on, past an open group's gradients too, and to
    /// the end when dropped under the last; the order is the library's (`moveGroup`), so it is
    /// saved with it.
    #[test]
    fn dragging_a_group_row_reorders_the_groups() {
        let mut app = app();
        app.session.presets.gradients.truncate(3);
        let mut h = presets_harness(app);
        let order = |h: &Harness<'_, PhotocraftApp>| h.state().session.presets.gradients.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        let first = order(&h);
        assert_eq!(first.len(), 3);
        let row = |h: &Harness<'_, PhotocraftApp>, name: &str| h.get_by_label(name).rect();
        // The third group onto the top half of the first (which is open): it goes first.
        let (a, b) = (row(&h, &first[2]), row(&h, &first[0]));
        drag(&mut h, a.center(), pos2(b.center().x, b.top() + 3.0));
        assert_eq!(order(&h), vec![first[2].clone(), first[0].clone(), first[1].clone()], "{}", h.state().ui.status);
        // The (open) first group dropped on its own gradients' area, below its row: no move.
        let now = order(&h);
        let a = row(&h, &now[0]);
        drag(&mut h, a.center(), pos2(a.center().x, a.bottom() + 12.0));
        assert_eq!(order(&h), now, "dropped on itself");
        // The first group dropped among the open group's gradients: it goes after that group.
        let open = now[1].clone();
        h.get_by_label(&open).click();
        h.run_steps(2);
        let item = h.state().session.presets.gradients[1].items[0].name.clone();
        let (a, s) = (row(&h, &now[0]), h.get_by_label(&item).rect());
        drag(&mut h, a.center(), s.center());
        assert_eq!(order(&h), vec![now[1].clone(), now[0].clone(), now[2].clone()], "dropped on {open}'s gradients");
        // Under the last row: the end.
        let now = order(&h);
        let (a, last) = (row(&h, &now[0]), row(&h, &now[2]));
        drag(&mut h, a.center(), pos2(last.center().x, last.bottom() + 4.0));
        assert_eq!(order(&h), vec![now[1].clone(), now[2].clone(), now[0].clone()]);
        assert!(h.state().session.presets.gradients.iter().all(|g| !g.items.is_empty()), "no gradient moved");
    }

    /// User report (2026-12-08): Shift-click selected "one and one more". As in Photoshop,
    /// Shift selects the run from the last gradient clicked to this one, across groups in the
    /// order drawn; Ctrl still adds or takes away one.
    #[test]
    fn shift_click_selects_a_range_and_ctrl_toggles_one() {
        let mut app = app();
        app.session.presets.gradients.truncate(2);
        let mut h = presets_harness(app);
        let groups = h.state().session.presets.gradients.clone();
        let (g0, g1) = (groups[0].name.clone(), groups[1].name.clone());
        let id = |g: usize, i: usize| (groups[g].name.clone(), groups[g].items[i].name.clone());
        let selected = |h: &Harness<'_, PhotocraftApp>| super::super::preset_list::selection(&h.ctx, "picker").presets;
        let item = |g: usize, i: usize| groups[g].items[i].name.clone();
        assert!(groups[0].items.len() >= 3 && groups[1].items.len() >= 5, "{g0}, {g1}");
        // The second group opened by a click on its row (which selects the group alone).
        h.get_by_label(&g1).click();
        h.run_steps(2);
        assert!(selected(&h).is_empty());
        h.get_by_label(&item(1, 1)).click();
        h.run_steps(2);
        h.get_by_label(&item(1, 4)).click_modifiers(egui::Modifiers::SHIFT);
        h.run_steps(2);
        assert_eq!(selected(&h), vec![id(1, 1), id(1, 2), id(1, 3), id(1, 4)], "Shift: the run in between");
        // Shift again from the same anchor, backwards: the run is from it to there.
        h.get_by_label(&item(1, 0)).click_modifiers(egui::Modifiers::SHIFT);
        h.run_steps(2);
        assert_eq!(selected(&h), vec![id(1, 0), id(1, 1)], "Shift from the anchor, the other way");
        // Ctrl takes one away and adds one.
        h.get_by_label(&item(1, 0)).click_modifiers(egui::Modifiers::COMMAND);
        h.run_steps(2);
        assert_eq!(selected(&h), vec![id(1, 1)]);
        h.get_by_label(&item(1, 3)).click_modifiers(egui::Modifiers::COMMAND);
        h.run_steps(2);
        assert_eq!(selected(&h), vec![id(1, 1), id(1, 3)]);
        // Across groups, in the order drawn: from a gradient in the first group into the second.
        h.get_by_label(&item(0, 1)).click();
        h.run_steps(2);
        h.get_by_label(&item(1, 1)).click_modifiers(egui::Modifiers::SHIFT);
        h.run_steps(2);
        let mut want: Vec<(String, String)> = (1..groups[0].items.len()).map(|i| id(0, i)).collect();
        want.extend([id(1, 0), id(1, 1)]);
        assert_eq!(selected(&h), want, "across {g0} and {g1}");
    }

    /// User request: the Gradient Editor imports gradients. Import… asks for a .grd file and its
    /// gradients show as a new group in the editor, which stays open; nothing goes in the history.
    #[test]
    fn the_gradient_editor_imports_a_grd_file() {
        use photocraft_psd::grd::{GrdColor, GrdGradient, GrdStop};
        let bytes = photocraft_psd::grd::write(&[GrdGradient {
            name: "Imported Teal".into(),
            stops: vec![
                GrdStop { location: 0.0, midpoint: 0.5, color: GrdColor::Rgb([0.0, 0.5, 0.5]) },
                GrdStop { location: 1.0, midpoint: 0.5, color: GrdColor::Rgb([1.0, 1.0, 0.0]) },
            ],
            ..Default::default()
        }]);
        let mut app = app();
        // One built-in group, so the imported one is in view.
        app.session.presets.gradients.truncate(1);
        app.services.file_dialog = Some(Box::new(move |request, _, reply| {
            assert!(matches!(request, crate::FileDialogRequest::Open { multiple: false, extensions: Some(ref exts), .. } if exts == &["grd"]));
            reply.send(Some(crate::FileDialogAnswer::Contents("My Gradients.GRD".into(), bytes.clone())));
        }));
        let mut h = Harness::builder().with_size(vec2(700.0, 700.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
                app.poll_file_dialog(&ctx, None);
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.state_mut().ui.panels.gradient_editor = true;
        h.state_mut().gradient.editor = EditorMode::Presets;
        h.run_steps(3);
        let past = h.state().session.active().unwrap().history.past_len();
        assert!(h.query_by_label("Imported Teal").is_none());
        // Photoshop's settings menu beside the list.
        h.get_by_label("Gradient Preset Options").click();
        h.run_steps(2);
        h.get_by_label("Import Gradients…").click();
        h.run_steps(4);
        assert!(!h.state().ui.status_error, "{}", h.state().ui.status);
        assert!(h.state().ui.status.contains("Imported 1 gradient"), "{}", h.state().ui.status);
        assert!(h.state().session.presets.gradients.iter().any(|g| g.items.iter().any(|i| i.name == "Imported Teal")));
        assert!(h.state().ui.panels.gradient_editor, "the editor stays open");
        // Its group, opened if it starts closed.
        if h.query_by_label("Imported Teal").is_none() {
            h.get_by_label("My Gradients").click();
            h.run_steps(3);
        }
        h.get_by_label("Imported Teal");
        assert_eq!(h.state().session.active().unwrap().history.past_len(), past);
    }

    /// User request (2026-12-01): in the picker, groups and gradients are selected (several with
    /// Ctrl), then deleted or exported as a .grd; + names a new preset, saved into the selected
    /// group from the selected gradient fill layer.
    #[test]
    fn the_picker_selects_deletes_exports_and_makes_presets() {
        use std::sync::{Arc, Mutex};
        type Written = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
        let written: Written = Arc::default();
        let mut app = app();
        let sink = written.clone();
        app.services.write = Some(Box::new(move |path, bytes| {
            sink.lock().unwrap().push((path.to_string(), bytes.to_vec()));
            Ok(())
        }));
        app.services.file_dialog = Some(Box::new(|request, _, reply| {
            assert!(matches!(request, crate::FileDialogRequest::Save { ref suggested, .. } if suggested.ends_with("Blues.grd")), "{request:?}");
            reply.send(Some(crate::FileDialogAnswer::SaveTo("/out/Blues.grd".into())));
        }));
        let mut h = Harness::builder().with_size(vec2(700.0, 900.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
                app.poll_file_dialog(&ctx, None);
            },
            app,
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.state_mut().ui.panels.gradient_editor = true;
        h.state_mut().gradient.editor = EditorMode::Presets;
        h.run_steps(3);
        let names = |h: &Harness<'_, PhotocraftApp>, g: usize| h.state().session.presets.gradients[g].items.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        let basics = names(&h, 0);
        let current = h.state().session.presets.gradient.clone();

        // Two gradients with Ctrl: selected, not used.
        for n in &basics[1..3] {
            h.get_by_label(n).click_modifiers(egui::Modifiers::COMMAND);
            h.run_steps(2);
        }
        assert_eq!(h.state().session.presets.gradient, current, "a Ctrl-click only selects");
        h.get_by_label("Delete Selected").click();
        h.run_steps(3);
        let mut left = basics.clone();
        left.drain(1..3);
        assert_eq!(names(&h, 0), left, "both deleted");

        // A group: selected by a click on its row, exported through the settings menu.
        let blues = h.state().session.presets.gradients[1].clone();
        h.get_by_label(&blues.name).click();
        h.run_steps(2);
        h.get_by_label("Gradient Preset Options").click();
        h.run_steps(2);
        h.get_by_label("Export Selected Gradients…").click();
        h.run_steps(4);
        let files = written.lock().unwrap().clone();
        assert_eq!(files.len(), 1, "{}", h.state().ui.status);
        assert_eq!(files[0].0, "/out/Blues.grd");
        let read = photocraft_psd::grd::parse(&files[0].1).unwrap();
        assert_eq!(read.iter().map(|g| g.name.clone()).collect::<Vec<_>>(), blues.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>());

        // + names a new preset: the layer's gradient, in the selected group.
        h.get_by_label("New Gradient Preset").click();
        h.run_steps(3);
        let name_field = |h: &Harness<'_, PhotocraftApp>| {
            h.get_all_by_label("Gradient Name").find(|n| n.accesskit_node().role() == egui::accesskit::Role::TextInput).expect("the name field").rect().center()
        };
        let at = name_field(&h);
        h.hover_at(at);
        h.run_steps(1);
        h.drag_at(at);
        h.drop_at(at);
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("Red to Blue".into()));
        h.run_steps(1);
        h.get_all_by_label("OK").last().unwrap().click();
        h.run_steps(3);
        let group = h.state().session.presets.gradients.iter().find(|g| g.name == blues.name).unwrap().clone();
        let made = group.items.iter().find(|i| i.name == "Red to Blue").unwrap_or_else(|| panic!("{:?} / {}", names(&h, 1), h.state().ui.status));
        assert_eq!(made.stops.len(), 2);
        assert_eq!(made.opacity.len(), 2, "the layer's transparency came along");

        // The group itself, deleted from its right-click menu.
        h.get_by_label(&blues.name).click_secondary();
        h.run_steps(2);
        h.get_by_label("Delete Group").click();
        h.run_steps(3);
        assert!(h.state().session.presets.gradients.iter().all(|g| g.name != blues.name));
    }

    /// User request: the Presets swatch opens the Gradient Editor's presets alone, as Photoshop's
    /// picker does; a preset there puts it on the layer, in one step, and a click outside closes
    /// the editor.
    #[test]
    fn the_presets_swatch_opens_the_presets_and_a_preset_goes_on_the_layer() {
        let app = app();
        let group = app.session.presets.gradients[0].clone();
        let preset = group.items.iter().find(|i| i.name != app.session.presets.gradient.name).unwrap().clone();
        let mut h = Harness::builder().with_size(vec2(900.0, 900.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                ui.allocate_ui(vec2(320.0, 880.0), |ui| panel(ui, app));
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
            },
            app,
        );
        h.run_steps(3);
        assert!(h.query_by_label(&preset.name).is_none(), "the panel has no preset list of its own");
        h.get_by_label("Gradient presets").click();
        h.run_steps(3);
        assert!(h.state().ui.panels.gradient_editor && h.state().gradient.editor == EditorMode::Presets, "the swatch opened the presets");
        assert!(h.query_by_label("Gradient stops").is_none(), "the presets alone, not the stops");
        let past = h.state().session.active().unwrap().history.past_len();
        h.get_by_label(&preset.name).click();
        h.run_steps(3);
        let (colour, _) = preset.fill_stops(h.state().session.tools.foreground, h.state().session.tools.background);
        let want: Vec<[f32; 4]> = colour
            .iter()
            .map(|s| {
                let c = s.1.to_rgb();
                [c[0], c[1], c[2], s.1.alpha]
            })
            .collect();
        let Fill::Gradient { stops, .. } = fill(h.state()) else { panic!() };
        let got: Vec<[f32; 4]> = stops
            .iter()
            .map(|s| {
                let c = s.1.to_rgb();
                [c[0], c[1], c[2], s.1.alpha]
            })
            .collect();
        assert_eq!(got.len(), want.len(), "the preset's stops");
        assert!(got.iter().zip(&want).all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-3)), "{got:?} vs {want:?}");
        assert_eq!(h.state().session.active().unwrap().history.past_len(), past + 1, "one step");
        assert_eq!(h.state().session.presets.gradient.name, preset.name);
        assert!(h.state().ui.panels.gradient_editor, "a click inside keeps it open");
        // A click outside it (the empty right of the panel) closes it.
        let outside = egui::pos2(880.0, 880.0);
        h.event(egui::Event::PointerMoved(outside));
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: outside, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: outside, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
        assert!(!h.state().ui.panels.gradient_editor, "a click outside closed it");
    }

    /// A Photoshop gradient keeps its method: the panel shows it and changes it in one step.
    #[test]
    fn method_and_smoothness_edit_the_gradient() {
        let mut app = app();
        let id = app.session.active().unwrap().active_layer.unwrap();
        app.run(cmds::SET, json!({"layer": id.0, "method": "perceptual", "smoothness": 40})).unwrap();
        let Fill::Gradient { blend, stops, .. } = fill(&app) else { panic!() };
        assert_eq!(blend.method, photocraft_doc::effects::GradientMethod::Perceptual);
        assert!((blend.smoothness - 0.4).abs() < 1e-6);
        let n = stops.len();
        // Editing a stop keeps the method; the stops stay the user's own.
        app.run(cmds::SET, json!({"layer": id.0, "reverse": true})).unwrap();
        let Fill::Gradient { blend, stops, .. } = fill(&app) else { panic!() };
        assert_eq!((blend.method, stops.len()), (photocraft_doc::effects::GradientMethod::Perceptual, n));
        assert!(app.run(cmds::SET, json!({"layer": id.0, "method": "wavy"})).is_err());
        let mut h = Harness::builder().with_size(vec2(320.0, 700.0)).build_ui_state(panel, app);
        h.run_steps(3);
        assert!(h.query_by_label("Method").is_some() && h.query_by_label("Smoothness").is_some());
    }

    #[test]
    fn style_icons_edit_the_selected_layer_with_one_undo_step() {
        let mut h = Harness::builder().with_size(vec2(280.0, 800.0)).build_ui_state(panel, app());
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(3);
        for (style, name) in STYLES.into_iter().skip(1) {
            let before = fill(h.state());
            let count = h.state().session.active().unwrap().history.past_len();
            h.get_by_label(name).click();
            h.run_steps(3);
            let after = fill(h.state());
            assert!(matches!(&after, Fill::Gradient { style: actual, .. } if *actual == style));
            assert_eq!(h.state().session.active().unwrap().doc.layers.len(), 2);
            assert_eq!(h.state().session.active().unwrap().history.past_len(), count + 1);
            h.state_mut().run("edit.undo", json!({})).unwrap();
            assert_eq!(fill(h.state()), before);
            h.state_mut().run("edit.redo", json!({})).unwrap();
            assert_eq!(fill(h.state()), after);
            h.run_steps(2);
        }
    }

    /// Photoshop's layout (user request): the colour stops under Gradient Controls, the opacity
    /// stops under Opacity Controls, each strip adding its own kind; a double-click on a colour
    /// stop opens its Color Picker.
    #[test]
    fn color_and_opacity_strips_add_their_own_kind_and_a_double_click_picks_a_colour() {
        // Real frame times, so two clicks make a double-click.
        let mut h = Harness::builder().with_size(vec2(280.0, 900.0)).with_step_dt(1.0 / 60.0).build_ui_state(panel, app());
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(3);
        assert!(h.query_by_label("Gradient stops").is_none(), "no combined strip in the panel");
        assert!(h.get_by_label("Color stops").rect().bottom() < h.get_by_label("Opacity Controls").rect().top());
        assert!(h.get_by_label("Opacity Controls").rect().bottom() < h.get_by_label("Opacity stops").rect().top());
        for opacity in [false, true] {
            let before = fill(h.state());
            let count = h.state().session.active().unwrap().history.past_len();
            click_strip(&mut h, if opacity { "Opacity stops" } else { "Color stops" }, 0.5, 12.0);
            let after = fill(h.state());
            let Fill::Gradient { stops: old_colors, opacity_stops: old_opacity, .. } = &before else { panic!() };
            let Fill::Gradient { stops: colors, opacity_stops, .. } = &after else { panic!() };
            if opacity {
                assert_eq!(colors, old_colors);
                assert_eq!(opacity_stops.len(), old_opacity.len() + 1);
            } else {
                assert_eq!(opacity_stops, old_opacity);
                assert_eq!(colors.len(), old_colors.len() + 1);
            }
            assert_eq!(h.state().session.active().unwrap().history.past_len(), count + 1);
            h.state_mut().run("edit.undo", json!({})).unwrap();
            assert_eq!(fill(h.state()), before);
            h.state_mut().run("edit.redo", json!({})).unwrap();
            assert_eq!(fill(h.state()), after);
            h.run_steps(2);
        }
        // Selecting a stop edits nothing; double-clicking a colour stop opens its picker.
        let before = fill(h.state());
        let count = h.state().session.active().unwrap().history.past_len();
        click_strip(&mut h, "Color stops", 0.0, MARKER_Y);
        assert_eq!(fill(h.state()), before);
        assert_eq!(h.state().session.active().unwrap().history.past_len(), count);
        let rect = h.get_by_label("Color stops").rect();
        let pos = pos2(rect.left() + 8.0, rect.top() + MARKER_Y);
        // Well past the double-click time since the last click.
        h.run_steps(40);
        h.hover_at(pos);
        h.run_steps(1);
        for _ in 0..2 {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(2);
        assert!(!h.state().ui.dialogs.is_empty(), "the stop's Color Picker");
    }

    #[test]
    fn opacity_numeric_edit_commits_once_and_undo_restores_the_gradient() {
        let mut h = Harness::builder().with_size(vec2(280.0, 800.0)).build_ui_state(panel, app());
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(3);
        click_strip(&mut h, "Opacity stops", 0.0, MARKER_Y);
        let before = fill(h.state());
        let count = h.state().session.active().unwrap().history.past_len();
        // Angle, Scale, Smoothness, the colour stop's Location, then the opacity stop's Opacity.
        h.get_all_by_role(egui::accesskit::Role::SpinButton).nth(4).unwrap().click();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("35".into()));
        h.run_steps(2);
        assert_eq!(fill(h.state()), before, "typing waits until committed");
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert!(matches!(fill(h.state()), Fill::Gradient { opacity_stops, .. } if (opacity_stops[0].1 - 0.35).abs() < 1e-5));
        assert_eq!(h.state().session.active().unwrap().history.past_len(), count + 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(fill(h.state()), before);
    }

    #[test]
    fn opacity_delete_is_one_undo_step_and_preserves_two_stop_minimum() {
        let mut app = app();
        app.run(cmds::STOP, json!({"action": "add", "kind": "opacity", "location": 0.5})).unwrap();
        let mut h = Harness::builder().with_size(vec2(280.0, 800.0)).build_ui_state(panel, app);
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(3);
        // The colour stop's Delete, then the opacity stop's.
        assert!(h.get_all_by_label("Delete").next().unwrap().accesskit_node().is_disabled(), "two colors cannot be reduced further");
        click_strip(&mut h, "Opacity stops", 0.0, MARKER_Y);
        assert!(!h.get_all_by_label("Delete").nth(1).unwrap().accesskit_node().is_disabled(), "three opacity points can be reduced");
        let before = fill(h.state());
        let count = h.state().session.active().unwrap().history.past_len();
        h.get_all_by_label("Delete").nth(1).unwrap().click();
        h.run_steps(3);
        let after = fill(h.state());
        let Fill::Gradient { stops: old_colors, opacity_stops: old_opacity, .. } = &before else { panic!() };
        let Fill::Gradient { stops: colors, opacity_stops, .. } = &after else { panic!() };
        assert_eq!(colors, old_colors);
        assert_eq!(opacity_stops, &old_opacity[1..]);
        assert_eq!(h.state().session.active().unwrap().history.past_len(), count + 1);
        click_strip(&mut h, "Opacity stops", 1.0, MARKER_Y);
        assert!(h.get_all_by_label("Delete").nth(1).unwrap().accesskit_node().is_disabled(), "two opacity points cannot be reduced further");
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(fill(h.state()), before);
        h.run_steps(3);
        assert!(!h.get_all_by_label("Delete").nth(1).unwrap().accesskit_node().is_disabled());
        h.state_mut().run("edit.redo", json!({})).unwrap();
        assert_eq!(fill(h.state()), after);
    }

    #[test]
    fn controls_fit_a_narrow_panel_in_every_theme() {
        assert!(icons::exists("trash"), "the stop deletion button has an embedded icon");
        for theme in theme::ThemeKind::ALL {
            let mut h = Harness::builder().with_size(vec2(260.0, 820.0)).build_ui_state(panel, app());
            PhotocraftApp::setup_context(&h.ctx, theme);
            h.run_steps(3);
            for (_, name) in STYLES {
                let rect = h.get_by_label(name).rect();
                assert!(rect.right() <= 260.0 && rect.left() >= 0.0, "{theme:?}: {name} {rect:?}");
            }
            for strip in ["Color stops", "Opacity stops", "Gradient presets"] {
                let rect = h.get_by_label(strip).rect();
                assert!(rect.right() <= 260.0, "{theme:?}: {strip} {rect:?}");
            }
        }
    }

    /// Pictures of the panel and the editor for a look (PHOTOCRAFT_SHOTS=<dir>).
    #[test]
    #[ignore = "pictures"]
    fn render_the_gradient_panels() {
        let Ok(dir) = std::env::var("PHOTOCRAFT_SHOTS") else { return };
        let mut h = Harness::builder().with_size(vec2(300.0, 760.0)).build_ui_state(panel, app());
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(4);
        h.render().unwrap().save(format!("{dir}/fill_panel.png")).unwrap();
        let mut h = Harness::builder().with_size(vec2(700.0, 700.0)).build_ui_state(
            |ui, app: &mut PhotocraftApp| {
                ui.allocate_ui(vec2(300.0, 680.0), |ui| panel(ui, app));
                let ctx = ui.ctx().clone();
                super::super::editor_window(app, &ctx);
            },
            app(),
        );
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(4);
        h.get_by_label("Gradient presets").click();
        h.run_steps(4);
        h.render().unwrap().save(format!("{dir}/fill_presets.png")).unwrap();
        h.state_mut().ui.panels.gradient_editor = false;
        h.run_steps(2);
        h.state_mut().gradient.editor = EditorMode::Full;
        h.state_mut().ui.panels.gradient_editor = true;
        h.run_steps(4);
        h.render().unwrap().save(format!("{dir}/editor_full.png")).unwrap();
    }

    #[test]
    fn selection_follows_sorted_stops_including_equal_positions() {
        let f = Fill::gradient(
            vec![(0.0, photocraft_color::Color::BLACK), (0.5, photocraft_color::Color::WHITE), (1.0, photocraft_color::Color::WHITE)],
            0.0,
            1.0,
            GradientStyle::Linear,
            false,
        );
        assert_eq!(selection_after_edit(&f, &json!({"action": "move", "index": 0, "location": 0.5}), None), Some(Marker::Color(0)));
        assert_eq!(selection_after_edit(&f, &json!({"action": "move", "index": 0, "location": 0.75}), None), Some(Marker::Color(1)));
        assert_eq!(selection_after_edit(&f, &json!({"action": "add", "location": 0.5}), None), Some(Marker::Color(2)));
        assert_eq!(selection_after_edit(&f, &json!({"action": "move", "kind": "opacity", "index": 0, "location": 1.0}), None), Some(Marker::Opacity(0)));
    }

    #[test]
    fn dragging_a_stop_across_another_keeps_selection_and_commits_once() {
        let mut app = app();
        app.run(cmds::STOP, json!({"action": "add", "location": 0.4})).unwrap();
        let id = app.session.active().unwrap().active_layer.unwrap();
        let mut h = Harness::builder().with_size(vec2(280.0, 800.0)).build_ui_state(panel, app);
        PhotocraftApp::setup_context(&h.ctx, theme::ThemeKind::ProMedium);
        h.run_steps(3);
        let before = fill(h.state());
        let count = h.state().session.active().unwrap().history.past_len();
        let rect = h.get_by_label("Color stops").rect();
        let from = pos2(rect.left() + 8.0, rect.top() + MARKER_Y);
        let to = pos2(rect.left() + 8.0 + (rect.width() - 16.0) * 0.7, from.y);
        h.event(egui::Event::PointerMoved(from));
        h.run_steps(1);
        h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
        h.run_steps(1);
        h.event(egui::Event::PointerMoved(to));
        h.run_steps(2);
        assert_eq!(fill(h.state()), before, "only preview changes during dragging");
        assert!(h.state().gradient.panel.is_some(), "large first move still grabbed the original stop");
        h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(3);
        assert_eq!(h.state().session.active().unwrap().history.past_len(), count + 1);
        assert!(matches!(fill(h.state()), Fill::Gradient { stops, .. } if (stops[1].0 - 0.7).abs() < 1e-5));
        let key = strip_key(h.state(), Sink::Layer(id)).with("selection");
        assert_eq!(h.ctx.data(|d| d.get_temp::<Marker>(key)), Some(Marker::Color(1)));
        h.get_all_by_label("Delete").next().unwrap().click();
        h.run_steps(3);
        assert!(matches!(fill(h.state()), Fill::Gradient { stops, .. } if stops.len() == 2 && (stops[0].0 - 0.4).abs() < 1e-5));
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.state_mut().run("edit.undo", json!({})).unwrap();
        assert_eq!(fill(h.state()), before);
    }
}
