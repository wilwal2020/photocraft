use super::hue_saturation::spectrum_bar;
use super::{
    Color32, Edit, EditorCx, GradientPreset, Group, PhotocraftApp, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Tokens, Value, adjust_params, color_button,
    color32, flag, json, label, pos2, rgb_of, round, vec2, widgets,
};

// ---------------------------------------------------------------------------------------------
// Gradient Map

type Stop = (f32, [f32; 3]);

/// The stops the editor shows: Photoshop's own when the map keeps them (`source`, #8351), else
/// the map's.
pub(super) fn read_stops(v: &Value) -> Vec<Stop> {
    let held = v.get("source").filter(|s| s.is_object()).unwrap_or(v);
    let mut s: Vec<Stop> = held
        .get("stops")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let p = s.as_array()?;
                    let t = p.first()?.as_f64()? as f32;
                    let c = rgb_of(&json!({"c": p.get(1)?.clone()}), "c", [0.0; 3]);
                    Some((t.clamp(0.0, 1.0), c))
                })
                .collect()
        })
        .unwrap_or_default();
    if s.len() < 2 {
        s = vec![(0.0, [0.0; 3]), (1.0, [1.0; 3])];
    }
    s
}

/// Write the edited stops back: into Photoshop's gradient when the map keeps one (its midpoints
/// follow the segments, a new one halfway; the engine bakes it again), else as the map's stops.
pub(super) fn write_stops(v: &mut Value, s: &[Stop]) {
    let mut s = s.to_vec();
    s.sort_by(|a, b| a.0.total_cmp(&b.0));
    let stops = json!(s.iter().map(|(t, c)| json!([round(*t, 0.001), adjust_params::hex(*c)])).collect::<Vec<_>>());
    match v.get_mut("source").filter(|src| src.is_object()) {
        Some(src) => {
            let segments = s.len().saturating_sub(1);
            let mut mids: Vec<Value> = src.get("midpoints").and_then(Value::as_array).cloned().unwrap_or_default();
            mids.resize(segments, json!(0.5));
            src["midpoints"] = Value::Array(mids);
            src["stops"] = stops;
        }
        None => v["stops"] = stops,
    }
}

fn sample_stops(s: &[Stop], t: f32) -> [f32; 3] {
    let mut sorted = s.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(first) = sorted.first() else { return [t; 3] };
    if t <= first.0 {
        return first.1;
    }
    for w in sorted.windows(2) {
        if t <= w[1].0 {
            let k = if w[1].0 > w[0].0 { (t - w[0].0) / (w[1].0 - w[0].0) } else { 0.0 };
            return std::array::from_fn(|i| w[0].1[i] + (w[1].1[i] - w[0].1[i]) * k);
        }
    }
    sorted.last().map_or([t; 3], |l| l.1)
}

#[derive(Clone, Copy)]
struct MapStopDrag {
    index: usize,
    offset: f32,
    changed: bool,
    /// Dragged off the strip: out of the gradient, kept to come back if the drag returns.
    removed: Option<Stop>,
}

/// Keep selection on the same stop when it crosses another stop (including coincident stops).
fn move_map_stop(stops: &mut [Stop], index: usize, location: f32) -> Option<usize> {
    let stop = stops.get_mut(index)?;
    stop.0 = round(location.clamp(0.0, 1.0), 0.001);
    let location = stop.0;
    let rank = stops.iter().enumerate().filter(|(i, s)| *i != index && (s.0 < location || (s.0 == location && *i < index))).count();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(rank)
}

