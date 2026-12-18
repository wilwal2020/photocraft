//! Layers panel row: the right-hand indicators and the name between them and the thumbnails
//! (#144).
//!
//! The indicators (lock, fx badge with its effects triangle, link, the line-art link of Line
//! Weight and Line Thinning, the Fill tool's reference-layer mark, the blend-mode label) are
//! laid out first, from the row's right edge inward; the name gets the width that is left and
//! is cut with an ellipsis, so a long name never runs under an indicator at any panel width or
//! UI scale. The blend-mode label is optional: it is dropped before the name gets too narrow.
//! The rects drawn each frame are recorded ([`recorded`]) for tests and automation.

use egui::{Align2, FontId, Galley, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use photocraft_color::BlendMode;
use photocraft_doc::{Adjustment, Document, Layer, LayerContent, LayerId};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::icons;
use crate::theme::{self, Tokens};

/// Space kept free at a row's right edge: the overlay scrollbar sits there.
pub const RIGHT_PAD: f32 = 10.0;
/// Gap between indicators, and between the name and the first indicator.
const GAP: f32 = 4.0;
/// Width of an icon indicator (lock, link).
const ICON_W: f32 = 14.0;
/// Width of the effects triangle beside the fx badge.
const TRIANGLE_W: f32 = 10.0;
/// The blend-mode label is shown only while the name keeps at least this much room.
pub const MIN_NAME_W: f32 = 64.0;

/// A right-hand row indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indicator {
    /// An adjustment PhotoCraft keeps as imported but cannot render (#6541).
    Unsupported,
    Lock,
    FxTriangle,
    Fx,
    SmartFilters,
    Link,
    /// A line art layer and the Line Weight and Line Thinning layers made from it: the same
    /// chain in one colour a set (user request: see which layers are connected).
    LineLink,
    /// A reference layer for the Fill tool (`layer.setReference`).
    Reference,
    /// Blend If or other advanced blending is set (Photoshop's overlapping squares); a click
    /// opens Blending Options.
    BlendIf,
    Blend,
}

/// Whether `l` blends in a way its blend mode and opacity don't show: Blend If ranges, or
/// Advanced Blending (knockout, channels, clipping options).
pub fn advanced_blending(l: &Layer) -> bool {
    !l.blend_if.is_default() || !l.advanced.is_default()
}

/// Where one row's name and indicators went this frame (screen points).
#[derive(Clone, Debug)]
pub struct RowRects {
    pub layer: u64,
    pub row: Rect,
    /// Visible layer thumbnail; None when thumbnails are disabled.
    pub thumbnail: Option<Rect>,
    /// The name as painted (after truncation); `None` when there was no room for it.
    pub name: Option<Rect>,
    pub indicators: Vec<(Indicator, Rect)>,
}

/// Lay out `items` (right to left, with their widths; `Blend` is optional) inside `row`,
/// leaving the name the span from `name_left`. Returns the indicator rects and the name's
/// right limit.
pub fn layout(row: Rect, name_left: f32, items: &[(Indicator, f32)]) -> (Vec<(Indicator, Rect)>, f32) {
    let mut right = row.right() - RIGHT_PAD;
    let mut out = Vec::with_capacity(items.len());
    for &(kind, w) in items {
        let w = w.max(0.0);
        // The fx badge hugs its triangle; everything else keeps a gap.
        let gap = if kind == Indicator::Fx && out.last().is_some_and(|(k, _)| *k == Indicator::FxTriangle) { 1.0 } else { GAP };
        let left = right - w;
        if kind == Indicator::Blend && left - GAP - name_left < MIN_NAME_W {
            continue;
        }
        out.push((kind, Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()))));
        right = left - gap;
    }
    let name_right = out.last().map_or(right, |(_, r)| r.left() - GAP);
    (out, name_right)
}

/// The PSD key of the adjustment `l` holds when PhotoCraft keeps it as imported but cannot
/// render it.
pub fn unsupported_key(l: &Layer) -> Option<&str> {
    match &l.content {
        LayerContent::Adjustment(Adjustment::Unsupported { psd_key, .. }) => Some(psd_key),
        _ => None,
    }
}

/// Width the always-shown indicators of `l` take at the row's right (blend label excluded).
pub fn reserved_width(l: &Layer) -> f32 {
    let mut w = RIGHT_PAD;
    if unsupported_key(l).is_some() {
        w += ICON_W + GAP;
    }
    if l.locks.any() {
        w += ICON_W + GAP;
    }
    let smart = crate::smart_ui::has_filters(l);
    if !l.effects.items.is_empty() || smart {
        w += TRIANGLE_W + GAP;
    }
    if !l.effects.items.is_empty() {
        w += 13.0 + GAP;
    }
    if smart {
        w += ICON_W + GAP;
    }
    if l.link_group.is_some() {
        w += ICON_W + GAP;
    }
    // The line art itself has one too, which only the document knows: its name gives way.
    if l.is_line_work() {
        w += ICON_W + GAP;
    }
    if l.reference {
        w += ICON_W + GAP;
    }
    if advanced_blending(l) {
        w += ICON_W + GAP;
    }
    w
}

