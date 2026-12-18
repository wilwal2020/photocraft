//! New Lighting's window, and the Lighting panel's Layers… (user request, 2026-12-09): which
//! layers are the line art, the characters' flat colours and the background. Each starts empty
//! (found by themselves); Set from Selected takes the layers selected in the Layers panel (a
//! group stands for everything inside it). The window stays open while layers are picked.

use std::cell::RefCell;

use photocraft_doc::LayerId;
use photocraft_doc::lighting::{MapSource, RigLayers};
use photocraft_engine::lighting_cmds::{MAPS_ID, NEW_ID};
use serde_json::{Value, json};

use crate::theme::Tokens;
use crate::{PhotocraftApp, widgets};

#[derive(Clone, Debug)]
struct Win {
    /// The Lighting group whose layers are changed; `None`: a new one is made.
    group: Option<u64>,
    shapes: MapSource,
    shadows: MapSource,
    occlusion: MapSource,
    layers: RigLayers,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
}

/// Opens the window for a new Lighting group, its sources as last made with (user request,
/// 2026-12-10).
pub fn open_new(app: &PhotocraftApp) {
    let src = |k: &str| crate::dialog_memory::new_lighting_source(app, k);
    let win = Win { group: None, shapes: src("shapes"), shadows: src("shadows"), occlusion: src("occlusion"), layers: RigLayers::default() };
    WIN.with(|w| *w.borrow_mut() = Some(win));
}

/// Opens the window for Lighting group `group`'s layers.
pub fn open_edit(group: u64, layers: &RigLayers) {
    let win = Win { group: Some(group), shapes: MapSource::Local, shadows: MapSource::Local, occlusion: MapSource::Local, layers: layers.clone() };
    WIN.with(|w| *w.borrow_mut() = Some(win));
}

fn note(ui: &mut egui::Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(text).size(11.0).color(t.text_dim));
}

/// The names of `ids`, or `None` when empty.
fn names(app: &PhotocraftApp, ids: &[u64]) -> Option<String> {
    let d = app.session.active()?;
    let v: Vec<String> = ids.iter().filter_map(|id| d.doc.layer(LayerId(*id)).map(|l| l.name.clone())).collect();
    (!v.is_empty()).then(|| v.join(", "))
}

/// The layers selected in the Layers panel, Lighting groups left out.
fn selected(app: &PhotocraftApp) -> Vec<u64> {
    let Some(d) = app.session.active() else { return Vec::new() };
    d.selected_layers().into_iter().filter(|id| d.doc.layer(*id).is_some_and(|l| l.lighting.is_none())).map(|id| id.0).collect()
}

/// One row: what it is, what is chosen, and Set from Selected / Clear.
fn row(app: &PhotocraftApp, ui: &mut egui::Ui, label: &str, hint: &str, list: &mut Vec<u64>) {
    let t = Tokens::get(ui.ctx());
    ui.label(egui::RichText::new(label).strong());
    let chosen = names(app, list);
    let text = chosen.clone().unwrap_or_else(|| hint.to_string());
    ui.add(egui::Label::new(egui::RichText::new(text).size(11.0).color(if chosen.is_some() { t.text } else { t.text_dim })).truncate());
    ui.horizontal(|ui| {
        let sel = selected(app);
        let set = ui.add_enabled_ui(!sel.is_empty(), |ui| widgets::secondary_button(ui, "Set from Selected", 0.0)).inner;
        if set.on_hover_text("Use the layers selected in the Layers panel (a group: every layer in it)").clicked() {
            *list = sel;
        }
        if !list.is_empty() && widgets::secondary_button(ui, "Clear", 0.0).clicked() {
            list.clear();
        }
    });
    ui.add_space(6.0);
}

fn params(win: &Win) -> Value {
    let mut p = json!({"lineArt": win.layers.line_art, "flats": win.layers.flats, "background": win.layers.background});
    match win.group {
        Some(g) => p["layer"] = json!(g),
        None => {
            let s = |m: MapSource| if m == MapSource::NanoBanana { "nanoBanana" } else { "local" };
            p["shapes"] = json!(s(win.shapes));
            p["shadows"] = json!(s(win.shadows));
            p["occlusion"] = json!(s(win.occlusion));
        }
    }
    p
}

