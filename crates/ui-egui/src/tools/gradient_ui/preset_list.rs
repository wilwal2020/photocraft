//! The gradient presets as Photoshop lists them (user request, 2026-12-01: PhotoCraft's list took
//! far more room): a slim folder row per group (chevron, folder icon, name) packed one point
//! apart, and an open group's swatches tight under it. Shared by the Gradient picker (the options
//! bar's swatch and the Properties panel's Presets swatch) and the Gradient Map's Gradient Editor.
//!
//! Groups and gradients can be selected, several with Ctrl (one more) or Shift (the run from the
//! last one clicked) held, then deleted or exported as a `.grd` (a right-click on one, or the
//! host's buttons and menu). New Group (user request) makes a group, named in place, and moves
//! the selected gradients into it; a right-click also renames a group or moves the selected
//! gradients to another ([`apply`]). Gradients and groups drag to another place (a group dropped
//! anywhere on a group's row or gradients), and the arrow keys step through the gradients (user
//! request).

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

/// Where a Shift-click's run starts: the gradient or group last clicked without Shift.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Anchor {
    Group(String),
    Preset(String, String),
}

fn anchor_key(salt: &str) -> egui::Id {
    egui::Id::unique(("gradient-preset-anchor", salt))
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
    /// Make a new group, with the selected gradients in it (its right-click menu, or the host's
    /// New Group button).
    pub new_group: bool,
    /// Move the selected gradients into this group (its right-click menu).
    pub move_to: Option<String>,
    /// A group renamed in place: (old name, new name).
    pub rename: Option<(String, String)>,
    /// Gradients dragged and dropped: (them as (group, name), in order; the group dropped in;
    /// where in it, counting its gradients as drawn).
    pub drop: Option<Dropped>,
    /// A group dragged to another place: (it, where among the groups once it's taken out).
    pub move_group: Option<(String, usize)>,
}

/// Gradients dropped: (them as (group, name), in order; the group; where in it).
pub(crate) type Dropped = (Vec<(String, String)>, String, usize);

/// Gradients being dragged in the list drawn with `salt`, as (group, name).
struct DragItems {
    salt: String,
    items: Vec<(String, String)>,
}

/// A group being dragged in the list drawn with `salt`.
struct DragGroup {
    salt: String,
    group: String,
}

/// Gradients dropped on `resp`. Only when gradients are what is dragged: egui's
/// `dnd_release_payload` takes the payload whatever its type, so asking for gradients threw away
/// a dragged group before the list could place it (user report, 2026-12-08: groups didn't move).
fn released_items(resp: &egui::Response) -> Option<std::sync::Arc<DragItems>> {
    if egui::DragAndDrop::has_payload_of_type::<DragItems>(&resp.ctx) { resp.dnd_release_payload::<DragItems>() } else { None }
}

fn swatch_id(salt: &str, group: &str, name: &str) -> egui::Id {
    egui::Id::unique(("gradient-preset-swatch", salt, group, name))
}

/// The selection ring: dark, the accent, then light, so it shows on any gradient.
fn selected_ring(painter: &egui::Painter, r: egui::Rect, accent: egui::Color32) {
    painter.rect_stroke(r, 0.0, Stroke::new(1.0, egui::Color32::from_black_alpha(200)), StrokeKind::Inside);
    painter.rect_stroke(r.shrink(1.0), 0.0, Stroke::new(2.0, accent), StrokeKind::Inside);
    painter.rect_stroke(r.shrink(3.0), 0.0, Stroke::new(1.0, egui::Color32::from_white_alpha(220)), StrokeKind::Inside);
}

/// The group being renamed in place in the list drawn with `salt`: (its name, the text typed).
fn renaming_key(salt: &str) -> egui::Id {
    egui::Id::unique(("gradient-preset-group-renaming", salt))
}

/// Start renaming `group` in place in the list drawn with `salt`.
pub(crate) fn start_renaming(ctx: &egui::Context, salt: &str, group: &str) {
    ctx.data_mut(|d| d.insert_temp(renaming_key(salt), (group.to_string(), group.to_string())));
}