/// Group indentation for a row at `depth`: 14 pt a level, squeezed when the panel is so narrow
/// that it would leave the name less than [`MIN_NAME_W`] (`fixed` = everything else in the row).
pub fn indent(depth: usize, row_width: f32, fixed: f32) -> f32 {
    (depth as f32 * 14.0).min((row_width - fixed - MIN_NAME_W).max(0.0))
}

/// A single-line galley cut with "…" to `max_width` (nothing when there's no room).
pub fn truncated(painter: &Painter, text: &str, font: FontId, color: egui::Color32, italics: bool, max_width: f32) -> Option<Arc<Galley>> {
    if max_width < 8.0 {
        return None;
    }
    let format = egui::text::TextFormat { font_id: font, color, italics, ..Default::default() };
    let layout = |s: &str, wrap: bool| {
        let mut job = egui::text::LayoutJob::default();
        job.append(s, 0.0, format.clone());
        if wrap {
            job.wrap = egui::text::TextWrapping { max_width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        }
        painter.layout_job(job)
    };
    // A right-to-left name (Arabic, Hebrew) too long for the row is cut at its logical end, so its
    // start stays and "…" is at the left (`bidi_text::elide`).
    if let Some(shown) = crate::bidi_text::elide(text, |s| layout(s, false).size().x <= max_width) {
        return Some(layout(&shown, false));
    }
    // egui puts a right-to-left name into display order itself; left-to-right names are cut at
    // their right end by egui.
    Some(layout(text, true))
}

/// Paint `l`'s right-hand indicators in `row` and handle the effects triangle. Returns the
/// name's right limit, the indicator rects, and whether the triangle was clicked this frame (so
/// the row doesn't also treat the click as a selection).
#[allow(clippy::too_many_arguments)]
pub fn indicators(
    ui: &egui::Ui,
    painter: &Painter,
    row: Rect,
    name_left: f32,
    l: &Layer,
    line: Option<&LineLink>,
    fx_open: bool,
    actions: &mut Vec<(String, Value)>,
) -> (f32, Vec<(Indicator, Rect)>, bool) {
    let t = Tokens::get(ui.ctx());
    let locked = l.locks.any();
    let fx_font = theme::semibold(11.0);
    let blend_font = FontId::proportional(10.5);
    let has_fx = !l.effects.items.is_empty();
    let has_smart = crate::smart_ui::has_filters(l);
    let show_blend = l.blend != BlendMode::Normal && l.blend != BlendMode::PassThrough;
    let fx_galley = has_fx.then(|| painter.layout_no_wrap("fx".into(), fx_font, t.text_dim));
    let blend_galley = show_blend.then(|| painter.layout_no_wrap(tl!(l.blend.label()).into(), blend_font, t.text_faint));
    let mut items = Vec::new();
    let unsupported = unsupported_key(l);
    if unsupported.is_some() {
        items.push((Indicator::Unsupported, ICON_W));
    }
    if locked {
        items.push((Indicator::Lock, ICON_W));
    }
    if has_fx || has_smart {
        items.push((Indicator::FxTriangle, TRIANGLE_W));
    }
    if has_smart {
        items.push((Indicator::SmartFilters, ICON_W));
    }
    if let Some(g) = &fx_galley {
        items.push((Indicator::Fx, g.size().x));
    }
    if l.link_group.is_some() {
        items.push((Indicator::Link, ICON_W));
    }
    if line.is_some() {
        items.push((Indicator::LineLink, ICON_W));
    }
    if l.reference {
        items.push((Indicator::Reference, ICON_W));
    }
    if advanced_blending(l) {
        items.push((Indicator::BlendIf, ICON_W));
    }
    if let Some(g) = &blend_galley {
        items.push((Indicator::Blend, g.size().x));
    }
    let (rects, name_right) = layout(row, name_left, &items);
    let mut clicked = false;
    let cy = row.center().y;
    for &(kind, r) in &rects {
        match kind {
            Indicator::Unsupported => {
                icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "triangle-alert", 12.0, t.warning);
                let key = unsupported.unwrap_or_default();
                let tip = crate::i18n::fmt(tl!("Not rendered: this adjustment ({key}) is kept as imported."), &[("key", key)]);
                ui.interact(r, ui.scope_id().with(("row-unsupported", l.id.0)), Sense::hover()).on_hover_text(tip);
            }
            Indicator::Lock => icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "lock", 12.0, t.text_faint),
            Indicator::Link => icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "link-2", 12.0, t.text_faint),
            Indicator::LineLink => {
                if let Some(link) = line {
                    icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "link", 12.0, link.color);
                    let resp = ui.interact(r, ui.scope_id().with(("line-link", l.id.0)), Sense::hover()).on_hover_text(&link.tip);
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Line art link {}", l.name)));
                }
            }
            Indicator::Reference => {
                icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "fill-tool", 12.0, t.accent);
                ui.interact(r, ui.scope_id().with(("reference-mark", l.id.0)), Sense::hover()).on_hover_text(tl!("Reference layer: the Fill tool reads it"));
            }
            Indicator::BlendIf => {
                let resp = ui.interact(r, ui.scope_id().with(("blend-if-mark", l.id.0)), Sense::click());
                icons::paint(ui, Rect::from_center_size(r.center(), vec2(ICON_W, ICON_W)), "copy", 12.0, if resp.hovered() { t.text } else { t.text_faint });
                if resp.clicked() {
                    clicked = true;
                    actions.push(("layer.select".into(), json!({"layer": l.id.0, "mode": "replace"})));
                    actions.push(("layer.layerStyle.blendingOptions".into(), Value::Null));
                }
                let resp = resp.on_hover_text(tl!("Blend If or advanced blending is set: click for Blending Options"));
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Blending Options {}", l.name)));
            }
            Indicator::Fx => {
                if let Some(g) = fx_galley.clone() {
                    painter.galley(pos2(r.left(), cy - g.size().y / 2.0), g, t.text_dim);
                }
            }
            Indicator::Blend => {
                if let Some(g) = blend_galley.clone() {
                    painter.galley(pos2(r.left(), cy - g.size().y / 2.0), g, t.text_faint);
                }
            }
            Indicator::SmartFilters => {
                let enabled = matches!(&l.content, photocraft_doc::LayerContent::Smart(sm) if sm.filters_enabled);
                crate::smart_ui::paint_badge(painter, r.center(), if enabled { t.icon } else { t.text_faint });
                ui.interact(r, ui.scope_id().with(("smart-filters-badge", l.id.0)), Sense::hover()).on_hover_text(tl!("Smart Filters"));
            }
            Indicator::FxTriangle => {
                let resp = ui.interact(r, ui.scope_id().with(("fx-disclosure", l.id.0)), Sense::click());
                paint_triangle(painter, r.center(), fx_open, if resp.hovered() { t.text } else { t.icon });
                if resp.clicked() {
                    clicked = true;
                    let all = ui.input(|i| i.modifiers.alt);
                    actions.push(("layer.setEffectsExpanded".into(), json!({"layer": l.id.0, "expanded": !fx_open, "all": all})));
                }
                let (verb, name) = (if fx_open { tl!("Collapse") } else { tl!("Expand") }, l.name.clone());
                let tip = if has_smart && fx_open {
                    tl!("Hide the layer's effects and Smart Filters  ({key}-click: all layers)")
                } else if has_smart {
                    tl!("Show the layer's effects and Smart Filters  ({key}-click: all layers)")
                } else if fx_open {
                    tl!("Hide the layer's effects  ({key}-click: all layers)")
                } else {
                    tl!("Show the layer's effects  ({key}-click: all layers)")
                };
                let resp = resp.on_hover_text(crate::i18n::fmt(tip, &[("key", &crate::shortcuts::pretty("Alt"))]));
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{verb} effects {name}")));
            }
        }
    }
    (name_right, rects, clicked)
}