fn gradient_map_strip(ui: &mut egui::Ui, stops: &mut Vec<Stop>, cx: &EditorCx, selected: &mut usize, max_width: f32) -> Edit {
    let t = Tokens::get(ui.ctx());
    let key = cx.mem.with("gm-stop-drag");
    let mut edit = Edit::default();
    let w = ui.available_width().min(max_width);
    let (outer, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Gradient stops")));
    let bar = Rect::from_min_max(outer.min + vec2(8.0, 2.0), pos2(outer.right() - 8.0, outer.top() + 26.0));
    let x_of = |loc: f32| bar.left() + loc * bar.width();
    let loc_of = |x: f32| ((x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0);
    let hit =
        |pos: Pos2, stops: &[Stop]| stops.iter().enumerate().rev().find(|(_, s)| pos.y >= bar.bottom() && (x_of(s.0) - pos.x).abs() <= 6.0).map(|(i, _)| i);
    if resp.drag_started()
        && let Some(pos) = ui.input(|i| i.pointer.press_origin())
        && let Some(index) = hit(pos, stops)
    {
        *selected = index;
        let offset = stops.get(index).map_or(0.0, |s| pos.x - x_of(s.0));
        ui.data_mut(|d| d.insert_temp(key, MapStopDrag { index, offset, changed: false, removed: None }));
    }
    if let Some(mut drag) = ui.data(|d| d.get_temp::<MapStopDrag>(key)) {
        if (resp.dragged() || resp.drag_stopped())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let location = round(loc_of(pos.x - drag.offset), 0.001);
            // As far off the strip as the Gradient tool's; two stops always stay.
            let off = crate::gradient_ui::off_strip(pos, bar);
            if off && drag.removed.is_none() && stops.len() > 2 && drag.index < stops.len() {
                drag.removed = Some(stops.remove(drag.index));
                *selected = drag.index.min(stops.len() - 1);
                drag.changed = true;
                edit.changed = true;
            } else if let Some(stop) = drag.removed.filter(|_| !off) {
                drag.removed = None;
                stops.push((location, stop.1));
                drag.index = stops.len() - 1;
                // Changed, wherever it lands: the preview had it removed.
                edit.changed = true;
            }
            if drag.removed.is_none() {
                let changed = stops.get(drag.index).is_some_and(|s| s.0 != location);
                if let Some(index) = move_map_stop(stops, drag.index, location) {
                    drag.index = index;
                    drag.changed |= changed;
                    *selected = index;
                    edit.changed |= changed;
                }
            }
        }
        // A drag can also end without `drag_stopped` (released outside the window, focus lost):
        // either way what the preview shows is committed, so a stop taken off the strip isn't left
        // removed with no History step.
        if resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            edit.commit = drag.changed;
            ui.data_mut(|d| d.remove::<MapStopDrag>(key));
        } else {
            ui.data_mut(|d| d.insert_temp(key, drag));
        }
    }
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        resp.request_focus();
        if let Some(index) = hit(pos, stops) {
            *selected = index;
        } else if stops.len() < 64 {
            let at = round(loc_of(pos.x), 0.001);
            let color = sample_stops(stops, at);
            stops.push((at, color));
            let index = stops.len() - 1;
            *selected = move_map_stop(stops, index, at).unwrap_or(0);
            edit.add(Edit::discrete(true));
        }
    }
    if resp.hovered() && ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| hit(pos, stops).is_some()) || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    // Markers address un-reversed locations, as in the Gradient Tool; Reverse changes the image.
    let cols: Vec<Color32> = (0..=48).map(|i| color32(sample_stops(stops, i as f32 / 48.0))).collect();
    spectrum_bar(ui.painter(), bar, &cols);
    ui.painter().rect_stroke(bar, 0.0, Stroke::new(1.0, t.field_border), StrokeKind::Outside);
    for (i, (at, color)) in stops.iter().enumerate() {
        let x = x_of(*at);
        let border = if i == *selected { t.accent } else { t.text_dim };
        let body = Rect::from_center_size(pos2(x, bar.bottom() + 10.0), vec2(10.0, 10.0));
        ui.painter().add(egui::Shape::convex_polygon(
            vec![pos2(x, bar.bottom() + 1.0), pos2(x + 5.0, body.top()), pos2(x - 5.0, body.top())],
            border,
            Stroke::NONE,
        ));
        ui.painter().rect_filled(body, 1.0, color32(*color));
        ui.painter().rect_stroke(body, 1.0, Stroke::new(1.0, border), StrokeKind::Outside);
    }
    edit
}