/// Is a group being renamed in place in the list drawn with `salt`?
#[cfg(test)]
pub(crate) fn renaming(ctx: &egui::Context, salt: &str) -> Option<String> {
    ctx.data(|d| d.get_temp::<(String, String)>(renaming_key(salt))).map(|r| r.0)
}

fn folder_key(salt: &str, gi: usize, name: &str) -> egui::Id {
    egui::Id::unique(("gradient-preset-folder", salt, gi, name))
}

/// Draw `groups` (Foreground and Background resolved to `fg` and `bg`; `opaque` drops
/// transparency, for a Gradient Map), with the selection outlined, or `current` when nothing is
/// selected. A click on a gradient picks it and selects it alone; on a folder, opens or closes it
/// and selects it alone. With Ctrl a click adds to the selection or takes away from it; with Shift
/// it selects the run from the last one clicked (gradients across open groups, as drawn; with
/// Ctrl too, added to the selection), as in Photoshop.
/// A folder's open state is kept per `salt` and name; the first starts open.
///
/// Gradients drag to another place or group (the selected ones together), and groups to
/// another place. With a gradient clicked, the arrow keys step to the next one (Up and Down by
/// rows) and use it.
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
    // Ctrl adds or takes away one; Shift selects the run from the last one clicked (with Ctrl
    // too, adds it), as in Photoshop.
    let (command, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let mut anchor = ui.data(|d| d.get_temp::<Anchor>(anchor_key(salt)));
    // A gradient Shift-clicked: its run is chosen once every gradient drawn is known.
    let mut range_to: Option<(String, String)> = None;
    ui.spacing_mut().item_spacing = vec2(2.0, 1.0);
    let band = t.card.lerp_to_gamma(t.text, 0.05);
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let ours_items = |p: Option<std::sync::Arc<DragItems>>| p.filter(|p| p.salt == salt);
    let ours_group = |p: Option<std::sync::Arc<DragGroup>>| p.filter(|p| p.salt == salt);
    let mark = |ui: &egui::Ui, a: egui::Pos2, b: egui::Pos2| ui.painter().line_segment([a, b], Stroke::new(2.0, t.accent));
    // Each gradient drawn: (group, item, where, id), for the arrow keys.
    let mut swatches: Vec<(usize, usize, egui::Rect, egui::Id)> = Vec::new();
    // The dragged gradient's look, for the copy under the pointer.
    let mut ghost: Option<Vec<(f32, [f32; 4])>> = None;
    let dragged = ours_items(egui::DragAndDrop::payload::<DragItems>(ui.ctx()));
    // Each group drawn: (its row, the bottom of its open gradients), where a dragged group lands.
    let mut blocks: Vec<(egui::Rect, f32)> = Vec::with_capacity(groups.len());
    for (gi, g) in groups.iter().enumerate() {
        let key = folder_key(salt, gi, &g.name);
        let open = ui.data_mut(|d| *d.get_persisted_mut_or(key, gi == 0));
        let chosen = sel.groups.contains(&g.name);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
        blocks.push((r, r.bottom()));
        let items_over = ours_items(resp.dnd_hover_payload::<DragItems>());
        let fill = if chosen || items_over.is_some() {
            t.accent_soft
        } else if resp.hovered() {
            t.hover
        } else {
            band
        };
        ui.painter().rect_filled(r, 0.0, fill);
        if chosen || items_over.is_some() {
            ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        // Dragged: gradients dropped on a group go in at its end; a group goes above or below
        // (where is decided once every group is drawn, see `group_drop`).
        if resp.drag_started() {
            egui::DragAndDrop::set_payload(ui.ctx(), DragGroup { salt: salt.to_string(), group: g.name.clone() });
        }
        if let Some(p) = ours_items(released_items(&resp)) {
            out.drop = Some((p.items.clone(), g.name.clone(), g.items.len()));
        }
        let left = r.left();
        let icon = |x: f32, name: &str, size: f32, tint| {
            crate::icons::paint(ui, egui::Rect::from_center_size(egui::pos2(left + x, r.center().y), vec2(size, size)), name, size, tint)
        };
        icon(10.0, if open { "chevron-down" } else { "chevron-right" }, 12.0, t.text_dim);
        icon(27.0, "folder", 14.0, t.text_dim);
        let editing = ui.data(|d| d.get_temp::<(String, String)>(renaming_key(salt))).filter(|(n, _)| *n == g.name);
        if let Some((old, mut text)) = editing {
            // Named in place: Enter or a click away keeps the name, Escape the old one.
            let field_rect = egui::Rect::from_min_max(egui::pos2(left + 38.0, r.top() + 2.0), egui::pos2(r.right() - 4.0, r.bottom() - 2.0));
            let field = ui.put(field_rect, egui::TextEdit::singleline(&mut text).id(renaming_key(salt).with("field")).font(egui::FontId::proportional(12.0)));
            let field = field.accessible_name(tl!("Group Name"));
            if !field.has_focus() && !field.lost_focus() && ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.data_mut(|d| d.remove::<(String, String)>(renaming_key(salt)));
            } else if field.lost_focus() {
                ui.data_mut(|d| d.remove::<(String, String)>(renaming_key(salt)));
                let text = text.trim().to_string();
                if !text.is_empty() && text != old {
                    out.rename = Some((old, text));
                }
            } else {
                ui.data_mut(|d| d.insert_temp(renaming_key(salt), (old, text)));
            }
        } else {
            ui.painter().text(egui::pos2(left + 40.0, r.center().y), egui::Align2::LEFT_CENTER, &g.name, egui::FontId::proportional(12.0), t.text);
        }
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &g.name));
        if resp.clicked() && click_group(&mut sel, &mut anchor, groups, gi, (command, shift)) {
            ui.data_mut(|d| d.insert_persisted(key, !open));
        }
        if resp.secondary_clicked() && !chosen {
            sel = Selection { groups: vec![g.name.clone()], presets: Vec::new() };
        }
        resp.context_menu(|ui| menu(ui, groups, &sel, &mut out, salt));
        if !open || g.items.is_empty() {
            continue;
        }
        ui.add_space(1.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            for (ii, item) in g.items.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
                let wid = swatch_id(salt, &g.name, &item.name);
                // Dragging a gradient moves it, not the window the list is in.
                let resp = ui.interact(r, wid, Sense::click_and_drag());
                swatches.push((gi, ii, r, wid));
                let mut stops = item.resolve(fg, bg);
                if opaque {
                    stops.iter_mut().for_each(|s| s.1[3] = 1.0);
                }
                crate::preset_panels::paint_gradient(ui, r, &stops);
                let id = (g.name.clone(), item.name.clone());
                if dragged.as_ref().is_some_and(|d| d.items.first() == Some(&id)) {
                    ghost = Some(stops.clone());
                }
                let selected = if sel.is_empty() { current == Some(item.name.as_str()) } else { sel.presets.contains(&id) };
                if selected {
                    selected_ring(ui.painter(), r, t.accent);
                } else {
                    let stroke = if resp.hovered() { Stroke::new(1.0, t.text) } else { Stroke::new(1.0, t.card_border) };
                    ui.painter().rect_stroke(r, 0.0, stroke, StrokeKind::Inside);
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &item.name));
                let resp = resp.on_hover_text(&item.name);
                if resp.drag_started() {
                    // The selected gradients go together when this is one of them.
                    let mut items: Vec<(String, String)> =
                        if sel.presets.contains(&id) && sel.presets.len() > 1 { sel.presets.clone() } else { vec![id.clone()] };
                    let order = |p: &(String, String)| {
                        groups
                            .iter()
                            .enumerate()
                            .find_map(|(gj, x)| (x.name == p.0).then(|| (gj, x.items.iter().position(|i| i.name == p.1))))
                            .unwrap_or((usize::MAX, None))
                    };
                    items.sort_by_key(order);
                    egui::DragAndDrop::set_payload(ui.ctx(), DragItems { salt: salt.to_string(), items });
                }
                // Dropped on a gradient: before it, or after it on its right half.
                let after = pointer.is_some_and(|p| p.x > r.center().x);
                if ours_items(resp.dnd_hover_payload::<DragItems>()).is_some() {
                    let x = if after { r.right() + 1.0 } else { r.left() - 1.0 };
                    mark(ui, egui::pos2(x, r.top()), egui::pos2(x, r.bottom()));
                }
                if let Some(p) = ours_items(released_items(&resp)) {
                    out.drop = Some((p.items.clone(), g.name.clone(), ii + usize::from(after)));
                }
                if resp.clicked() {
                    if shift {
                        range_to = Some(id.clone());
                    } else if command {
                        Selection::toggle(&mut sel.presets, id.clone());
                        anchor = Some(Anchor::Preset(id.0.clone(), id.1.clone()));
                    } else {
                        anchor = Some(Anchor::Preset(id.0.clone(), id.1.clone()));
                        out.picked = Some((gi, ii));
                        sel = Selection { groups: Vec::new(), presets: vec![id.clone()] };
                        resp.request_focus();
                    }
                }
                if resp.secondary_clicked() && !sel.presets.contains(&id) {
                    sel = Selection { groups: Vec::new(), presets: vec![id] };
                }
                resp.context_menu(|ui| menu(ui, groups, &sel, &mut out, salt));
            }
        });
        if let Some(b) = blocks.last_mut() {
            b.1 = ui.min_rect().bottom();
        }
        ui.add_space(3.0);
    }
    if let Some(to) = range_to {
        select_run(&mut sel, &mut anchor, groups, &swatches, current, &to, command);
    }
    // A group dragged over the list: a line where it would go, and it goes there when dropped.
    if let Some(p) = ours_group(egui::DragAndDrop::payload::<DragGroup>(ui.ctx())) {
        out.move_group = place_group(ui, groups, &blocks, &p.group, t.accent);
    }
    // What is being dragged follows the pointer.
    if let Some(pos) = ui.ctx().pointer_hover_pos() {
        let at = pos + vec2(10.0, 10.0);
        if let Some(stops) = ghost {
            egui::Area::new(egui::Id::unique(("gradient-preset-ghost", salt))).order(egui::Order::Tooltip).fixed_pos(at).interactable(false).show(
                ui.ctx(),
                |ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
                    crate::preset_panels::paint_gradient(ui, r, &stops);
                    selected_ring(ui.painter(), r, t.accent);
                },
            );
        } else if let Some(p) = ours_group(egui::DragAndDrop::payload::<DragGroup>(ui.ctx())) {
            egui::Area::new(egui::Id::unique(("gradient-preset-ghost", salt))).order(egui::Order::Tooltip).fixed_pos(at).interactable(false).show(
                ui.ctx(),
                |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(&p.group));
                },
            );
        }
    }
    // The arrow keys, with a gradient clicked (it keeps them, so they don't also nudge the layer).
    if let Some(k) = swatches.iter().position(|s| ui.memory(|m| m.has_focus(s.3))) {
        let filter = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(swatches[k].3, filter));
        use egui::Key;
        let key = ui
            .input_mut(|i| [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown].into_iter().find(|&key| i.consume_key(egui::Modifiers::NONE, key)));
        if let Some(next) = key.and_then(|key| step(&swatches, k, key)) {
            let (gi, ii, r, wid) = swatches[next];
            if let Some(item) = groups.get(gi).and_then(|g| g.items.get(ii)) {
                out.picked = Some((gi, ii));
                sel = Selection { groups: Vec::new(), presets: vec![(groups[gi].name.clone(), item.name.clone())] };
                anchor = Some(Anchor::Preset(groups[gi].name.clone(), item.name.clone()));
                ui.memory_mut(|m| m.request_focus(wid));
                ui.scroll_to_rect(r, None);
            }
        }
    }
    set_selection(ui.ctx(), salt, sel);
    if let Some(a) = anchor {
        ui.data_mut(|d| d.insert_temp(anchor_key(salt), a));
    }
    out
}