/// The visibility eye of Photoshop's themes: a plain almond outline with a round pupil, about
/// 13 × 8 pt, centred on `c`.
pub fn paint_eye(painter: &Painter, c: Pos2, color: egui::Color32) {
    let (hw, hh) = (6.5, 4.0);
    let stroke = Stroke::new(1.4, color);
    // A cubic whose inner control points sit `k` above its ends peaks at 0.75 k.
    let k = hh / 0.75;
    for dir in [-1.0, 1.0] {
        let lid = [pos2(c.x - hw, c.y), pos2(c.x - hw * 0.45, c.y + dir * k), pos2(c.x + hw * 0.45, c.y + dir * k), pos2(c.x + hw, c.y)];
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(lid, false, egui::Color32::TRANSPARENT, stroke));
    }
    painter.circle_filled(c, 2.2, color);
}

/// A group row's folder glyph in Photoshop's themes, filling `r` (about 15 × 11 pt): the back
/// outlined with its tab, the front flap solid.
pub fn paint_folder(painter: &Painter, r: Rect, color: egui::Color32) {
    let stroke = Stroke::new(1.0, color);
    // Half-pixel insets keep the 1 pt outline crisp.
    let o = r.shrink(0.5);
    let tab_w = (r.width() * 0.42).round();
    let pts = vec![
        o.left_bottom(),
        o.left_top(),
        pos2(o.left() + tab_w, o.top()),
        pos2(o.left() + tab_w, o.top() + 2.0),
        pos2(o.right(), o.top() + 2.0),
        o.right_bottom(),
    ];
    painter.add(Shape::closed_line(pts, stroke));
    let front = Rect::from_min_max(pos2(r.left(), (r.top() + r.height() * 0.45).round()), r.max);
    painter.rect_filled(front, 0.0, color);
}