/// The window, each frame while open.
pub fn window(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(mut win) = WIN.with(|w| w.borrow().clone()) else { return };
    if app.session.active().is_none()
        || win.group.is_some_and(|g| app.session.active().is_none_or(|d| d.doc.layer(LayerId(g)).is_none_or(|l| l.lighting.is_none())))
    {
        WIN.with(|w| *w.borrow_mut() = None);
        return;
    }
    let mut open = true;
    let mut go = false;
    let mut cancel = false;
    let title = if win.group.is_some() { "Lighting Layers" } else { "New Lighting" };
    egui::Window::new(title).id(egui::Id::unique("lighting-layers-window")).collapsible(false).resizable(false).default_width(340.0).open(&mut open).show(ctx, |ui| {
        ui.set_width(340.0);
        if win.group.is_none() {
            let src = [(MapSource::Local, "This computer"), (MapSource::NanoBanana, "Nano Banana 3 (online, paid)")];
            ui.horizontal(|ui| {
                ui.label("Shapes from");
                widgets::dropdown(ui, "nl-shapes", "Shapes from", &mut win.shapes, &src, 200.0);
            });
            ui.horizontal(|ui| {
                ui.label("Shadows from");
                widgets::dropdown(ui, "nl-shadows", "Shadows from", &mut win.shadows, &src, 200.0);
            });
            ui.horizontal(|ui| {
                ui.label("Occlusion from");
                widgets::dropdown(ui, "nl-occlusion", "Occlusion from", &mut win.occlusion, &src, 200.0);
            });
            let _ = crate::ai_funds_ui::Ledger::of(app);
            note(ui, &format!("Nano Banana 3 maps are sent to Google and cost about {} each; this computer's are free.", crate::ai_funds_ui::price(0.07)));
            ui.add_space(6.0);
            widgets::hairline(ui);
            ui.add_space(4.0);
        }
        note(ui, "Which layers are what. Left empty, they are found by themselves (Color Fills are the flats). Select layers or groups in the Layers panel, then Set from Selected.");
        ui.add_space(6.0);
        row(app, ui, "Line Art", "Found by itself (a Line Weight layer, or thin black lines)", &mut win.layers.line_art);
        row(app, ui, "Character Flats", "Found by itself (the Color Fills below the line art)", &mut win.layers.flats);
        row(app, ui, "Background", "None (only needed for a painted background)", &mut win.layers.background);
        widgets::hairline(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let label = if win.group.is_some() { "Refresh Maps" } else { "Make Lighting" };
            if widgets::primary_button(ui, label, 110.0).clicked() {
                go = true;
            }
            if widgets::secondary_button(ui, "Cancel", 80.0).clicked() {
                cancel = true;
            }
        });
    });
    if go {
        let cmd = if win.group.is_some() { MAPS_ID } else { NEW_ID };
        let p = params(&win);
        if win.group.is_none() {
            crate::dialog_memory::used_new_lighting(app, &p);
        }
        if let Err(e) = app.run(cmd, p) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
    }
    let keep = open && !go && !cancel;
    WIN.with(|w| *w.borrow_mut() = keep.then_some(win));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sends_the_chosen_layers() {
        let win = Win {
            group: None,
            shapes: MapSource::NanoBanana,
            shadows: MapSource::Local,
            occlusion: MapSource::NanoBanana,
            layers: RigLayers { line_art: vec![4], flats: vec![7, 9], background: vec![] },
        };
        let p = params(&win);
        assert_eq!(p, json!({"lineArt": [4], "flats": [7, 9], "background": [], "shapes": "nanoBanana", "shadows": "local", "occlusion": "nanoBanana"}));
        let p = params(&Win { group: Some(3), ..win });
        assert_eq!(p["layer"], json!(3));
        assert!(p.get("shapes").is_none());
    }
}