/// A click on group `gi`'s row (`mods`: Ctrl, Shift): Shift after a group was clicked selects
/// the groups from it to this one (with Ctrl, adds them); Ctrl or Shift alone adds or takes away
/// this one; a plain click selects it alone. True when the folder opens or closes (a plain click).
fn click_group(sel: &mut Selection, anchor: &mut Option<Anchor>, groups: &[Group<GradientPreset>], gi: usize, (command, shift): (bool, bool)) -> bool {
    let Some(name) = groups.get(gi).map(|g| g.name.clone()) else { return false };
    let from = match (&*anchor, shift) {
        (Some(Anchor::Group(a)), true) => groups.iter().position(|x| x.name == *a),
        _ => None,
    };
    if let Some(from) = from {
        let run = groups.iter().skip(from.min(gi)).take(from.abs_diff(gi) + 1).map(|x| x.name.clone());
        if command {
            for n in run {
                if !sel.groups.contains(&n) {
                    sel.groups.push(n);
                }
            }
        } else {
            *sel = Selection { groups: run.collect(), presets: Vec::new() };
        }
        return false;
    }
    *anchor = Some(Anchor::Group(name.clone()));
    if command || shift {
        Selection::toggle(&mut sel.groups, name);
        false
    } else {
        *sel = Selection { groups: vec![name], presets: Vec::new() };
        true
    }
}