/// A small disclosure triangle: pointing down when open, right when closed.
pub fn paint_triangle(painter: &Painter, c: Pos2, open: bool, color: egui::Color32) {
    let s = 3.0;
    let pts = if open {
        vec![pos2(c.x - s, c.y - s * 0.6), pos2(c.x + s, c.y - s * 0.6), pos2(c.x, c.y + s * 0.6)]
    } else {
        vec![pos2(c.x - s * 0.6, c.y - s), pos2(c.x + s * 0.6, c.y), pos2(c.x - s * 0.6, c.y + s)]
    };
    painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// Paint `text` left-aligned at `x`, vertically centred on `cy`, cut to end before `right`.
/// Returns the painted rect.
pub fn label(painter: &Painter, x: f32, cy: f32, right: f32, text: &str, font: FontId, color: egui::Color32) -> Option<Rect> {
    let g = truncated(painter, text, font, color, false, right - x)?;
    let r = Align2::LEFT_CENTER.anchor_size(pos2(x, cy), g.size());
    painter.galley(r.min, g, color);
    Some(r)
}

/// Photoshop-style Layers flyout commands. The dock owns tab-group controls, not this menu.
pub fn panel_menu(app: &mut crate::PhotocraftApp, ui: &mut egui::Ui) {
    use crate::layers_panel_ui::run_menu_command;
    use crate::state::LayersPanelDialog;

    let has_doc = app.session.active().is_some();
    if ui.add_enabled(has_doc, egui::Button::new(tl!("New Layer…"))).clicked() {
        app.ui.layers_panel_dialog = Some(LayersPanelDialog::NewLayer(String::new()));
        ui.close();
    }
    // New Group… and New Group from Layers… open the New Group dialog, like their Layer › New twins.
    for (label, id) in [(tl!("New Group…"), crate::new_group_ui::NEW_GROUP), (tl!("New Group from Layers…"), crate::new_group_ui::FROM_LAYERS)] {
        if ui.add_enabled(crate::menus::is_enabled(app, id), egui::Button::new(label)).clicked() {
            let ctx = ui.ctx().clone();
            if let Err(e) = crate::menus::invoke(app, &ctx, id, json!({})) {
                app.ui.status = e;
                app.ui.status_error = true;
            }
            ui.close();
        }
    }
    ui.separator();
    run_menu_command(app, ui, tl!("Flatten Image"), "layer.flattenImage", Some(json!({})));
    ui.separator();
    let mut lock_layers = egui::Button::new(tl!("Lock Layers…"));
    if let Some(key) = crate::shortcuts::shortcut_label(app, "layer.lockLayers") {
        lock_layers = lock_layers.shortcut_text(key);
    }
    if ui.add_enabled(app.session.is_enabled("layer.lockLayers"), lock_layers).clicked() {
        app.ui.layers_panel_dialog = Some(LayersPanelDialog::LockLayers { transparency: false, pixels: false, position: false, artboard: false, all: true });
        ui.close();
    }
    run_menu_command(app, ui, tl!("Rename Layer…"), "layer.renameLayer", Some(json!({})));
    let any_hidden = app.session.active().is_some_and(|st| st.selected_layers().iter().any(|id| st.doc.layer(*id).is_some_and(|l| !l.visible)));
    if any_hidden {
        run_menu_command(app, ui, tl!("Show Layers"), "layer.showLayers", Some(json!({})));
    } else {
        run_menu_command(app, ui, tl!("Hide Layers"), "layer.hideLayers", Some(json!({})));
    }
    ui.separator();
    run_menu_command(app, ui, tl!("New Artboard…"), "layer.new.artboard", Some(json!({})));
    ui.separator();
    ui.menu_button(tl!("Filter Options"), |ui| {
        let mut show = app.ui.layers_panel_options.show_filters;
        if ui.checkbox(&mut show, tl!("Show")).changed() {
            app.ui.layers_panel_options.show_filters = show;
            crate::layers_panel_ui::persist_options(app);
            ui.close();
        }
    });
    // Animation Options control Photoshop's frame-unification buttons. PhotoCraft's Layers
    // panel does not expose those buttons; do not offer nonfunctional toggles.
    ui.add_enabled_ui(false, |ui| {
        ui.menu_button(tl!("Animation Options"), |_ui| {});
    });
    if ui.button(tl!("Panel Options…")).clicked() {
        let mut options = app.ui.layers_panel_options.clone();
        options.thumbnail_contents = crate::layers_panel_ui::thumbnail_contents(app);
        app.ui.layers_panel_dialog = Some(LayersPanelDialog::PanelOptions(options));
        ui.close();
    }
    ui.separator();
    // Preserve PhotoCraft's existing group disclosure action when expanding the flyout.
    let can_collapse = app.session.is_enabled("layer.setExpanded");
    if ui.add_enabled(can_collapse, egui::Button::new(tl!("Collapse All Groups"))).clicked() {
        if let Err(e) = app.run("layer.setExpanded", json!({"all": true, "expanded": false})) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
        ui.close();
    }
    ui.separator();
    // Photoshop's Clip Thumbnails to Layer Bounds: frame each layer's pixels, not the canvas (#4281).
    let mut clip = app.session.prefs().interface.clip_thumbnails_to_layer_bounds;
    if crate::widgets::checkbox(ui, &mut clip, tl!("Clip Thumbnails to Layer Bounds")).changed() {
        if let Err(e) = app.run("prefs.set", json!({"path": "interface.clipThumbnailsToLayerBounds", "value": clip})) {
            app.ui.status = e;
            app.ui.status_error = true;
        }
        ui.close();
    }
}

fn rects_id() -> egui::Id {
    egui::Id::unique("layer-row-rects")
}

/// Start a frame's record (the Layers panel calls it before drawing its rows).
/// Windows' default double-click time, Photoshop's (egui's own is 0.3 s).
const DOUBLE_CLICK_S: f64 = 0.5;

/// How far a press may slide before it comes up and still count as a click of a double-click (a
/// pen tapping on a tablet; egui's click allows 6 px), as the clip line's `SLIDE`.
pub(crate) const TAP_SLIDE: f32 = 12.0;

/// A press on `resp` that came up this frame without egui counting it as a click: where it went
/// down, where it came up and how far that is. egui reports a press that slid past its 6 pt click
/// distance as a drag (or, when the slide and the release come in one frame, as nothing at all);
/// a pen tap, or a quick click with a sensitive mouse, slides like that. The press is kept from its
/// own event: by the release egui has cleared its press origin (user report, seventh, caught by
/// the click log: the second click of a double-click on a Solid Color thumbnail was lost so).
pub(crate) fn unclicked_release(ctx: &egui::Context, resp: &egui::Response) -> Option<SlidPress> {
    let id = egui::Id::unique("pc-layer-row-press");
    let (pressed, released) = ctx.input(|i| {
        let at = |down: bool| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } if *pressed == down => Some(*pos),
                _ => None,
            })
        };
        (at(true), at(false))
    });
    // A press and its release in one frame are egui's click (or nothing to slide).
    if let Some(p) = pressed.filter(|_| released.is_none())
        && resp.interact_rect.contains(p)
    {
        ctx.data_mut(|d| d.insert_temp(id, (resp.id, p)));
    }
    // The row's own drag, or a release egui made nothing of (no click, no drag stopped): not a
    // click or drag of a widget on the row (its eye, a mask thumbnail, the fx badge).
    let nothing = released.is_some() && !ctx.input(|i| i.pointer.any_click()) && ctx.drag_stopped_id().is_none();
    if !resp.drag_stopped() && !nothing {
        return None;
    }
    let kept = ctx.data(|d| d.get_temp::<(egui::Id, egui::Pos2)>(id)).filter(|(w, _)| *w == resp.id)?;
    ctx.data_mut(|d| d.remove::<(egui::Id, egui::Pos2)>(id));
    if resp.clicked() {
        return None;
    }
    let up = released.or_else(|| resp.interact_pointer_pos())?;
    Some(SlidPress { from: kept.1, to: up, slide: kept.1.distance(up) })
}

