//! The gradient presets as Photoshop lists them (user request, 2026-12-01: PhotoCraft's list took
//! far more room): a slim folder row per group (chevron, folder icon, name) packed one point
//! apart, and an open group's swatches tight under it. Shared by the Gradient picker (the options
//! bar's swatch and the Properties panel's Presets swatch) and the Gradient Map's Gradient Editor.
//!
//! Groups and gradients can be selected, several with Ctrl or Shift held, then deleted or
//! exported as a `.grd` (a right-click on one, or the host's buttons and menu).

use egui::{Sense, Stroke, StrokeKind, vec2};
use photocraft_engine::presets::Group;
use photocraft_engine::presets::gradients::GradientPreset;
use serde_json::{Value, json};

use crate::PhotocraftApp;
use crate::theme::Tokens;

/// Height of a folder row.
const ROW: f32 = 24.0;
/// A swatch's side.
const SWATCH: f32 = 30.0;

/// What is selected in a list: whole groups, and single gradients as (group, name).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub groups: Vec<String>,
    pub presets: Vec<(String, String)>,
}

impl Selection {
    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.presets.is_empty()
    }

    /// The group a new preset goes in: the first selected group, else a selected gradient's.
    pub(crate) fn target_group(&self) -> Option<&str> {
        self.groups.first().or_else(|| self.presets.first().map(|(g, _)| g)).map(String::as_str)
    }

    fn toggle<T: PartialEq>(list: &mut Vec<T>, item: T) {
        match list.iter().position(|x| *x == item) {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(item),
        }
    }
}

fn selection_key(salt: &str) -> egui::Id {
    egui::Id::unique(("gradient-preset-selection", salt))
}

/// The selection of the list drawn with `salt`.
pub(crate) fn selection(ctx: &egui::Context, salt: &str) -> Selection {
    ctx.data(|d| d.get_temp::<Selection>(selection_key(salt))).unwrap_or_default()
}

fn set_selection(ctx: &egui::Context, salt: &str, s: Selection) {
    ctx.data_mut(|d| d.insert_temp(selection_key(salt), s));
}

/// What a list did this frame.
#[derive(Default)]
pub(crate) struct ListOut {
    /// A gradient clicked to use, as (group, item).
    pub picked: Option<(usize, usize)>,
    /// Delete the selection (its right-click menu).
    pub delete: bool,
    /// Export the selection (its right-click menu).
    pub export: bool,
}