/// A Shift-click on gradient `to`: select the run from the anchor (else the first selected
/// gradient, the one in use, `to` itself) to it, among the gradients drawn (`swatches`, in
/// order), replacing the selection or, with Ctrl (`add`), adding to it.
fn select_run(
    sel: &mut Selection,
    anchor: &mut Option<Anchor>,
    groups: &[Group<GradientPreset>],
    swatches: &[(usize, usize, egui::Rect, egui::Id)],
    current: Option<&str>,
    to: &(String, String),
    add: bool,
) {
    let drawn: Vec<(String, String)> =
        swatches.iter().filter_map(|&(gi, ii, _, _)| groups.get(gi).and_then(|g| g.items.get(ii).map(|i| (g.name.clone(), i.name.clone())))).collect();
    let at = |p: &(String, String)| drawn.iter().position(|x| x == p);
    let from = match &*anchor {
        Some(Anchor::Preset(g, n)) => at(&(g.clone(), n.clone())),
        _ => None,
    }
    .or_else(|| sel.presets.first().and_then(at))
    .or_else(|| current.and_then(|c| drawn.iter().position(|x| x.1 == c)))
    .or_else(|| at(to));
    let (Some(from), Some(end)) = (from, at(to)) else { return };
    if let Some((g, n)) = drawn.get(from) {
        *anchor = Some(Anchor::Preset(g.clone(), n.clone()));
    }
    let run = drawn.iter().skip(from.min(end)).take(from.abs_diff(end) + 1).cloned();
    if add {
        for p in run {
            if !sel.presets.contains(&p) {
                sel.presets.push(p);
            }
        }
    } else {
        *sel = Selection { groups: Vec::new(), presets: run.collect() };
    }
}