/// A Gradient Map layer's Properties, as Photoshop's (user request): the gradient, whose click
/// opens the Gradient Editor window on it ([`gradient_map`] there), Dither, Reverse and the
/// Method its colours blend with.
pub(super) fn gradient_map_compact(ui: &mut egui::Ui, v: &mut Value, cx: &EditorCx) -> Edit {
    let t = Tokens::get(ui.ctx());
    let mut e = Edit::default();
    let stops = read_stops(v);
    let w = ui.available_width().clamp(120.0, 320.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    let bar = Rect::from_min_max(r.min, pos2(r.right() - 20.0, r.bottom()));
    // Markers address un-reversed locations, so the swatch shows the stops as they are set.
    let cols: Vec<Color32> = (0..=48).map(|i| color32(sample_stops(&stops, i as f32 / 48.0))).collect();
    spectrum_bar(ui.painter(), bar, &cols);
    let arrow = Rect::from_min_max(pos2(bar.right(), r.top()), r.max);
    ui.painter().rect_filled(arrow, 0.0, if resp.hovered() { t.hover } else { t.field });
    widgets::chevron_icon(ui, arrow, &ui.style().visuals.widgets.inactive, false);
    ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, if resp.hovered() { t.text_dim } else { t.field_border }), StrokeKind::Inside);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Edit gradient")));
    if resp.on_hover_text(tl!("Click to edit the gradient")).clicked() {
        e.open_gradient_editor = true;
    }
    ui.add_space(4.0);
    for (key, text) in [("dither", tl!("Dither")), ("reverse", tl!("Reverse"))] {
        let mut b = flag(v, key, false);
        if widgets::checkbox(ui, &mut b, text).changed() {
            v[key] = json!(b);
            e.add(Edit::discrete(true));
        }
    }
    ui.horizontal(|ui| {
        label(ui, tl!("Method:"));
        use photocraft_doc::effects::GradientMethod as M;
        let mut method = v.get("method").and_then(Value::as_str).and_then(M::from_name).unwrap_or(M::Classic);
        let opts = [(M::Classic, tl!("Classic")), (M::Perceptual, tl!("Perceptual")), (M::Linear, tl!("Linear")), (M::Smooth, tl!("Smooth"))];
        if widgets::dropdown(ui, &format!("{:?}-gm-method", cx.mem), tl!("Method:"), &mut method, &opts, ui.available_width().min(150.0)) {
            v["method"] = json!(method.name());
            e.add(Edit::discrete(true));
        }
    });
    e
}

