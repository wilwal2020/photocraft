//! A generative prompt field (user request, 2026-11-25): it grows with its text instead of
//! scrolling the start out of sight, and the ▾ beside it lists the prompts last used
//! (`dialog_memory::recent_prompts`) to pick one again. Edit › Generative Fill's dialog and the
//! Remove tool's options bar share it. A star beside each makes it a favourite (user request,
//! 2026-11-28): favourites never drop out of the list. They sit under the five recent prompts and
//! take none of their places (user request, 2026-12-01).

use egui::{Response, Sense, Ui, vec2};

use super::text_field::TEXT_FIELD_H;

/// How the field makes room for a long prompt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grow {
    /// One line that widens with the text, up to `max` points (an options bar has no rows to
    /// spare); past that it scrolls as before.
    Wide { max: f32 },
    /// Wraps at the given width and gains rows as the text does (a dialog).
    Tall,
}

/// Most characters a prompt takes: what the models are sent
/// (`photocraft_engine::GENERATIVE_PROMPT_MAX_CHARS`).
pub const PROMPT_LIMIT: usize = photocraft_engine::GENERATIVE_PROMPT_MAX_CHARS;
/// A recent prompt's row in the list is cut after this many characters (the full text is its
/// tooltip).
const ROW_CHARS: usize = 70;

/// The width a one-line field needs for `text` (padding and a little room for the caret).
fn wide_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::FontId::proportional(12.5);
    let w = ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE).size().x);
    w + 20.0
}

/// `width` grown to fit `text` as `grow` says (for [`Grow::Wide`]; `Tall` keeps `width`).
pub fn grown_width(ui: &Ui, text: &str, width: f32, grow: Grow) -> f32 {
    match grow {
        Grow::Wide { max } => wide_width(ui, text).clamp(width, max.max(width)),
        Grow::Tall => width,
    }
}

/// One prompt in the ▾ list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedPrompt {
    pub text: String,
    pub favorite: bool,
}

fn toggles_id() -> egui::Id {
    egui::Id::unique("prompt-field-favorite-toggles")
}

/// The prompts whose star was clicked since the last call, in order: the app saves them
/// (`dialog_memory::toggle_favorite_prompt`), as the field has no access to the preferences.
pub fn take_favorite_toggles(ctx: &egui::Context) -> Vec<String> {
    ctx.data_mut(|d| d.remove_temp::<Vec<String>>(toggles_id())).unwrap_or_default()
}