/// Group `dragged` over the list (`blocks`: each group's row and the bottom of its gradients):
/// the line where it would go, and on release the move, as (it, its index once taken out).
fn place_group(ui: &egui::Ui, groups: &[Group<GradientPreset>], blocks: &[(egui::Rect, f32)], dragged: &str, accent: egui::Color32) -> Option<(String, usize)> {
    let pos = ui.input(|i| i.pointer.interact_pos())?;
    let from = groups.iter().position(|x| x.name == dragged)?;
    let area = egui::Rect::from_x_y_ranges(ui.min_rect().x_range(), ui.clip_rect().y_range());
    let at = group_drop(blocks, pos.y);
    if !area.contains(pos) || at == from || at == from + 1 {
        return None;
    }
    let y = blocks.get(at).map_or_else(|| blocks.last().map_or(area.top(), |b| b.1 + 1.0), |b| b.0.top());
    ui.painter().line_segment([egui::pos2(area.left(), y), egui::pos2(area.right(), y)], Stroke::new(2.0, accent));
    if !ui.input(|i| i.pointer.any_released()) {
        return None;
    }
    egui::DragAndDrop::clear_payload(ui.ctx());
    Some((dragged.to_string(), if from < at { at - 1 } else { at }))
}

/// Where among the groups one dragged to height `y` goes, counting them as drawn (`blocks`: each
/// one's row and the bottom of its open gradients): before a group over the top half of its row,
/// after it lower down in its row or among its gradients, after the last one under the list.
fn group_drop(blocks: &[(egui::Rect, f32)], y: f32) -> usize {
    for (i, (row, bottom)) in blocks.iter().enumerate() {
        if y < row.center().y {
            return i;
        }
        if y <= *bottom {
            return i + 1;
        }
    }
    blocks.len()
}