/// [`unclicked_release`]'s press.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SlidPress {
    pub from: egui::Pos2,
    pub to: egui::Pos2,
    pub slide: f32,
}

impl SlidPress {
    /// Slid little enough to be a click by itself (a pen tap).
    pub(crate) fn tap(&self) -> bool {
        self.slide <= TAP_SLIDE
    }
}

/// When this frame and the one before it ran, in egui's time (s): the previous frame's start and
/// the end of its work, and this frame's start.
#[derive(Clone, Copy, Default)]
struct FrameClock {
    prev_start: f64,
    prev_end: f64,
    start: f64,
    end: f64,
}

fn clock_id() -> egui::Id {
    egui::Id::unique("pc-frame-clock")
}

/// A pass starts (the app's logic pass). `prev_frame_s` is how long the previous frame took as
/// eframe measured it (`IntegrationInfo::cpu_usage`): all its passes and its painting, which the
/// passes' own times leave out. egui may run a frame's UI twice (a discarded pass, laying out
/// again what the first changed); both passes have the frame's input time, and the second one
/// continues the frame's clock rather than starting a new frame (user report, fifth: the second
/// pass restarted it, so a slow first click looked as quick as that pass and the second click,
/// queued behind it, was timed from the next frame).
pub(crate) fn frame_began(ctx: &egui::Context, prev_frame_s: Option<f32>) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        let c = d.get_temp::<FrameClock>(clock_id()).unwrap_or_default();
        if c.start == now {
            return;
        }
        let whole = prev_frame_s.map(f64::from).filter(|s| s.is_finite() && *s > 0.0).map_or(c.end, |s| c.end.max(c.start + s));
        d.insert_temp(clock_id(), FrameClock { prev_start: c.start, prev_end: whole, start: now, end: now });
    });
}

/// The pass's own work took `ms` (wall clock), commands it ran included; a frame's passes add up.
pub(crate) fn frame_ended(ctx: &egui::Context, ms: f64) {
    if !ms.is_finite() || ms < 0.0 {
        return;
    }
    ctx.data_mut(|d| {
        let mut c = d.get_temp::<FrameClock>(clock_id()).unwrap_or_default();
        c.end += ms / 1000.0;
        d.insert_temp(clock_id(), c);
    });
}

/// When a click this frame handles was made: (the earliest it can have been, this frame's
/// start). A frame that starts right as the one before it finished was waiting on it: what it
/// handles came in while that frame worked, which can be long after the frame began (a click
/// that runs a heavy command on a big document). Counting from this frame's start then would
/// make a quick double-click look slow (user report: double-clicking a Solid Color thumbnail
/// still sometimes didn't open the Color Picker).
fn click_time(ctx: &egui::Context) -> (f64, f64) {
    let now = ctx.input(|i| i.time);
    let Some(c) = ctx.data(|d| d.get_temp::<FrameClock>(clock_id())).filter(|c| c.start == now) else { return (now, now) };
    let waited = c.start - c.prev_end < QUEUED_S && c.prev_end > c.prev_start;
    (if waited { c.prev_start.min(now) } else { now }, now)
}