/// Draw `groups` (Foreground and Background resolved to `fg` and `bg`; `opaque` drops
/// transparency, for a Gradient Map), with the selection outlined, or `current` when nothing is
/// selected. A click on a gradient picks it and selects it alone; on a folder, opens or closes it
/// and selects it alone. With Ctrl or Shift a click adds to the selection or takes away from it.
/// A folder's open state is kept per `salt` and name; the first starts open.
pub(crate) fn show(
    ui: &mut egui::Ui,
    salt: &str,
    groups: &[Group<GradientPreset>],
    (fg, bg): ([f32; 4], [f32; 4]),
    current: Option<&str>,
    opaque: bool,
) -> ListOut {
    let t = Tokens::get(ui.ctx());
    let mut out = ListOut::default();
    let mut sel = selection(ui.ctx(), salt);
    // Forget what is no longer in the library (deleted, renamed, another library loaded).
    sel.groups.retain(|g| groups.iter().any(|x| x.name == *g));
    sel.presets.retain(|(g, n)| groups.iter().any(|x| x.name == *g && x.items.iter().any(|i| i.name == *n)));
    let adding = ui.input(|i| i.modifiers.command || i.modifiers.shift);
    ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
    let band = t.card.lerp_to_gamma(t.text, 0.05);
    for (gi, g) in groups.iter().enumerate() {
        let key = egui::Id::unique(("gradient-preset-folder", salt, gi, &g.name));
        let open = ui.data_mut(|d| *d.get_persisted_mut_or(key, gi == 0));
        let chosen = sel.groups.contains(&g.name);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let fill = if chosen {
            t.accent_soft
        } else if resp.hovered() {
            t.hover
        } else {
            band
        };
        ui.painter().rect_filled(r, 0.0, fill);
        if chosen {
            ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        let left = r.left();
        let icon = |x: f32, name: &str, size: f32, tint| crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(left + x, r.center().y), vec2(size, size)), name, size, tint);
        icon(10.0, if open { "chevron-down" } else { "chevron-right" }, 12.0, t.text_dim);
        icon(27.0, "folder", 14.0, t.text_dim);
        ui.painter().text(egui::pos2(left + 40.0, r.center().y), egui::Align2::LEFT_CENTER, &g.name, egui::FontId::proportional(12.0), t.text);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &g.name));
        if resp.clicked() {
            if adding {
                Selection::toggle(&mut sel.groups, g.name.clone());
            } else {
                ui.data_mut(|d| d.insert_persisted(key, !open));
                sel = Selection { groups: vec![g.name.clone()], presets: Vec::new() };
            }
        }
        if resp.secondary_clicked() && !chosen {
            sel = Selection { groups: vec![g.name.clone()], presets: Vec::new() };
        }
        resp.context_menu(|ui| menu(ui, &sel, &mut out));
        if !open || g.items.is_empty() {
            continue;
        }
        ui.add_space(1.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (ii, item) in g.items.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::click());
                let mut stops = item.resolve(fg, bg);
                if opaque {
                    stops.iter_mut().for_each(|s| s.1[3] = 1.0);
                }
                crate::preset_panels::paint_gradient(ui, r, &stops);
                let id = (g.name.clone(), item.name.clone());
                let selected = if sel.is_empty() { current == Some(item.name.as_str()) } else { sel.presets.contains(&id) };
                let stroke = if selected {
                    Stroke::new(2.0, t.accent)
                } else if resp.hovered() {
                    Stroke::new(1.0, t.text)
                } else {
                    Stroke::new(1.0, t.card_border)
                };
                ui.painter().rect_stroke(r, 0.0, stroke, StrokeKind::Inside);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &item.name));
                let resp = resp.on_hover_text(&item.name);
                if resp.clicked() {
                    if adding {
                        Selection::toggle(&mut sel.presets, id.clone());
                    } else {
                        out.picked = Some((gi, ii));
                        sel = Selection { groups: Vec::new(), presets: vec![id.clone()] };
                    }
                }
                if resp.secondary_clicked() && !sel.presets.contains(&id) {
                    sel = Selection { groups: Vec::new(), presets: vec![id] };
                }
                resp.context_menu(|ui| menu(ui, &sel, &mut out));
            }
        });
        ui.add_space(3.0);
    }
    set_selection(ui.ctx(), salt, sel);
    out
}

/// A right-click's menu: delete or export what is selected.
fn menu(ui: &mut egui::Ui, sel: &Selection, out: &mut ListOut) {
    let (groups, presets) = (sel.groups.len(), sel.presets.len());
    let delete = match (groups, presets) {
        (0, 1) => tl!("Delete Gradient"),
        (0, _) => tl!("Delete Gradients"),
        (1, 0) => tl!("Delete Group"),
        (_, 0) => tl!("Delete Groups"),
        _ => tl!("Delete Selected"),
    };
    if ui.button(delete).clicked() {
        out.delete = true;
        ui.close();
    }
    if ui.button(tl!("Export Selected Gradients…")).clicked() {
        out.export = true;
        ui.close();
    }
}

/// Delete what the list drawn with `salt` has selected: its groups, then its gradients outside
/// them (`gradient.presets.edit`). The selection is cleared.
pub(crate) fn delete_selected(app: &mut PhotocraftApp, ctx: &egui::Context, salt: &str) {
    let sel = selection(ctx, salt);
    let mut steps: Vec<Value> = sel.groups.iter().map(|g| json!({"action": "deleteGroup", "group": g})).collect();
    steps.extend(sel.presets.iter().filter(|(g, _)| !sel.groups.contains(g)).map(|(g, n)| json!({"action": "delete", "preset": n, "group": g})));
    for p in steps {
        if let Err(e) = app.run("gradient.presets.edit", p) {
            app.ui.status = e;
            app.ui.status_error = true;
            break;
        }
    }
    set_selection(ctx, salt, Selection::default());
}