/// The gradient an arrow key goes to from `swatches[k]`: Left and Right the one before and
/// after, as listed; Up and Down the nearest across in the row above or below.
fn step(swatches: &[(usize, usize, egui::Rect, egui::Id)], k: usize, key: egui::Key) -> Option<usize> {
    let here = swatches.get(k)?.2.center();
    let row = |up: bool| {
        let beyond = |c: egui::Pos2| if up { c.y < here.y - SWATCH * 0.5 } else { c.y > here.y + SWATCH * 0.5 };
        let near_y = swatches.iter().map(|s| s.2.center()).filter(|c| beyond(*c)).map(|c| (c.y - here.y).abs()).fold(f32::INFINITY, f32::min);
        swatches
            .iter()
            .enumerate()
            .filter(|(_, s)| beyond(s.2.center()) && ((s.2.center().y - here.y).abs() - near_y).abs() < SWATCH * 0.5)
            .min_by(|a, b| (a.1.2.center().x - here.x).abs().total_cmp(&(b.1.2.center().x - here.x).abs()))
            .map(|(i, _)| i)
    };
    match key {
        egui::Key::ArrowLeft => k.checked_sub(1),
        egui::Key::ArrowRight => (k + 1 < swatches.len()).then_some(k + 1),
        egui::Key::ArrowUp => row(true),
        egui::Key::ArrowDown => row(false),
        _ => None,
    }
}

