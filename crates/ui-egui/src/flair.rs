//! Interaction effects (Preferences › Interface › Interaction Effects): small motions on the
//! interface's own controls. Hover colours that fade, buttons that sink while held, a ripple
//! from the click, a selection highlight that glides, an accent glow, icons that lift, menus and
//! dialogs that slide in, check boxes that pop and gentler tooltip fades.
//!
//! None of it touches the canvas or the document: the effects live in the widgets that call the
//! helpers here (user request: a layer's visibility must change at once, not fade).
//!
//! Everything is off unless the preference is on. With it off every helper returns the plain,
//! instant value, so the widgets draw exactly as before.

use egui::emath::TSTransform;
use egui::{Color32, Context, Id, Pos2, Rect, Response, Shape, Ui, Vec2, vec2};
use photocraft_engine::prefs;

/// How long a hover colour takes to fade, in seconds.
const HOVER_S: f32 = 0.11;
/// How long a held button takes to sink, and to spring back.
const PRESS_S: f32 = 0.14;
/// How long a click ripple spreads and fades.
const RIPPLE_S: f64 = 0.5;
/// How long a selection highlight takes to glide to its new place.
const SLIDE_S: f64 = 0.24;
/// How long an icon takes to lift under the pointer.
const LIFT_S: f32 = 0.16;
/// How long a menu or list takes to slide in.
const MENU_S: f32 = 0.17;
/// How long a dialog takes to settle in.
const DIALOG_S: f32 = 0.24;
/// How long a check box's pop and tick take.
const CHECK_S: f32 = 0.24;
/// egui's fade-in time for areas (tooltips, menus, windows) while Tooltip Fade is on.
const GENTLE_FADE_S: f32 = 0.18;

/// Which effects run this frame (all off when the preference is).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flair {
    pub smooth_hover: bool,
    pub press: bool,
    pub ripple: bool,
    pub slide: bool,
    pub glow: bool,
    pub icon_lift: bool,
    pub menu_motion: bool,
    pub check_pop: bool,
    pub tooltip_fade: bool,
}

fn key() -> Id {
    Id::unique("pc-flair")
}

/// Where [`sync`] keeps egui's own animation time while Tooltip Fade has raised it.
fn saved_fade_key() -> Id {
    Id::unique("pc-flair-saved-fade")
}

impl Flair {
    /// The effects for these Interface settings.
    pub fn from_prefs(i: &prefs::Interface) -> Self {
        if !i.interaction_effects {
            return Self::default();
        }
        Self {
            smooth_hover: i.effect_smooth_hover,
            press: i.effect_press_down,
            ripple: i.effect_click_ripple,
            slide: i.effect_sliding_selection,
            glow: i.effect_accent_glow,
            icon_lift: i.effect_icon_lift,
            menu_motion: i.effect_menu_motion,
            check_pop: i.effect_check_pop,
            tooltip_fade: i.effect_tooltip_fade,
        }
    }

    /// The effects in force (set by [`sync`]; none in a context that never had them set).
    pub fn get(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp::<Self>(key())).unwrap_or_default()
    }

    /// Any effect that changes how a button or icon button draws.
    pub fn any_button(self) -> bool {
        self.smooth_hover || self.press || self.ripple || self.icon_lift || self.glow
    }
}

/// Per-frame: publish the effects the preferences ask for. Tooltip Fade lengthens egui's own
/// area fade-in; turning it off puts back whatever was there before (the test harness sets 0).
pub fn sync(ctx: &Context, interface: &prefs::Interface) {
    let f = Flair::from_prefs(interface);
    if Flair::get(ctx) != f {
        ctx.data_mut(|d| d.insert_temp(key(), f));
    }
    let saved = ctx.data(|d| d.get_temp::<f32>(saved_fade_key()));
    let now = ctx.global_style().animation_time;
    match (f.tooltip_fade, saved) {
        (true, None) => {
            ctx.data_mut(|d| d.insert_temp(saved_fade_key(), now));
            ctx.global_style_mut(|s| s.animation_time = GENTLE_FADE_S);
        }
        (true, Some(_)) if now != GENTLE_FADE_S => ctx.global_style_mut(|s| s.animation_time = GENTLE_FADE_S),
        (false, Some(before)) => {
            ctx.data_mut(|d| d.remove::<f32>(saved_fade_key()));
            ctx.global_style_mut(|s| s.animation_time = before);
        }
        _ => {}
    }
}

/// An ease-out that overshoots a little and settles, for things that spring into place.
pub fn spring(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c = 0.9;
    let u = t - 1.0;
    1.0 + (c + 1.0) * u * u * u + c * u * u
}