/// A five-pointed star in `rect`: filled for a favourite, an outline otherwise.
fn star(ui: &Ui, rect: egui::Rect, filled: bool, hovered: bool) {
    let c = rect.center();
    let side = rect.width().min(rect.height());
    let (outer, inner) = (side * 0.42, side * 0.18);
    let pts: Vec<egui::Pos2> = (0..10)
        .map(|k| {
            let r = if k % 2 == 0 { outer } else { inner };
            let a = std::f32::consts::PI * (k as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    let t = crate::theme::Tokens::get(ui.ctx());
    let colour = if filled {
        t.accent
    } else if hovered {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let fill = if filled { colour } else { egui::Color32::TRANSPARENT };
    let mut shape = egui::epaint::PathShape::closed_line(pts, egui::Stroke::new(1.0, colour));
    shape.fill = fill;
    ui.painter().add(egui::Shape::Path(shape));
}

/// A prompt field `width` points wide (at least), growing as `grow` says, with `prompts` (the
/// recent ones newest first, then the favourites) under its ▾. Picking one replaces the text and
/// marks the response changed; its star toggles it as a favourite (see
/// [`take_favorite_toggles`]). Control characters (a pasted line break) become spaces: a prompt
/// is one line.
pub fn prompt_field(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str, width: f32, grow: Grow, prompts: &mut [ListedPrompt]) -> Response {
    prompt_field_with_last(ui, id, text, hint, width, grow, prompts, None)
}

/// An arrow turning back, for "use the last prompt".
fn back_arrow(ui: &Ui, rect: egui::Rect, visuals: &egui::style::WidgetVisuals) {
    let c = rect.center();
    let r = 5.0;
    let colour = visuals.fg_stroke.color;
    // Most of a circle, open at the top left, the arrowhead at its start.
    let (from, to) = (-0.75 * std::f32::consts::PI, 0.8 * std::f32::consts::PI);
    let pts: Vec<egui::Pos2> = (0..=20)
        .map(|k| {
            let a = from + (to - from) * k as f32 / 20.0;
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    ui.painter().add(egui::Shape::line(pts, egui::Stroke::new(1.4, colour)));
    let tip = c + vec2(from.cos(), from.sin()) * r;
    ui.painter().add(egui::Shape::convex_polygon(vec![tip + vec2(-3.2, -0.6), tip + vec2(1.6, -2.6), tip + vec2(0.6, 2.4)], colour, egui::Stroke::NONE));
}

/// [`prompt_field`] with a ↺ button at its left that enters `last`, the prompt last used (user
/// request, 2026-12-12); greyed out without one.
#[allow(clippy::too_many_arguments)]
pub fn prompt_field_with_last(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
    grow: Grow,
    prompts: &mut [ListedPrompt],
    last: Option<Option<&str>>,
) -> Response {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let mut use_last = None;
        if let Some(last) = last {
            let enabled = ui.is_enabled() && last.is_some();
            let (rect, button) = ui.allocate_exact_size(vec2(20.0, TEXT_FIELD_H), if enabled { Sense::click() } else { Sense::hover() });
            let visuals = if enabled { *ui.style().interact(&button) } else { ui.style().visuals.widgets.noninteractive };
            if enabled && button.hovered() {
                ui.painter().rect_filled(rect.shrink(1.0), 3.0, visuals.bg_fill);
            }
            back_arrow(ui, rect, &visuals);
            let label = tl!("Use the last prompt");
            let button = match last {
                Some(p) => button.on_hover_text(format!("{label}: {p}")),
                None => button.on_hover_text(tl!("No prompt used yet")),
            };
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
            if enabled && button.clicked() {
                use_last = last.map(str::to_string);
            }
        }
        let mut field = match grow {
            Grow::Wide { .. } => super::text_field_ex(ui, id, text, hint, grown_width(ui, text, width, grow), false, Some(PROMPT_LIMIT)),
            Grow::Tall => {
                // Where the field was last frame (it grows with its text): a pen's press there
                // focuses it first, so its drag selects (see `focus_on_press`).
                let last = id.with("last-rect");
                if let Some(rect) = ui.ctx().data(|d| d.get_temp::<egui::Rect>(last)) {
                    super::text_field::focus_on_press(ui, id, rect);
                }
                let out = egui::TextEdit::multiline(text)
                    .id(id)
                    .hint_text(hint.to_owned())
                    .desired_width(width)
                    .desired_rows(1)
                    .char_limit(PROMPT_LIMIT)
                    // Enter is the dialog's OK, not a new line.
                    .return_key(None)
                    .show(ui);
                super::text_field::pen_drag_select(ui, id, &out);
                crate::input::single_line_drag::multi_line(ui.ctx(), id);
                let r = out.response.response;
                if text.chars().any(char::is_control) {
                    *text = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                }
                ui.ctx().data_mut(|d| d.insert_temp(last, r.rect));
                r
            }
        };
        let (rect, arrow) = ui.allocate_exact_size(vec2(16.0, TEXT_FIELD_H), Sense::click());
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&arrow));
        super::chevron_icon(ui, rect, ui.style().interact(&arrow), open);
        let arrow = arrow.on_hover_text(tl!("Recent prompts"));
        arrow.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tl!("Recent prompts")));
        // A star's click keeps the list open; choosing a prompt closes it.
        let picked = super::press_menu::show_with_close_behavior(&arrow, egui::PopupCloseBehavior::CloseOnClickOutside, |ui, menu| {
            ui.set_min_width(180.0);
            if prompts.is_empty() {
                ui.add_enabled(false, egui::Label::new(tl!("No recent prompts")));
                return None;
            }
            let mut picked = None;
            // A line between the recent prompts and the favourites under them.
            let first_favorite = prompts.iter().position(|p| p.favorite).filter(|i| *i > 0);
            for (i, p) in prompts.iter_mut().enumerate() {
                if Some(i) == first_favorite {
                    ui.separator();
                }
                let row: String =
                    if p.text.chars().count() > ROW_CHARS { p.text.chars().take(ROW_CHARS).chain(std::iter::once('…')).collect() } else { p.text.clone() };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let (rect, toggle) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                    star(ui, rect, p.favorite, toggle.hovered());
                    let label = if p.favorite { tl!("Remove from favourites") } else { tl!("Add to favourites") };
                    let toggle = toggle.on_hover_text(label);
                    toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, p.favorite, label));
                    if toggle.clicked() {
                        p.favorite = !p.favorite;
                        let text = p.text.clone();
                        ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<String>>(toggles_id()).push(text));
                    }
                    if menu.item(ui, row) {
                        picked = Some(p.text.clone());
                    }
                });
            }
            picked
        })
        .flatten();
        if let Some(p) = picked.or(use_last) {
            *text = p;
            field.mark_changed();
        }
        field
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_prompt_widens_the_one_line_field_up_to_its_max() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let g = Grow::Wide { max: 400.0 };
            assert_eq!(grown_width(ui, "", 180.0, g), 180.0);
            let mid = grown_width(ui, &"word ".repeat(9), 180.0, g);
            assert!(mid > 180.0 && mid < 400.0, "{mid}");
            assert_eq!(grown_width(ui, &"word ".repeat(80), 180.0, g), 400.0);
            assert_eq!(grown_width(ui, &"word ".repeat(80), 180.0, Grow::Tall), 180.0);
        });
        out.textures_delta.clear();
    }

    /// ▾ lists the recent prompts; choosing one fills the field (user request, 2026-11-25).
    #[test]
    fn choosing_a_recent_prompt_fills_the_field() {
        use egui_kittest::kittest::Queryable;
        for grow in [Grow::Wide { max: 400.0 }, Grow::Tall] {
            let mut recent: Vec<ListedPrompt> = ["a red door", "a stone wall"].map(|t| ListedPrompt { text: t.into(), favorite: false }).to_vec();
            let mut h = egui_kittest::Harness::builder().with_size(vec2(600.0, 300.0)).build_ui_state(
                move |ui, s: &mut (String, bool)| {
                    let r = prompt_field(ui, egui::Id::unique("prompt-field-test"), &mut s.0, "", 180.0, grow, &mut recent).accessible_name("Prompt");
                    s.1 |= r.changed();
                },
                (String::new(), false),
            );
            h.run();
            h.get_by_label("Recent prompts").click();
            h.run();
            h.get_by_label("a stone wall").click();
            h.run();
            assert_eq!(h.state().0, "a stone wall", "{grow:?}");
            assert!(h.state().1, "the field reports the change");
        }
    }

    /// The star beside a prompt makes it a favourite without picking it, and reports the toggle
    /// for the app to save (user request, 2026-11-28).
    #[test]
    fn the_star_toggles_a_favourite_and_keeps_the_list_open() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder().with_size(vec2(600.0, 300.0)).build_ui_state(
            |ui, s: &mut (String, Vec<ListedPrompt>, Vec<String>)| {
                prompt_field(ui, egui::Id::unique("prompt-field-star-test"), &mut s.0, "", 180.0, Grow::Wide { max: 400.0 }, &mut s.1)
                    .accessible_name("Prompt");
                s.2.extend(take_favorite_toggles(ui.ctx()));
            },
            (String::new(), vec![ListedPrompt { text: "a red door".into(), favorite: false }], Vec::new()),
        );
        h.run();
        h.get_by_label("Recent prompts").click();
        h.run();
        h.get_by_label("Add to favourites").click();
        h.run();
        assert!(h.state().1[0].favorite);
        assert_eq!(h.state().2, ["a red door"]);
        assert_eq!(h.state().0, "", "the star doesn't pick the prompt");
        h.get_by_label("Remove from favourites").click();
        h.run();
        assert!(!h.state().1[0].favorite, "the list stayed open, and a second click unstars it");
        assert_eq!(h.state().2, ["a red door", "a red door"]);
    }

    /// Make `h` see a pen: on Windows a pen reports as touch, which changes how egui's TextEdit
    /// treats a drag (`has_touch_screen`).
    fn pen_seen<S>(h: &mut egui_kittest::Harness<'_, S>, at: egui::Pos2) {
        for phase in [egui::TouchPhase::Start, egui::TouchPhase::End] {
            h.event(egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: at, force: Some(0.5) });
            h.step();
        }
    }

    /// A drag across the text selects it, also when the field wasn't focused before the press
    /// (user report, 2026-11-28: in Generative Fill it only worked once the field had been clicked).
    #[test]
    fn a_drag_selects_text_in_an_unfocused_field() {
        for grow in [Grow::Wide { max: 400.0 }, Grow::Tall] {
            let id = egui::Id::unique(("prompt-drag-test", format!("{grow:?}")));
            let mut h = egui_kittest::Harness::builder().with_size(vec2(600.0, 200.0)).build_ui_state(
                move |ui, s: &mut (String, Option<egui::Rect>)| {
                    let r = prompt_field(ui, id, &mut s.0, "", 300.0, grow, &mut []).accessible_name("Prompt");
                    s.1 = Some(r.rect);
                },
                ("a red door by the sea".to_string(), None),
            );
            h.run();
            let rect = h.state().1.unwrap();
            pen_seen(&mut h, egui::pos2(550.0, 180.0));
            assert!(h.ctx.input(|i| i.has_touch_screen()));
            let (from, to) = (egui::pos2(rect.left() + 6.0, rect.top() + 9.0), egui::pos2(rect.left() + 90.0, rect.top() + 9.0));
            h.event(egui::Event::PointerMoved(from));
            h.step();
            h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.step();
            for k in 1..=6 {
                h.event(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 6.0)));
                h.step();
            }
            h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run();
            let range = egui::TextEdit::load_state(&h.ctx, id).and_then(|st| st.cursor.char_range()).expect("a cursor");
            assert!(range.primary.index != range.secondary.index, "{grow:?}: a selection, not just a caret ({range:?})");
        }
    }

    /// A drag along the bottom row of a wrapped prompt selects on that row (user report,
    /// 2026-12-12: the selection went up to the row above).
    #[test]
    fn a_drag_on_the_bottom_row_selects_that_row() {
        for pen in [false, true] {
            let id = egui::Id::unique(("prompt-bottom-row", pen));
            let text = "a red door by the sea with waves and a little boat under a bright sky full of gulls and clouds, at dusk".to_string();
            let mut h = egui_kittest::Harness::builder().with_size(vec2(600.0, 300.0)).build_ui_state(
                move |ui, s: &mut (String, Option<egui::Rect>)| {
                    let r = prompt_field(ui, id, &mut s.0, "", 220.0, Grow::Tall, &mut []).accessible_name("Prompt");
                    s.1 = Some(r.rect);
                },
                (text.clone(), None),
            );
            h.run();
            let rect = h.state().1.unwrap();
            if pen {
                pen_seen(&mut h, egui::pos2(550.0, 280.0));
            }
            let y = rect.bottom() - 9.0;
            let (from, to) = (egui::pos2(rect.left() + 8.0, y), egui::pos2(rect.left() + 120.0, y));
            h.event(egui::Event::PointerMoved(from));
            h.step();
            h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            h.step();
            for k in 1..=8 {
                h.event(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
                h.step();
            }
            h.event(egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            h.run();
            let range = egui::TextEdit::load_state(&h.ctx, id).and_then(|st| st.cursor.char_range()).expect("a cursor");
            let (a, b) = (range.primary.index.0.min(range.secondary.index.0), range.primary.index.0.max(range.secondary.index.0));
            eprintln!("pen {pen} rect {rect:?} range {a}..{b} of {}", text.chars().count());
            assert!(b > a, "pen {pen}: a selection");
            assert!(a > 50, "pen {pen}: on the bottom row, not up a row ({a}..{b}, field {rect:?})");
        }
    }

    /// The same in Edit › Generative Fill's dialog (user report, 2026-12-12: on a prompt of two
    /// rows the selection went up to the first row: `single_line_drag` took the field, no taller
    /// than two widget heights, for a single-line one and held the pointer on its first row).
    #[test]
    fn a_drag_on_the_bottom_row_selects_that_row_in_the_generative_fill_dialog() {
        use crate::PhotocraftApp;
        use egui::{Event, Modifiers, PointerButton};
        use egui_kittest::{Harness, kittest::Queryable};
        let two = "a red door by the sea with waves and a little boat under a bright sky";
        let three =
            "a red door by the sea with waves and a little boat under a bright sky full of gulls and clouds, at dusk, with a lighthouse far away on the cliffs";
        for (text, rows) in [(two, 2usize), (three, 3)] {
            for pen in [false, true] {
                let mut s = photocraft_engine::Session::new();
                s.execute("file.new", serde_json::json!({"width": 100, "height": 60})).unwrap();
                s.execute("select.rect", serde_json::json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64).build_eframe(move |cc| {
                    PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
                    PhotocraftApp::new(s, crate::Services::default())
                });
                h.run_steps(4);
                let ctx = h.ctx.clone();
                crate::menus::invoke(h.state_mut(), &ctx, "edit.generativeFill", serde_json::json!({})).unwrap();
                h.run_steps(6);
                h.get_by_role_and_label(egui::Role::MultilineTextInput, "Prompt").click();
                h.run_steps(2);
                h.event(Event::Text(text.into()));
                h.run_steps(4);
                let rect = h.get_by_role_and_label(egui::Role::MultilineTextInput, "Prompt").rect();
                let id = h.ctx.memory(|m| m.focused()).expect("the field has focus");
                let galley_rows = rect.height() / 16.0;
                assert!((galley_rows.round() as i32 - rows as i32).abs() <= 1, "{rows} rows: {rect:?}");
                if pen {
                    pen_seen(&mut h, egui::pos2(1400.0, 880.0));
                }
                for unfocused in [false, true] {
                    if unfocused {
                        h.ctx.memory_mut(|m| m.surrender_focus(id));
                        h.run_steps(2);
                    }
                    let y = rect.bottom() - 7.0;
                    let (from, to) = (egui::pos2(rect.left() + 8.0, y), egui::pos2(rect.left() + 120.0, y));
                    h.event(Event::PointerMoved(from));
                    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
                    h.step();
                    for k in 1..=8 {
                        h.event(Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
                        h.step();
                    }
                    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
                    h.run_steps(3);
                    let range = egui::TextEdit::load_state(&h.ctx, id).and_then(|st| st.cursor.char_range()).expect("a cursor");
                    let (a, b) = (range.primary.index.0.min(range.secondary.index.0), range.primary.index.0.max(range.secondary.index.0));
                    // The last row starts past this many characters.
                    let last_row = text.chars().count() * (rows - 1) / rows - 12;
                    assert!(b > a && a >= last_row, "{rows} rows, pen {pen}, unfocused {unfocused}: a selection on the bottom row ({a}..{b}, field {rect:?})");
                }
            }
        }
    }

    /// The ↺ left of Generative Fill's prompt enters the prompt last used (user request,
    /// 2026-12-12).
    #[test]
    fn the_last_prompt_button_enters_the_last_prompt() {
        use crate::PhotocraftApp;
        use egui_kittest::{Harness, kittest::Queryable};
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", serde_json::json!({"width": 100, "height": 60})).unwrap();
        s.execute("select.rect", serde_json::json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64).build_eframe(move |cc| {
            PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            PhotocraftApp::new(s, crate::Services::default())
        });
        h.run_steps(4);
        crate::dialog_memory::remember_prompt(h.state_mut(), "a red door");
        crate::dialog_memory::remember_prompt(h.state_mut(), "a stone wall");
        let ctx = h.ctx.clone();
        crate::menus::invoke(h.state_mut(), &ctx, "edit.generativeFill", serde_json::json!({})).unwrap();
        h.run_steps(6);
        let button = h.get_by_role_and_label(egui::Role::Button, "Use the last prompt").rect();
        let field = h.get_by_role_and_label(egui::Role::MultilineTextInput, "Prompt").rect();
        assert!(button.right() <= field.left() && (button.center().y - field.top() - 12.0).abs() < 3.0, "at the field's left: {button:?} {field:?}");
        h.get_by_role_and_label(egui::Role::Button, "Use the last prompt").click();
        h.run_steps(3);
        let prompt = h.state().ui.dialogs.last().and_then(|d| d.fields.get("prompt")).cloned();
        assert_eq!(prompt, Some(serde_json::json!("a stone wall")));
    }

    /// The same in Edit › Generative Fill's dialog.
    /// Prompts to remember sits on the OK / Cancel row, at its left end (user request,
    /// 2026-12-04), and still saves what is typed there.
    #[test]
    fn prompts_to_remember_sits_on_the_button_row() {
        use crate::PhotocraftApp;
        use egui_kittest::{Harness, kittest::Queryable};
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", serde_json::json!({"width": 100, "height": 60})).unwrap();
        s.execute("select.rect", serde_json::json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        // PHOTOCRAFT_GENFILL_IMAGES set: also saves a picture of the dialog there, to look at.
        let shots = std::env::var_os("PHOTOCRAFT_GENFILL_IMAGES").map(std::path::PathBuf::from);
        let builder = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64);
        let builder = if shots.is_some() { builder.wgpu() } else { builder };
        let mut h = builder.build_eframe(move |cc| {
            PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            PhotocraftApp::new(s, crate::Services::default())
        });
        h.run_steps(4);
        let ctx = h.ctx.clone();
        crate::menus::invoke(h.state_mut(), &ctx, "edit.generativeFill", serde_json::json!({})).unwrap();
        h.run_steps(6);
        if let Some(dir) = &shots {
            std::fs::create_dir_all(dir).unwrap();
            h.render().unwrap().save(dir.join("generative-fill-dialog.png")).unwrap();
        }
        let label = h.get_by_role_and_label(egui::Role::Label, "Prompts to remember").rect();
        let number = h.get_by_role_and_label(egui::Role::SpinButton, "Prompts to remember").rect();
        let ok = h.get_by_role_and_label(egui::Role::Button, "OK").rect();
        let cancel = h.get_by_role_and_label(egui::Role::Button, "Cancel").rect();
        // The "Model" label (its dropdown shares the name and sits right of it).
        let model = h.query_all_by_label("Model").map(|n| n.rect()).min_by(|a, b| a.left().total_cmp(&b.left())).unwrap();
        assert!((label.center().y - ok.center().y).abs() < 2.0, "on the buttons' line: {label:?} vs {ok:?}");
        assert!((number.center().y - ok.center().y).abs() < 2.0, "the number too: {number:?} vs {ok:?}");
        assert!(label.right() <= number.left() && number.right() < ok.left().min(cancel.left()), "left of the buttons");
        assert!((label.left() - model.left()).abs() < 2.0, "lined up with the labels above: {label:?} vs {model:?}");
        assert_eq!(h.query_all_by_role_and_label(egui::Role::Label, "Prompts to remember").count(), 1, "shown once, not in the form too");
        // Typing a number there saves it.
        let field = h.get_by_role_and_label(egui::Role::SpinButton, "Prompts to remember");
        field.click();
        h.run_steps(2);
        h.event(egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.event(egui::Event::Text("9".into()));
        h.event(egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
        h.run_steps(4);
        assert_eq!(crate::dialog_memory::recent_limit(h.state()), 9);
    }

    #[test]
    fn make_flat_colors_opens_a_dialog_that_asks_for_the_colours() {
        use crate::PhotocraftApp;
        use egui_kittest::{Harness, kittest::Queryable};
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", serde_json::json!({"width": 100, "height": 60})).unwrap();
        let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64).build_eframe(move |cc| {
            PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            PhotocraftApp::new(s, crate::Services::default())
        });
        h.run_steps(4);
        let ctx = h.ctx.clone();
        crate::menus::invoke(h.state_mut(), &ctx, "layer.makeFlatColors", serde_json::json!({})).unwrap();
        h.run_steps(6);
        let fields = &h.state().ui.dialogs.last().expect("the dialog opened").fields;
        assert_eq!((fields.get("colors"), fields.get("prompt")), (Some(&serde_json::json!("distinct")), Some(&serde_json::json!(""))));
        assert!(h.query_all_by_label("Notes (optional)").next().is_some());
        h.get_by_label_contains("sent to Google");
        if let Ok(path) = std::env::var("PHOTOCRAFT_DIALOG_SHOT") {
            h.render().unwrap().save(path).unwrap();
        }
    }

    #[test]
    fn a_drag_selects_the_prompt_in_the_generative_fill_dialog() {
        use crate::PhotocraftApp;
        use egui::{Event, Modifiers, PointerButton};
        use egui_kittest::{Harness, kittest::Queryable};
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", serde_json::json!({"width": 100, "height": 60})).unwrap();
        s.execute("select.rect", serde_json::json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mut h = Harness::builder().with_size(vec2(1440.0, 900.0)).with_step_dt(1.0 / 60.0).with_max_steps(64).build_eframe(move |cc| {
            PhotocraftApp::setup_context(&cc.egui_ctx, Default::default());
            PhotocraftApp::new(s, crate::Services::default())
        });
        h.run_steps(4);
        let ctx = h.ctx.clone();
        crate::menus::invoke(h.state_mut(), &ctx, "edit.generativeFill", serde_json::json!({})).unwrap();
        h.run_steps(6);
        assert!(!h.state().ui.dialogs.is_empty(), "the dialog opened");
        let field = || h.get_by_role_and_label(egui::Role::MultilineTextInput, "Prompt");
        let rect = field().rect();
        // Type a prompt, then click elsewhere so the field loses focus.
        field().click();
        h.run_steps(2);
        h.event(Event::Text("a red door by the sea".into()));
        h.run_steps(2);
        let field_id = h.ctx.memory(|m| m.focused()).expect("the field has focus");
        let away = rect.left_top() + vec2(-40.0, 0.0);
        h.event(Event::PointerMoved(away));
        h.step();
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos: away, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.step();
        }
        h.run_steps(3);
        if h.ctx.memory(|m| m.focused()) == Some(field_id) {
            h.ctx.memory_mut(|m| m.surrender_focus(field_id));
            h.run_steps(2);
        }
        assert_ne!(h.ctx.memory(|m| m.focused()), Some(field_id), "the field lost focus");
        pen_seen(&mut h, egui::pos2(1400.0, 880.0));
        let (from, to) = (egui::pos2(rect.left() + 6.0, rect.top() + 9.0), egui::pos2(rect.left() + 90.0, rect.top() + 9.0));
        // A pen comes down where it lands: the move and the press arrive in the same frame.
        h.event(Event::PointerMoved(from));
        h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.step();
        for k in 1..=6 {
            h.event(Event::PointerMoved(from + (to - from) * (k as f32 / 6.0)));
            h.step();
        }
        h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(3);
        let focused = h.ctx.memory(|m| m.focused());
        let state = focused.and_then(|id| egui::TextEdit::load_state(&h.ctx, id));
        let range = state.and_then(|st| st.cursor.char_range());
        assert!(range.is_some_and(|r| r.primary.index != r.secondary.index), "a selection after the drag: {range:?}, focus {focused:?}");
    }
}