/// A right-click's menu: delete or export what is selected, a new group (the selected gradients
/// go in it), rename a selected group, move the selected gradients to another group.
fn menu(ui: &mut egui::Ui, all: &[Group<GradientPreset>], sel: &Selection, out: &mut ListOut, salt: &str) {
    if ui.button(tl!("New Group")).clicked() {
        out.new_group = true;
        ui.close();
    }
    if let [g] = sel.groups.as_slice()
        && sel.presets.is_empty()
        && ui.button(tl!("Rename Group…")).clicked()
    {
        start_renaming(ui.ctx(), salt, g);
        ui.close();
    }
    if !sel.presets.is_empty() {
        ui.menu_button(tl!("Move to Group"), |ui| {
            for g in all {
                let here = sel.presets.iter().all(|(pg, _)| *pg == g.name);
                if ui.add_enabled(!here, egui::Button::new(&g.name)).clicked() {
                    out.move_to = Some(g.name.clone());
                    ui.close();
                }
            }
        });
    }
    ui.separator();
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

/// Carry out what the list drawn with `salt` asked for this frame (`list`): delete, export, a new
/// group (named in place; the selected gradients moved into it), a group renamed, the selected
/// gradients moved (`gradient.presets.edit`). Errors go to the status bar.
pub(crate) fn apply(app: &mut PhotocraftApp, ctx: &egui::Context, salt: &str, list: &ListOut) {
    let report = |app: &mut PhotocraftApp, p: Value| match app.run("gradient.presets.edit", p) {
        Ok(v) => Some(v),
        Err(e) => {
            app.ui.status = e;
            app.ui.status_error = true;
            None
        }
    };
    if list.delete {
        delete_selected(app, ctx, salt);
    }
    if list.export {
        export_selected(app, ctx, salt);
    }
    let sel = selection(ctx, salt);
    // Gradients outside the selected groups.
    let loose: Vec<(String, String)> = sel.presets.iter().filter(|(g, _)| !sel.groups.contains(g)).cloned().collect();
    let move_into = |app: &mut PhotocraftApp, to: &str| {
        for (g, n) in &loose {
            if g != to {
                report(app, json!({"action": "move", "preset": n, "group": g, "to": to}));
            }
        }
    };
    if let Some(to) = &list.move_to {
        move_into(app, to);
        set_selection(ctx, salt, Selection { groups: Vec::new(), presets: loose.iter().map(|(_, n)| (to.clone(), n.clone())).collect() });
        open_group(app, ctx, salt, to);
    }
    if list.new_group
        && let Some(r) = report(app, json!({"action": "newGroup", "name": tl!("Group")}))
    {
        let g = r["group"].as_str().unwrap_or_default().to_string();
        move_into(app, &g);
        set_selection(ctx, salt, Selection { groups: vec![g.clone()], presets: Vec::new() });
        open_group(app, ctx, salt, &g);
        start_renaming(ctx, salt, &g);
    }
    if let Some((items, to, index)) = &list.drop {
        // Those dropped from before the spot in the same group don't count; each goes to the
        // group's end, in order, then from there to its place.
        let target: Vec<String> =
            app.session.presets.gradients.iter().find(|g| g.name == *to).map(|g| g.items.iter().map(|i| i.name.clone()).collect()).unwrap_or_default();
        let ahead = items.iter().filter(|(g, n)| g == to && target.iter().position(|x| x == n).is_some_and(|i| i < *index)).count();
        let at = index.saturating_sub(ahead);
        let all_moved = items.iter().all(|(g, n)| report(app, json!({"action": "move", "preset": n, "group": g, "to": to})).is_some());
        if all_moved {
            for (k, (_, n)) in items.iter().enumerate() {
                report(app, json!({"action": "move", "preset": n, "group": to, "to": to, "index": at + k}));
            }
        }
        set_selection(ctx, salt, Selection { groups: Vec::new(), presets: items.iter().map(|(_, n)| (to.clone(), n.clone())).collect() });
        open_group(app, ctx, salt, to);
    }
    if let Some((g, index)) = &list.move_group
        && report(app, json!({"action": "moveGroup", "group": g, "index": index})).is_some()
    {
        set_selection(ctx, salt, Selection { groups: vec![g.clone()], presets: Vec::new() });
    }
    if let Some((old, new)) = &list.rename
        && let Some(r) = report(app, json!({"action": "renameGroup", "group": old, "name": new}))
    {
        let g = r["group"].as_str().unwrap_or(new).to_string();
        let mut sel = selection(ctx, salt);
        sel.groups.iter_mut().filter(|x| *x == old).for_each(|x| x.clone_from(&g));
        sel.presets.iter_mut().filter(|(x, _)| x == old).for_each(|(x, _)| x.clone_from(&g));
        set_selection(ctx, salt, sel);
        open_group(app, ctx, salt, &g);
    }
}

/// Open `group`'s folder in the list drawn with `salt`.
fn open_group(app: &PhotocraftApp, ctx: &egui::Context, salt: &str, group: &str) {
    if let Some(gi) = app.session.presets.gradients.iter().position(|g| g.name == group) {
        ctx.data_mut(|d| d.insert_persisted(folder_key(salt, gi, group), true));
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