/// How hovered a control is, 0 to 1: it fades with Smooth Hover, else it is 0 or 1.
pub fn hover(ctx: &Context, id: Id, hovered: bool) -> f32 {
    if Flair::get(ctx).smooth_hover {
        ctx.animate_bool_with_time(id.with("pc-fx-hover"), hovered, HOVER_S)
    } else {
        f32::from(u8::from(hovered))
    }
}

/// `a` turning into `b` as `t` goes from 0 to 1 (exactly `a` and `b` at the ends).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        a.lerp_to_gamma(b, t)
    }
}

/// How far a held control has sunk, 0 (up) to 1 (down), with a little spring on the way back.
/// Always 0 without Press Down.
pub fn press(ctx: &Context, id: Id, down: bool) -> f32 {
    if !Flair::get(ctx).press {
        return 0.0;
    }
    ctx.animate_bool_with_time_and_easing(id.with("pc-fx-press"), down, PRESS_S, spring)
}

/// `rect` sunk by `amount` (see [`press`]): `depth` of its size comes off, around its centre.
pub fn pressed_rect(rect: Rect, amount: f32, depth: f32) -> Rect {
    if amount == 0.0 || !amount.is_finite() {
        return rect;
    }
    let s = 1.0 - depth * amount;
    Rect::from_center_size(rect.center(), rect.size() * s)
}

#[derive(Clone, Copy)]
struct Ripple {
    /// Where the press was, from the control's top left.
    at: Vec2,
    start: f64,
}

/// Click Ripple: a circle of `color` spreading from where `resp` was pressed, inside `rect`.
pub fn ripple(ui: &Ui, resp: &Response, rect: Rect, color: Color32) {
    let id = resp.id.with("pc-fx-ripple");
    if !Flair::get(ui.ctx()).ripple {
        return;
    }
    let now = ui.input(|i| i.time);
    if resp.is_pointer_button_down_on()
        && ui.input(|i| i.pointer.any_pressed())
        && let Some(p) = ui.input(|i| i.pointer.interact_pos())
    {
        ui.data_mut(|d| d.insert_temp(id, Ripple { at: p - rect.min, start: now }));
    }
    let Some(r) = ui.data(|d| d.get_temp::<Ripple>(id)) else { return };
    let k = ((now - r.start) / RIPPLE_S) as f32;
    if !(0.0..1.0).contains(&k) {
        ui.data_mut(|d| d.remove::<Ripple>(id));
        return;
    }
    let reach = rect.size().length().max(1.0);
    let radius = reach * egui::emath::easing::cubic_out(k);
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.circle_filled(rect.min + r.at, radius, color.gamma_multiply(0.24 * (1.0 - k)));
    ui.ctx().request_repaint();
}

/// Accent Glow: a soft halo of `color` around `rect`, `amount` (0 to 1) strong. Paint it before
/// the control so the control sits on it.
pub fn glow(ui: &Ui, rect: Rect, radius: f32, color: Color32, amount: f32) {
    if amount <= 0.0 || !Flair::get(ui.ctx()).glow {
        return;
    }
    let shadow = egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: color.gamma_multiply(0.45 * amount) };
    ui.painter().add(shadow.as_shape(rect, radius));
    ui.painter().rect_stroke(rect, radius + 1.5, egui::Stroke::new(3.0, color.gamma_multiply(0.25 * amount)), egui::StrokeKind::Outside);
}

/// Accent Glow on a focused text field: an accent halo around `rect`.
pub fn focus_glow(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    if !Flair::get(ui.ctx()).glow {
        return;
    }
    ui.painter().rect_stroke(rect, radius + 1.5, egui::Stroke::new(3.0, color.gamma_multiply(0.28)), egui::StrokeKind::Outside);
}

/// Icon Lift: how far an icon has risen under the pointer, as (offset, scale).
pub fn icon_lift(ctx: &Context, id: Id, hovered: bool) -> (Vec2, f32) {
    if !Flair::get(ctx).icon_lift {
        return (Vec2::ZERO, 1.0);
    }
    let k = ctx.animate_bool_with_time_and_easing(id.with("pc-fx-lift"), hovered, LIFT_S, spring);
    (vec2(0.0, -k), 1.0 + 0.1 * k)
}

#[derive(Clone, Copy)]
struct Slide {
    from: Rect,
    to: Rect,
    start: f64,
}