/// How soon after a frame's work a frame may start for its input to count as queued meanwhile
/// (presenting the frame takes some of it).
const QUEUED_S: f64 = 0.1;

/// Whether this click on the row of layer `layer` completes a double-click: a second click on the
/// same `part` of that layer's row (its name, thumbnail, a mask…) within Windows' double-click
/// time. Counted by layer and part, not by where on the screen the clicks land: the first click
/// makes the layer active, which can change what the panels around the Layers panel show and move
/// the row before the second click comes (user report: a double-click on a Solid Color
/// thumbnail sometimes didn't open the Color Picker). A third click starts over. Reported again:
/// a pen tap that slides a few points is a click here (`tapped` includes a [`release_slide`] within [`TAP_SLIDE`]), and two
/// clicks that land in one slow frame (egui then reports one click) are a double-click too.
/// Both clicks hold the same modifier keys: a ⌘-click (which loads a mask as a selection) and a
/// plain click after it are two clicks (user report: they opened the mask's settings).
#[cfg(test)]
pub(crate) fn second_click(ctx: &egui::Context, tapped: bool, layer: u64, part: u8) -> bool {
    second_click_at(ctx, tapped, false, layer, part, None).is_some()
}

/// How far apart the two taps of a double-tap may land and still count as one part of the row:
/// a pen's two taps rarely land on the same point (Windows allows a few pixels for a mouse and
/// more for a pen).
const DOUBLE_TAP_NEAR: f32 = 8.0;

/// [`second_click`], with where this click landed: a second click within [`DOUBLE_TAP_NEAR`] of
/// the first counts even on another part of the row (user report, again: double-tapping a Solid
/// Color thumbnail with a pen sometimes did nothing; one tap on the thumbnail and one just past
/// its edge were a click on the thumbnail and one on the row). Returns the part the double-click
/// is on: the first click's.
///
/// `second_only`: a press that slid further than a tap before it came up (on its own row). As in
/// Windows, which counts a double-click when the second button goes down, it completes a
/// double-click begun by a click on the same part; it never begins one (user report, seventh: the
/// click log showed a second click on a Solid Color thumbnail lost as a slide). `part` and `pos`
/// are then where it went down.
pub(crate) fn second_click_at(ctx: &egui::Context, tapped: bool, second_only: bool, layer: u64, part: u8, pos: Option<egui::Pos2>) -> Option<u8> {
    if !tapped && !second_only {
        return None;
    }
    let id = egui::Id::unique("pc-layer-row-click");
    let (earliest, now) = click_time(ctx);
    let keys = ctx.input(|i| u8::from(i.modifiers.command) | u8::from(i.modifiers.shift) << 1 | u8::from(i.modifiers.alt) << 2);
    let part = part | keys << 5;
    let last: Option<(f64, u64, u8, Option<egui::Pos2>)> = ctx.data(|d| d.get_temp(id));
    let same_frame = ctx.input(|i| {
        i.pointer.button_clicked(egui::PointerButton::Primary)
            && i.events.iter().filter(|e| matches!(e, egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. })).count() >= 2
    });
    let near = |a: Option<egui::Pos2>| a.zip(pos).is_some_and(|(a, b)| a.distance(b) <= DOUBLE_TAP_NEAR);
    let paired = last.filter(|&(t, l, p, at)| l == layer && (p == part || (p >> 5 == part >> 5 && near(at))) && now >= t && earliest - t < DOUBLE_CLICK_S);
    let double = if same_frame && tapped { Some(part) } else { paired.map(|(_, _, p, _)| p) };
    log_click(ctx, layer, part, pos, (earliest, now), last, same_frame, double, !tapped);
    if !tapped && double.is_none() {
        return None;
    }
    ctx.data_mut(|d| {
        if double.is_some() {
            d.remove::<(f64, u64, u8, Option<egui::Pos2>)>(id);
        } else {
            d.insert_temp(id, (now, layer, part, pos));
        }
    });
    double.map(|p| p & 0x1f)
}