pub(super) fn gradient_map(ui: &mut egui::Ui, v: &mut Value, cx: &EditorCx) -> Edit {
    let t = Tokens::get(ui.ctx());
    let mut e = Edit::default();
    let mut stops = read_stops(v);
    let selection = cx.mem.with("gm-stop-selection");
    let mut selected = ui.data(|d| d.get_temp::<usize>(selection)).unwrap_or(0).min(stops.len().saturating_sub(1));
    // Photoshop's gradient picker: the same library as the Gradient tool and Gradients panel
    // (built-in groups and the user's own), Foreground/Background resolved to the current colours.
    let [fg, bg] = cx.swatches.map(|c| [c[0], c[1], c[2], 1.0]);
    ui.horizontal(|ui| {
        label(ui, tl!("Preset:"));
        let mut picked = None;
        let (press, close) = crate::press_menu::PressCombo::before(ui, cx.mem.with("gm-preset"));
        let width = ui.available_width().min(190.0);
        let combo = widgets::combo_list(ui, cx.mem.with("gm-preset"), tl!("Custom"), width, close, |ui| {
            let gear = crate::icons::button(ui, "settings", 24.0, false, tl!("Gradient Preset Options"));
            egui::containers::menu::SubMenu::new().show(ui, &gear, |ui| {
                if ui.button(tl!("Import .GRD")).clicked() {
                    e.import_gradients = true;
                    ui.close();
                }
            });
            ui.separator();
            for g in &cx.gradients {
                ui.label(RichText::new(&g.name).color(t.text_faint));
                for p in &g.items {
                    ui.horizontal(|ui| {
                        // A map has no transparency: colour stops only, shown opaque.
                        let rgba: Vec<(f32, [f32; 4])> = p.resolve(fg, bg).into_iter().map(|(at, c)| (at, [c[0], c[1], c[2], 1.0])).collect();
                        let (r, swatch) = ui.allocate_exact_size(vec2(48.0, 16.0), Sense::click());
                        crate::preset_panels::paint_gradient(ui, r, &rgba);
                        // Both, not short-circuited: the name is drawn either way.
                        let name = ui.selectable_label(false, &p.name);
                        if press.chosen(ui, &swatch) | press.chosen(ui, &name) {
                            picked = Some(rgba.iter().map(|(at, c)| (*at, [c[0], c[1], c[2]])).collect::<Vec<Stop>>());
                        }
                    });
                }
            }
        });
        press.after(&combo.response);
        let _ = combo.response.accessible_name(tl!("Preset:"));
        if let Some(p) = picked {
            stops = p;
            selected = 0;
            ui.data_mut(|d| d.remove::<MapStopDrag>(cx.mem.with("gm-stop-drag")));
            // A preset replaces the gradient, Photoshop's settings with it.
            if let Some(o) = v.as_object_mut() {
                o.insert("source".into(), Value::Null);
            }
            write_stops(v, &stops);
            e.add(Edit::discrete(true));
        }
    });
    let strip = gradient_map_strip(ui, &mut stops, cx, &mut selected, 300.0);
    let mut changed = strip.changed;
    e.add(strip);
    // The selected stop's colour and location, like the Gradient Tool's compact stop editor.
    let mut location = None;
    let mut remove = false;
    let can_remove = stops.len() > 2;
    if let Some(s) = stops.get_mut(selected) {
        ui.horizontal(|ui| {
            label(ui, tl!("Color:"));
            let r = color_button(ui, &mut s.1, tl!("Stop Color"));
            changed |= r.changed;
            e.add(r);
            ui.add_enabled_ui(can_remove, |ui| {
                remove = crate::icons::button(ui, "x", 20.0, false, tl!("Remove stop")).clicked();
            });
        });
        ui.horizontal(|ui| {
            label(ui, tl!("Location:"));
            let mut loc = s.0 * 100.0;
            let rl = widgets::value_field(ui, &mut loc, 0.0..=100.0, "%", 70.0).accessible_name(tl!("Location:"));
            if rl.changed() {
                location = Some(loc / 100.0);
                changed = true;
            }
            e.add(Edit::of(&rl));
        });
    }
    if let Some(loc) = location {
        selected = move_map_stop(&mut stops, selected, loc).unwrap_or(0);
    }
    if remove && can_remove {
        stops.remove(selected);
        selected = selected.min(stops.len() - 1);
        changed = true;
        e.add(Edit::discrete(true));
    }
    if stops.len() < 64 && widgets::secondary_button(ui, tl!("Add Stop"), 0.0).clicked() {
        // Halfway along the widest gap, in the gradient's colour there.
        let mut sorted = stops.clone();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let at = sorted.windows(2).max_by(|a, b| (a[1].0 - a[0].0).total_cmp(&(b[1].0 - b[0].0))).map_or(0.5, |w| (w[0].0 + w[1].0) / 2.0);
        stops.push((at, sample_stops(&stops, at)));
        let index = stops.len() - 1;
        selected = move_map_stop(&mut stops, index, at).unwrap_or(0);
        changed = true;
        e.add(Edit::discrete(true));
    }
    if changed {
        write_stops(v, &stops);
        e.changed = true;
    }
    ui.data_mut(|d| d.insert_temp(selection, selected));
    // The rest of Photoshop's gradient, kept as it came (#8351).
    if let Some(src) = v.get("source").filter(|s| s.is_object()) {
        let smooth = src.get("smoothness").and_then(Value::as_f64).unwrap_or(0.0) * 100.0;
        let method = match src.get("method").and_then(Value::as_str).unwrap_or("classic") {
            "perceptual" => tl!("Perceptual"),
            "linear" => tl!("Linear"),
            "smooth" => tl!("Smooth"),
            _ => tl!("Classic"),
        };
        let line = crate::i18n::fmt(tl!("Smoothness {s}% · {method}"), &[("s", &format!("{smooth:.0}")), ("method", method)]);
        ui.label(RichText::new(line).color(t.text_faint));
    }
    ui.horizontal(|ui| {
        for (key, text) in [("reverse", tl!("Reverse")), ("dither", tl!("Dither"))] {
            let mut b = flag(v, key, false);
            if widgets::checkbox(ui, &mut b, text).changed() {
                v[key] = json!(b);
                e.add(Edit::discrete(true));
            }
        }
    });
    e
}