/// Export what the list drawn with `salt` has selected as a Photoshop `.grd`
/// (`gradient.presets.exportGrd`), asking where to save it.
pub(crate) fn export_selected(app: &mut PhotocraftApp, ctx: &egui::Context, salt: &str) {
    let sel = selection(ctx, salt);
    if sel.is_empty() {
        return;
    }
    let presets: Vec<Value> = sel.presets.iter().map(|(g, n)| json!({"preset": n, "group": g})).collect();
    let suggested = match (sel.groups.as_slice(), sel.presets.as_slice()) {
        ([g], []) => g.clone(),
        ([], [(_, n)]) => n.clone(),
        _ => "Gradients".to_string(),
    };
    if let Err(e) = export(app, json!({"groups": sel.groups, "presets": presets}), &suggested)
        && e != crate::file_dialog::CANCELLED
    {
        app.ui.status = e;
        app.ui.status_error = true;
    }
}

fn export(app: &mut PhotocraftApp, params: Value, suggested: &str) -> Result<Value, String> {
    let r = app.run(photocraft_engine::presets::gradients::EXPORT_GRD, params)?;
    let bytes = r["data"].as_str().and_then(photocraft_engine::paint::tile::b64_decode).ok_or("the export returned no data")?;
    let n = r["count"].as_u64().unwrap_or(0);
    let stem: String = suggested.chars().filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    let stem = if stem.trim().is_empty() { "Gradients".to_string() } else { stem.trim().to_string() };
    app.pick_save(&format!("{stem}.grd"), move |app, path| {
        let write = app.services.write.as_mut().ok_or("no writer configured")?;
        write(&path, &bytes)?;
        app.ui.status_error = false;
        app.ui.status = crate::i18n::fmt(
            &crate::i18n::trn(crate::i18n::current(), n, "Exported {n} gradient to {file}", "Exported {n} gradients to {file}"),
            &[("file", &crate::file_open::display_name(&path))],
        );
        Ok(json!({"path": path, "count": n}))
    })
}

/// The New Gradient Preset popup under `button`: a name, saved into the selected group (else the
/// first) with `stops` (`gradient.presets.new` params; none: the tool's current gradient).
pub(crate) fn new_preset_popup(app: &mut PhotocraftApp, button: &egui::Response, salt: &str, stops: impl FnOnce(&PhotocraftApp) -> Value) {
    let name_key = egui::Id::unique(("gradient-new-preset-name", salt));
    let mut create = false;
    egui::Popup::menu(button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let t = Tokens::get(ui.ctx());
        let mut name = ui.data(|d| d.get_temp::<String>(name_key)).unwrap_or_else(|| tl!("Custom").to_string());
        ui.label(egui::RichText::new(tl!("Gradient Name")).color(t.text_dim).size(12.0));
        let field = crate::widgets::text_field(ui, name_key.with("field"), &mut name, tl!("Custom"), 180.0, false).accessible_name(tl!("Gradient Name"));
        if !field.has_focus() && ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.horizontal(|ui| {
            if crate::widgets::primary_button(ui, tl!("OK"), 60.0).clicked() || enter {
                create = true;
                ui.close();
            }
            if crate::widgets::secondary_button(ui, tl!("Cancel"), 60.0).clicked() {
                ui.close();
            }
        });
        ui.data_mut(|d| d.insert_temp(name_key, name));
    });
    if !create {
        return;
    }
    let typed = button.ctx.data(|d| d.get_temp::<String>(name_key)).unwrap_or_default();
    let name = if typed.trim().is_empty() { tl!("Custom").to_string() } else { typed.trim().to_string() };
    let mut p = stops(app);
    p["name"] = json!(name);
    if let Some(g) = selection(&button.ctx, salt).target_group() {
        p["group"] = json!(g);
    }
    match app.run("gradient.presets.new", p) {
        Ok(r) => {
            app.ui.status_error = false;
            app.ui.status = crate::i18n::fmt(tl!("Saved the gradient as \"{name}\""), &[("name", r.get("name").and_then(Value::as_str).unwrap_or(""))]);
        }
        Err(e) => {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }
    button.ctx.data_mut(|d| d.remove::<String>(name_key));
}