/// Every click on a Layers panel row, to the app's log: where it landed, its timing and why it
/// did or didn't complete a double-click with the click before (user report, sixth: a
/// double-click on a Solid Color thumbnail sometimes still doesn't open the Color Picker, and no
/// test reproduces it; the log catches the user's own misses).
#[allow(clippy::too_many_arguments)]
fn log_click(
    ctx: &egui::Context,
    layer: u64,
    part: u8,
    pos: Option<egui::Pos2>,
    (earliest, now): (f64, f64),
    last: Option<(f64, u64, u8, Option<egui::Pos2>)>,
    same_frame: bool,
    double: Option<u8>,
    slid: bool,
) {
    let at = pos.map_or_else(|| "?".to_string(), |p| format!("{:.1},{:.1}", p.x, p.y));
    let before = match last {
        None => "no click before".to_string(),
        Some((t, l, p, a)) => {
            let why = if l != layer {
                "another layer"
            } else if p >> 5 != part >> 5 {
                "other modifier keys"
            } else if p != part && !a.zip(pos).is_some_and(|(a, b)| a.distance(b) <= DOUBLE_TAP_NEAR) {
                "another part of the row"
            } else if now < t {
                "clock went back"
            } else if earliest - t >= DOUBLE_CLICK_S {
                "too slow"
            } else {
                "pairs"
            };
            let a = a.map_or_else(|| "?".to_string(), |p| format!("{:.1},{:.1}", p.x, p.y));
            format!("click before: layer {l} part {} at {a}, {:.3} s earlier (counted {:.3} s): {why}", p & 0x1f, now - t, earliest - t)
        }
    };
    let c = ctx.data(|d| d.get_temp::<FrameClock>(clock_id())).unwrap_or_default();
    let result = match double {
        Some(p) => format!("double-click on part {p}"),
        None => "single click".to_string(),
    };
    log::info!(
        "layers row {}: layer {layer} part {} keys {} at {at}; t {now:.3}; {before}; one frame {same_frame}; frame clock prev {:.3}-{:.3} now {:.3} → {result}",
        if slid { "slid press" } else { "click" },
        part & 0x1f,
        part >> 5,
        c.prev_start,
        c.prev_end,
        c.start,
    );
}

/// A press on a Layers panel row that came up without counting as a click (it slid too far, or
/// egui saw a drag): logged with [`log_click`]'s clicks, since a missed double-click may be one.
pub(crate) fn log_untapped_release(layer: u64, slid: Option<SlidPress>) {
    let slide = slid.map_or_else(|| "an unknown distance".to_string(), |s| format!("{:.1} pt", s.slide));
    log::info!("layers row release, not a click: layer {layer}, slid {slide} (a tap allows {TAP_SLIDE})");
}

pub fn begin(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(rects_id(), Vec::<RowRects>::new()));
}

pub fn record(ctx: &egui::Context, r: RowRects) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<RowRects>>(rects_id()).push(r));
}

/// The rows the Layers panel drew last frame.
pub fn recorded(ctx: &egui::Context) -> Vec<RowRects> {
    ctx.data(|d| d.get_temp::<Vec<RowRects>>(rects_id())).unwrap_or_default()
}

// ------------------------------------------------------------------ in-place rename (#314)

/// The Layers panel's in-place rename. One at a time, like Photoshop: Enter, Tab or a click
/// anywhere else commits it, Esc cancels it, and starting another rename commits this one.
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    pub layer: u64,
    /// The name when the rename started (unchanged text renames nothing).
    pub original: String,
    pub text: String,
    /// Focus was given to the field (only once: asking every frame kept it from ever losing focus).
    pub focused: bool,
    /// The pass its field was last drawn in.
    pub pass: u64,
}

impl Rename {
    /// The command that applies it, if it changes the name.
    pub fn commit_action(&self) -> Option<(String, Value)> {
        let name = self.text.trim();
        (!name.is_empty() && name != self.original).then(|| ("layer.setProps".to_string(), json!({"layer": self.layer, "name": name})))
    }
}

fn rename_id() -> egui::Id {
    egui::Id::unique("layer-rename")
}

/// The rename in progress, if any.
pub fn rename(ctx: &egui::Context) -> Option<Rename> {
    ctx.data(|d| d.get_temp::<Rename>(rename_id()))
}

/// The layer being renamed, if any.
pub fn renaming(ctx: &egui::Context) -> Option<u64> {
    rename(ctx).map(|r| r.layer)
}

/// Is a rename field on screen (drawn this pass or the last)? It owns the keyboard meanwhile.
pub fn rename_active(ctx: &egui::Context) -> bool {
    rename(ctx).is_some_and(|r| r.pass + 1 >= ctx.cumulative_pass_nr())
}

fn store(ctx: &egui::Context, r: Option<Rename>) {
    ctx.data_mut(|d| match r {
        Some(r) => {
            d.insert_temp(rename_id(), r);
        }
        None => {
            d.remove::<Rename>(rename_id());
        }
    });
}

/// Start renaming `layer` (now called `name`). A rename open on another layer is committed: its
/// command is returned for the caller to run.
pub fn start_rename(ctx: &egui::Context, layer: u64, name: &str) -> Option<(String, Value)> {
    let previous = rename(ctx);
    if previous.as_ref().is_some_and(|r| r.layer == layer) {
        return None;
    }
    store(ctx, Some(Rename { layer, original: name.to_string(), text: name.to_string(), focused: false, pass: ctx.cumulative_pass_nr() }));
    previous.and_then(|r| r.commit_action())
}

/// End the rename in progress: commit it (its command is returned) or cancel it.
pub fn end_rename(ctx: &egui::Context, commit: bool) -> Option<(String, Value)> {
    let r = rename(ctx)?;
    store(ctx, None);
    if commit { r.commit_action() } else { None }
}