impl Slide {
    fn at(&self, now: f64) -> (Rect, bool) {
        let k = ((now - self.start) / SLIDE_S).clamp(0.0, 1.0) as f32;
        let e = spring(k);
        let r = Rect::from_min_max(self.from.min.lerp(self.to.min, e), self.from.max.lerp(self.to.max, e));
        (r, k < 1.0)
    }
}

/// Sliding Selection: a highlight drawn once, under the items, that glides from the item that
/// was selected to the one that is. Begin it before the items, give it the selected item's rect,
/// and finish it after them.
pub struct Slider {
    id: Id,
    slot: egui::layers::ShapeIdx,
    /// The items' origin: the highlight moves relative to it, so scrolling the items doesn't
    /// make it trail behind.
    anchor: Pos2,
    target: Option<Rect>,
}

impl Slider {
    /// A slider for the items about to be drawn in `ui`, or `None` without Sliding Selection.
    pub fn begin(ui: &Ui, id: Id) -> Option<Self> {
        Flair::get(ui.ctx()).slide.then(|| Self { id, slot: ui.painter().add(Shape::Noop), anchor: ui.max_rect().min, target: None })
    }

    /// The selected item is at `rect`.
    pub fn target(&mut self, rect: Rect) {
        self.target = Some(rect);
    }

    /// Draw the highlight where it is on its way to the selected item; `shapes` draws it at a rect.
    pub fn finish(self, ui: &Ui, shapes: impl FnOnce(Rect) -> Vec<Shape>) {
        let Some(target) = self.target else {
            ui.data_mut(|d| d.remove::<Slide>(self.id));
            return;
        };
        let now = ui.input(|i| i.time);
        let rel = target.translate(-self.anchor.to_vec2());
        let stored = ui.data(|d| d.get_temp::<Slide>(self.id));
        let mut s = stored.unwrap_or(Slide { from: rel, to: rel, start: now - SLIDE_S });
        if stored.is_none() {
            ui.data_mut(|d| d.insert_temp(self.id, s));
        }
        if s.to != rel {
            let (here, moving) = s.at(now);
            // A small change (a resize, a rounding step) follows at once; a new item glides.
            s = if moving || (here.center() - rel.center()).length() > 2.0 || (here.size() - rel.size()).length() > 2.0 {
                Slide { from: here, to: rel, start: now }
            } else {
                Slide { from: rel, to: rel, start: now - SLIDE_S }
            };
            ui.data_mut(|d| d.insert_temp(self.id, s));
        }
        let (r, moving) = s.at(now);
        if moving {
            ui.ctx().request_repaint();
        }
        ui.painter().set(self.slot, Shape::Vec(shapes(r.translate(self.anchor.to_vec2()))));
    }
}

/// Menu & Dialog Motion: call inside a menu's, list's or dialog's contents. While it opens, its
/// layer slides and scales into place (a menu from just above, a dialog from just below).
pub fn popup_motion(ui: &Ui, dialog: bool) {
    let ctx = ui.ctx();
    let layer = ui.layer_id();
    let clear = || {
        if ctx.layer_transform_to_global(layer).is_some() {
            ctx.set_transform_layer(layer, TSTransform::IDENTITY);
        }
    };
    if !Flair::get(ctx).menu_motion {
        clear();
        return;
    }
    let Some(state) = egui::AreaState::load(ctx, layer.id) else { return };
    let Some(since) = state.last_became_visible_at else { return };
    let dur = if dialog { DIALOG_S } else { MENU_S };
    let age = (ctx.input(|i| i.time) - since) as f32;
    if !(0.0..dur).contains(&age) {
        clear();
        return;
    }
    let k = age / dur;
    let rect = state.rect();
    let (e, pivot, scale_from, dy) = if dialog {
        (spring(k), rect.center(), 0.96, 12.0)
    } else {
        (egui::emath::easing::cubic_out(k), rect.left_top(), 0.97, -6.0)
    };
    let s = egui::lerp(scale_from..=1.0, e);
    let pivot = pivot.to_vec2();
    let t = TSTransform::from_translation(pivot + vec2(0.0, dy * (1.0 - e))) * TSTransform::from_scaling(s) * TSTransform::from_translation(-pivot);
    ctx.set_transform_layer(layer, t);
    ctx.request_repaint();
}