/// What the Gradient Map's Gradient Editor dialog did this frame.
#[derive(Default)]
pub(super) struct DialogOut {
    pub edit: Edit,
    pub ok: bool,
    pub cancel: bool,
    /// New: save the gradient as a preset (`gradient.presets.new` params).
    pub new_preset: Option<Value>,
    /// Delete or export the list's selection (its right-click menu).
    /// What the presets list asked for (delete, export, groups: `preset_list::apply`).
    pub presets: crate::gradient_ui::preset_list::ListOut,
}

/// The Gradient Map dialog's preset list (`gradient_ui::preset_list` key).
pub(super) const MAP_LIST: &str = "map";

/// A Gradient Map's gradient in Photoshop's Gradient Editor dialog (user request, 2026-12-01):
/// the presets by folder with OK, Cancel, Import… and New beside them; under them the gradient's
/// Name and Smoothness, its stops on a wide bar, and the selected stop's Color and Location with
/// its delete button. Reverse, Dither and Method stay in the Properties panel, as in Photoshop.
pub(super) fn gradient_map_editor(ui: &mut egui::Ui, v: &mut Value, cx: &EditorCx) -> DialogOut {
    let t = Tokens::get(ui.ctx());
    let mut out = DialogOut::default();
    let mut stops = read_stops(v);
    let selection = cx.mem.with("gm-stop-selection");
    let mut selected = ui.data(|d| d.get_temp::<usize>(selection)).unwrap_or(0).min(stops.len().saturating_sub(1));
    let name_key = cx.mem.with("gm-name");
    let mut name = ui.data(|d| d.get_temp::<String>(name_key)).unwrap_or_else(|| tl!("Custom").to_string());
    let [fg, bg] = cx.swatches.map(|c| [c[0], c[1], c[2], 1.0]);
    let mut changed = false;
    // The presets take what the controls under them leave.
    let top = (ui.available_height() - 200.0).max(140.0);
    ui.horizontal_top(|ui| {
        let size = vec2((ui.available_width() - 100.0).max(160.0), top);
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.label(RichText::new(tl!("Presets")).color(t.text_dim).size(12.0));
            egui::Frame::new().stroke(Stroke::new(1.0, t.card_border)).inner_margin(2).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt(cx.mem.with("gm-presets")).auto_shrink([false, false]).show(ui, |ui| {
                    out.presets = crate::gradient_ui::preset_list::show(ui, MAP_LIST, &cx.gradients, (fg, bg), Some(&name), true);
                    if let Some((gi, ii)) = out.presets.picked {
                        let p = &cx.gradients[gi].items[ii];
                        stops = p.resolve(fg, bg).into_iter().map(|(at, c)| (at, [c[0], c[1], c[2]])).collect();
                        name.clone_from(&p.name);
                        selected = 0;
                        ui.data_mut(|d| d.remove::<MapStopDrag>(cx.mem.with("gm-stop-drag")));
                        // A preset replaces the gradient, Photoshop's settings with it.
                        if let Some(o) = v.as_object_mut() {
                            o.insert("source".into(), Value::Null);
                        }
                        changed = true;
                        out.edit.add(Edit::discrete(true));
                    }
                });
            });
        });
        ui.vertical(|ui| {
            ui.add_space(18.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            out.ok = widgets::primary_button(ui, tl!("OK"), 88.0).clicked();
            out.cancel = widgets::secondary_button(ui, tl!("Cancel"), 88.0).clicked();
            out.edit.import_gradients =
                widgets::secondary_button(ui, tl!("Import…"), 88.0).on_hover_text(tl!("Add the gradients in a .grd file to the presets")).clicked();
            ui.add_space(12.0);
            if widgets::secondary_button(ui, tl!("New"), 88.0).on_hover_text(tl!("Save this gradient as a preset")).clicked() {
                let stops: Vec<Value> = stops.iter().map(|(t, c)| json!([round(*t, 0.001), adjust_params::hex(*c)])).collect();
                let mut p = json!({"name": name.trim(), "stops": stops});
                if let Some(g) = crate::gradient_ui::preset_list::selection(ui.ctx(), MAP_LIST).target_group() {
                    p["group"] = json!(g);
                }
                out.new_preset = Some(p);
            }
        });
    });
    ui.add_space(8.0);
    let caption = |ui: &mut egui::Ui, text: &str| {
        ui.add_sized(vec2(78.0, 22.0), egui::Label::new(RichText::new(text).color(t.text_dim).size(12.0)));
    };
    ui.horizontal(|ui| {
        caption(ui, tl!("Name:"));
        let w = (ui.available_width() - 4.0).min(260.0);
        let _ = widgets::text_field(ui, cx.mem.with("gm-name-field"), &mut name, tl!("Custom"), w, false).accessible_name(tl!("Name:"));
    });
    ui.horizontal(|ui| {
        caption(ui, tl!("Smoothness:"));
        let mut smooth = v.get("smoothness").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let r = widgets::value_field(ui, &mut smooth, 0.0..=100.0, "%", 70.0).accessible_name(tl!("Smoothness:"));
        if r.changed() {
            v["smoothness"] = json!(smooth.round());
            if let Some(src) = v.get_mut("source").filter(|s| s.is_object()) {
                src["smoothness"] = json!(smooth.round() / 100.0);
            }
        }
        out.edit.add(Edit::of(&r));
    });
    ui.add_space(4.0);
    let strip = gradient_map_strip(ui, &mut stops, cx, &mut selected, f32::INFINITY);
    changed |= strip.changed;
    out.edit.add(strip);
    // Photoshop's Stops box: the selected stop's colour and location, and its delete button.
    let mut location = None;
    let mut remove = false;
    let can_remove = stops.len() > 2;
    egui::Frame::new().stroke(Stroke::new(1.0, t.card_border)).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(tl!("Stops")).color(t.text_dim).size(12.0));
        if let Some(s) = stops.get_mut(selected) {
            ui.horizontal(|ui| {
                label(ui, tl!("Color:"));
                let r = color_button(ui, &mut s.1, tl!("Stop Color"));
                changed |= r.changed;
                out.edit.add(r);
                ui.add_space(16.0);
                label(ui, tl!("Location:"));
                let mut loc = s.0 * 100.0;
                let rl = widgets::value_field(ui, &mut loc, 0.0..=100.0, "%", 70.0).accessible_name(tl!("Location:"));
                if rl.changed() {
                    location = Some(loc / 100.0);
                    changed = true;
                }
                out.edit.add(Edit::of(&rl));
                ui.add_enabled_ui(can_remove, |ui| {
                    remove = crate::icons::button(ui, "trash", 22.0, false, tl!("Remove stop")).clicked();
                });
            });
        }
    });
    if let Some(loc) = location {
        selected = move_map_stop(&mut stops, selected, loc).unwrap_or(0);
    }
    if remove && can_remove {
        stops.remove(selected);
        selected = selected.min(stops.len() - 1);
        changed = true;
        out.edit.add(Edit::discrete(true));
    }
    if changed {
        write_stops(v, &stops);
        out.edit.changed = true;
    }
    ui.data_mut(|d| {
        d.insert_temp(selection, selected);
        d.insert_temp(name_key, name);
    });
    out
}

// ---------------------------------------------------------------------------------------------
// Hosts

/// Whether a document of this mode edits Levels/Curves through a single Gray channel.
pub fn is_gray(mode: photocraft_doc::ColorMode) -> bool {
    matches!(mode, photocraft_doc::ColorMode::Grayscale | photocraft_doc::ColorMode::Duotone | photocraft_doc::ColorMode::Bitmap)
}

/// The gradient preset library for a `kind` editor's picker (Gradient Map only; empty otherwise).
pub fn gradient_presets(app: &PhotocraftApp, kind: &str) -> Vec<Group<GradientPreset>> {
    if kind == "gradientMap" { app.session.presets.gradients.clone() } else { Vec::new() }
}

pub fn swatches(app: &PhotocraftApp) -> [[f32; 3]; 2] {
    let c = |x: [f32; 4]| [x[0], x[1], x[2]];
    [c(app.session.tools.foreground), c(app.session.tools.background)]
}