/// Where Tab or ⇧Tab sends a rename: the layer it left and whether the next one is above.
fn next_rename_id() -> egui::Id {
    egui::Id::unique("layer-rename-next")
}

/// The rename that Tab (`up` false) or ⇧Tab (`up` true) just left on `layer`, for the Layers panel
/// to continue on the layer below or above, as Photoshop does. Taken once.
pub fn take_next_rename(ctx: &egui::Context) -> Option<(u64, bool)> {
    ctx.data_mut(|d| d.remove_temp::<(u64, bool)>(next_rename_id()))
}

/// Draw the rename field of `layer` in `rect` when it is the one being renamed, and handle its
/// keys and focus. Returns the rename command when it was committed this frame. Tab and ⇧Tab
/// commit too and ask for the next rename ([`take_next_rename`]).
pub fn rename_field(ui: &mut egui::Ui, layer: u64, rect: Rect) -> Option<(String, Value)> {
    let ctx = ui.ctx().clone();
    let mut r = rename(&ctx).filter(|r| r.layer == layer)?;
    let id = egui::Id::unique(("layer-rename-field", layer));
    let te = ui.put(rect, egui::TextEdit::singleline(&mut r.text).id(id).font(FontId::proportional(12.5))).accessible_name(tl!("Name"));
    r.pass = ctx.cumulative_pass_nr();
    if !r.focused {
        te.request_focus();
        // Photoshop selects the whole name, so typing replaces it.
        if let Some(mut state) = egui::TextEdit::load_state(&ctx, id) {
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(r.text.chars().count()));
            state.cursor.set_char_range(Some(all));
            state.store(&ctx, id);
        }
        r.focused = true;
        store(&ctx, Some(r));
        return None;
    }
    let (enter, tab, esc) = ctx.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Tab), i.key_pressed(egui::Key::Escape)));
    if tab {
        let up = ctx.input(|i| i.modifiers.shift);
        ctx.data_mut(|d| d.insert_temp(next_rename_id(), (layer, up)));
    }
    if esc {
        store(&ctx, None);
        None
    } else if enter || tab || te.lost_focus() || !te.has_focus() {
        store(&ctx, None);
        r.commit_action()
    } else {
        store(&ctx, Some(r));
        None
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod rename_tests;

#[cfg(test)]
mod edit_tests;

/// A row's line-art link: the set's colour and what the badge's tooltip says.
#[derive(Clone, Debug, PartialEq)]
pub struct LineLink {
    pub color: egui::Color32,
    pub tip: String,
}

/// Each layer in a line-art set (the line art and the Line Weight and Line Thinning layers made
/// from it) and the line art it belongs to, worked out once a frame.
fn line_sets(ctx: &egui::Context, doc: &Document) -> Arc<std::collections::HashMap<LayerId, LayerId>> {
    let key = egui::Id::unique("pc-line-art-sets");
    let pass = ctx.cumulative_pass_nr();
    let doc_key = (std::ptr::from_ref(doc) as usize, doc.layers.len());
    if let Some((p, k, sets)) = ctx.data(|d| d.get_temp::<(u64, (usize, usize), Arc<std::collections::HashMap<LayerId, LayerId>>)>(key))
        && p == pass
        && k == doc_key
    {
        return sets;
    }
    let mut sets = std::collections::HashMap::new();
    for (_, _, l) in doc.walk() {
        if let Some(src) = l.line_source().filter(|s| doc.layer(*s).is_some()) {
            sets.insert(l.id, src);
            sets.insert(src, src);
        }
    }
    let sets = Arc::new(sets);
    ctx.data_mut(|d| d.insert_temp(key, (pass, doc_key, sets.clone())));
    sets
}

/// A set's colour: one of a few that read on both themes, picked by the line art's id, so two
/// sets on one page are told apart.
fn set_color(source: LayerId) -> egui::Color32 {
    const COLORS: [egui::Color32; 6] = [
        egui::Color32::from_rgb(64, 160, 255),
        egui::Color32::from_rgb(236, 128, 40),
        egui::Color32::from_rgb(70, 186, 110),
        egui::Color32::from_rgb(200, 96, 220),
        egui::Color32::from_rgb(220, 70, 90),
        egui::Color32::from_rgb(40, 180, 190),
    ];
    let h = source.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 61;
    COLORS[(h as usize) % COLORS.len()]
}

/// `l`'s line-art link, when it is a line art layer something is made from or one of those layers.
pub fn line_link(ctx: &egui::Context, doc: &Document, l: &Layer) -> Option<LineLink> {
    let sets = line_sets(ctx, doc);
    let source = *sets.get(&l.id)?;
    let name = |id: LayerId| doc.layer(id).map_or_else(String::new, |l| l.name.clone());
    let tip = if source == l.id {
        let made: Vec<String> = sets.iter().filter(|(id, s)| **s == source && **id != source).map(|(id, _)| format!("“{}”", name(*id))).collect();
        let mut made = made;
        made.sort();
        format!("Line art for {}", made.join(", "))
    } else {
        let kind = if l.line_thin.is_some() { "Line Thinning" } else { "Line Weight" };
        format!("{kind} made from “{}”", name(source))
    };
    Some(LineLink { color: set_color(source), tip })
}