/// Check Box Pop: (how much of the tick is drawn, the box's scale) for a check box `on`.
pub fn check(ctx: &Context, id: Id, on: bool) -> (f32, f32) {
    if !Flair::get(ctx).check_pop {
        return (1.0, 1.0);
    }
    let k = ctx.animate_bool_with_time(id.with("pc-fx-check"), on, CHECK_S);
    if on { (egui::emath::easing::cubic_out(k), 1.0 + 0.18 * (k * std::f32::consts::PI).sin()) } else { (1.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> prefs::Interface {
        prefs::Interface { interaction_effects: true, ..Default::default() }
    }

    #[test]
    fn effects_are_off_until_the_preference_turns_them_on() {
        assert_eq!(Flair::from_prefs(&prefs::Interface::default()), Flair::default());
        let all = Flair::from_prefs(&on());
        assert!(all.smooth_hover && all.press && all.ripple && all.slide && all.glow && all.icon_lift && all.menu_motion && all.check_pop && all.tooltip_fade);
        let some = Flair::from_prefs(&prefs::Interface { effect_click_ripple: false, effect_menu_motion: false, ..on() });
        assert!(!some.ripple && !some.menu_motion && some.smooth_hover);
    }

    #[test]
    fn with_effects_off_every_helper_is_instant() {
        let ctx = Context::default();
        sync(&ctx, &prefs::Interface::default());
        let id = Id::unique("x");
        assert_eq!(hover(&ctx, id, true), 1.0);
        assert_eq!(hover(&ctx, id, false), 0.0);
        assert_eq!(press(&ctx, id, true), 0.0);
        assert_eq!(icon_lift(&ctx, id, true), (Vec2::ZERO, 1.0));
        assert_eq!(check(&ctx, id, true), (1.0, 1.0));
    }

    #[test]
    fn tooltip_fade_restores_the_animation_time_it_replaced() {
        let ctx = Context::default();
        ctx.global_style_mut(|s| s.animation_time = 0.0);
        sync(&ctx, &on());
        assert_eq!(ctx.global_style().animation_time, GENTLE_FADE_S);
        sync(&ctx, &on());
        assert_eq!(ctx.global_style().animation_time, GENTLE_FADE_S);
        sync(&ctx, &prefs::Interface::default());
        assert_eq!(ctx.global_style().animation_time, 0.0, "the harness's setting comes back");
    }

    #[test]
    fn spring_starts_at_zero_ends_at_one_and_overshoots_a_little() {
        assert!(spring(0.0).abs() < 1e-6);
        assert!((spring(1.0) - 1.0).abs() < 1e-6);
        let peak = (0..=100).map(|i| spring(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!(peak > 1.0 && peak < 1.06, "{peak}");
    }

    #[test]
    fn pressed_rect_shrinks_around_the_centre() {
        let r = Rect::from_min_size(Pos2::new(10.0, 10.0), vec2(100.0, 20.0));
        assert_eq!(pressed_rect(r, 0.0, 0.04), r);
        let p = pressed_rect(r, 1.0, 0.04);
        assert!((p.width() - 96.0).abs() < 1e-3 && (p.center() - r.center()).length() < 1e-3);
        assert_eq!(pressed_rect(r, f32::NAN, 0.04), r);
    }

    /// One pass of `ctx` at `time` with the slider's selected item at `target`; the highlight's rect.
    fn slide_pass(ctx: &Context, time: f64, target: Rect) -> Option<Rect> {
        let mut drawn = None;
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
            if let Some(mut s) = Slider::begin(ui, Id::unique("t-slide")) {
                s.target(target);
                s.finish(ui, |r| {
                    drawn = Some(r);
                    vec![Shape::rect_filled(r, 0.0, Color32::RED)]
                });
            }
        });
        out.textures_delta.clear();
        drawn
    }

    #[test]
    fn the_selection_highlight_glides_to_a_new_item_and_settles_there() {
        let ctx = Context::default();
        let (a, b) = (Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(28.0, 28.0)), Rect::from_min_size(Pos2::new(0.0, 100.0), vec2(28.0, 28.0)));
        assert_eq!(slide_pass(&ctx, 0.0, a), None, "off until the preference turns it on");
        sync(&ctx, &on());
        assert_eq!(slide_pass(&ctx, 1.0, a), Some(a), "the first item shows in place");
        assert_eq!(slide_pass(&ctx, 2.0, b), Some(a), "the move starts where the highlight was");
        let mid = slide_pass(&ctx, 2.0 + SLIDE_S / 2.0, b).unwrap();
        assert!(mid.top() > a.top() && mid.top() < b.top() + 6.0, "{mid:?}");
        assert_eq!(slide_pass(&ctx, 2.0 + SLIDE_S + 0.01, b), Some(b));
    }

    #[test]
    fn mix_hits_both_ends_exactly() {
        let (a, b) = (Color32::RED, Color32::BLUE);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, -3.0), a);
    }
}
