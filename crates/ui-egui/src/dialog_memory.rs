//! Small dialog choices remembered across restarts (`Preferences::dialog_choices`): Select ›
//! Color Range's Selection Preview and Edit › Generative Fill's model (user report: neither came
//! back after a restart), and the settings and colours Color Range last selected with (user
//! report: it should remember them, as Photoshop's does). A hand-edited file can't break them: an
//! unknown value keeps the default.

use serde_json::{Map, Value, json};

use crate::PhotocraftApp;

const PREVIEW: &str = "colorRangePreview";
const MODEL: &str = "generativeFillModel";
const COLOR_RANGE: &str = "colorRange";
/// Generative prompts last used, newest first (Edit › Generative Fill and the Remove tool share
/// them; user request, 2026-11-25).
const PROMPTS: &str = "recentPrompts";
/// How many prompts the list keeps unless set otherwise.
pub const RECENT_PROMPTS: usize = 5;
/// How many it keeps, as set in Generative Fill's dialog (user request, 2026-12-03).
const RECENT_LIMIT: &str = "recentPromptsKept";
/// Most it can be set to keep.
pub const RECENT_PROMPTS_MAX: usize = 50;
/// Prompts starred as favourites, in the order they were starred (user request, 2026-11-28).
const FAVORITE_PROMPTS: &str = "favoritePrompts";
/// The prompt last used, favourite or not (Generative Fill's ↺ button, user request 2026-12-12).
const LAST_PROMPT: &str = "lastPrompt";
/// Most favourites kept.
const FAVORITES_MAX: usize = 50;
/// Longest prompt kept: what the fields take.
const PROMPT_MAX_CHARS: usize = crate::widgets::prompt_field::PROMPT_LIMIT;
/// The Home screen's Recent view: "grid" or "list" (user request, 2026-11-11: it was forgotten
/// at every launch).
const HOME_RECENT_VIEW: &str = "homeRecentView";
/// Shading's, Shading 2's and Lighting's saved presets: `{kind: [{name, params}, …]}`.
const ADJUST_PRESETS: &str = "adjustPresets";
/// Most presets kept per kind.
const ADJUST_PRESETS_MAX: usize = 100;
/// New Lighting's map sources as last made with: `{shapes, shadows, occlusion}`, each "local"
/// or "nanoBanana" (user request, 2026-12-10).
const NEW_LIGHTING: &str = "newLighting";
/// Make Flat Colors' settings as last made with: `{colors, reach, keepLayer, review}` (user report, 2026-12-11: the
/// reach was back at 50 every time).
const FLAT_COLORS: &str = "makeFlatColors";
/// Generative Fill's other settings as last used: `{object, onlyChanged}` (user report,
/// 2026-12-11: only the model came back).
const GENERATIVE: &str = "generativeFill";
/// Make Flat Colors' reach when none is saved, and its largest.
pub const FLAT_REACH: u64 = 50;
const FLAT_REACH_MAX: u64 = 1000;

/// Color Range's numeric settings that come back at the next opening.
const COLOR_RANGE_NUMBERS: &[&str] = &["fuzziness", "range", "toneFuzziness", "shadowsLevel", "highlightsLevel", "midtonesLow", "midtonesHigh"];
/// Its on/off settings.
const COLOR_RANGE_FLAGS: &[&str] = &["localized", "invert"];

/// The models Generative Fill's dialog offers here (Nano Banana is online only).
pub fn generative_models() -> &'static [&'static str] {
    if cfg!(target_arch = "wasm32") { &["lama", "mangaLama", "osor"] } else { &["lama", "mangaLama", "osor", "nanoBanana", "nanoBanana3"] }
}

/// Generative Fill's model as last used (the diffusion model OSOR replaced is OSOR), else LaMa.
pub fn generative_model(app: &PhotocraftApp) -> &'static str {
    let saved = app.session.prefs().dialog_choices.get(MODEL).and_then(Value::as_str).map(|m| if m == "diffusion" { "osor" } else { m }).map(str::to_string);
    generative_models().iter().copied().find(|m| saved.as_deref() == Some(*m)).unwrap_or("lama")
}

/// New Lighting's sources as last made with (`key`: shapes, shadows or occlusion): Nano Banana or
/// this computer, else this computer.
pub fn new_lighting_source(app: &PhotocraftApp, key: &str) -> photocraft_doc::lighting::MapSource {
    use photocraft_doc::lighting::MapSource;
    match app.session.prefs().dialog_choices.get(NEW_LIGHTING).and_then(|v| v.get(key)).and_then(Value::as_str) {
        Some("nanoBanana") => MapSource::NanoBanana,
        _ => MapSource::Local,
    }
}

/// After New Lighting's Make Lighting: remember its sources (`params`'s shapes, shadows and
/// occlusion).
pub fn used_new_lighting(app: &mut PhotocraftApp, params: &Value) {
    let mut keep = Map::new();
    for key in ["shapes", "shadows", "occlusion"] {
        let v = if params.get(key).and_then(Value::as_str) == Some("nanoBanana") { "nanoBanana" } else { "local" };
        keep.insert(key.into(), json!(v));
    }
    if app.session.prefs().dialog_choices.get(NEW_LIGHTING) != Some(&Value::Object(keep.clone())) {
        set(app, NEW_LIGHTING, Value::Object(keep));
    }
}

/// Make Flat Colors' colours ("distinct" or "natural"), reach (px) and whether it keeps the one
/// layer too, as last made with, else distinct, [`FLAT_REACH`] and no.
pub fn flat_colors(app: &PhotocraftApp) -> (&'static str, u64, bool, bool) {
    let saved = app.session.prefs().dialog_choices.get(FLAT_COLORS);
    let colors = if saved.and_then(|v| v.get("colors")).and_then(Value::as_str) == Some("natural") { "natural" } else { "distinct" };
    let reach = saved
        .and_then(|v| v.get("reach"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or(FLAT_REACH, |v| (v.round() as u64).min(FLAT_REACH_MAX));
    let keep_layer = saved.and_then(|v| v.get("keepLayer")).and_then(Value::as_bool).unwrap_or(false);
    let review = saved.and_then(|v| v.get("review")).and_then(Value::as_bool).unwrap_or(false);
    (colors, reach, keep_layer, review)
}

/// After Make Flat Colors ran with `params`: remember its colours and reach.
pub fn used_flat_colors(app: &mut PhotocraftApp, params: &Value) {
    let colors = if params.get("colors").and_then(Value::as_str) == Some("natural") { "natural" } else { "distinct" };
    let reach =
        params.get("reach").and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0).map_or(FLAT_REACH, |v| (v.round() as u64).min(FLAT_REACH_MAX));
    let keep_layer = params.get("keepLayer").and_then(Value::as_bool).unwrap_or(false);
    let review = params.get("review").and_then(Value::as_bool).unwrap_or(false);
    let keep = json!({"colors": colors, "reach": reach, "keepLayer": keep_layer, "review": review});
    if app.session.prefs().dialog_choices.get(FLAT_COLORS) != Some(&keep) {
        set(app, FLAT_COLORS, keep);
    }
}

/// Generative Fill's "New object on its own layer" and "Keep unchanged parts sharp" (auto,
/// always or never) as last used, else off and auto.
pub fn generative_settings(app: &PhotocraftApp) -> (bool, &'static str) {
    let saved = app.session.prefs().dialog_choices.get(GENERATIVE);
    let object = saved.and_then(|v| v.get("object")).and_then(Value::as_bool).unwrap_or(false);
    let only = match saved.and_then(|v| v.get("onlyChanged")).and_then(Value::as_str) {
        Some("always") => "always",
        Some("never") => "never",
        _ => "auto",
    };
    (object, only)
}

/// After Generative Fill ran with `params`: remember its model and settings.
pub fn used_generative_fill(app: &mut PhotocraftApp, params: &Value) {
    if let Some(model) = params.get("model").and_then(Value::as_str)
        && generative_models().contains(&model)
        && generative_model(app) != model
    {
        set(app, MODEL, json!(model));
    }
    let object = params.get("object").and_then(Value::as_bool).unwrap_or(false);
    let only = params.get("onlyChanged").and_then(Value::as_str).unwrap_or("auto");
    let keep = json!({"object": object, "onlyChanged": only});
    if app.session.prefs().dialog_choices.get(GENERATIVE) != Some(&keep) {
        set(app, GENERATIVE, keep);
    }
}

/// How many recent prompts are kept: as set (0 keeps none), else [`RECENT_PROMPTS`].
pub fn recent_limit(app: &PhotocraftApp) -> usize {
    let saved = app.session.prefs().dialog_choices.get(RECENT_LIMIT).and_then(Value::as_u64);
    saved.map_or(RECENT_PROMPTS, |n| usize::try_from(n).unwrap_or(RECENT_PROMPTS_MAX).min(RECENT_PROMPTS_MAX))
}

/// Keep `n` recent prompts from now on (at most [`RECENT_PROMPTS_MAX`]); a lower number drops the
/// oldest ones at once. Favourites are never dropped.
pub fn set_recent_limit(app: &mut PhotocraftApp, n: usize) {
    let n = n.min(RECENT_PROMPTS_MAX);
    if recent_limit(app) == n {
        return;
    }
    set(app, RECENT_LIMIT, json!(n));
    let kept = recent_prompts(app);
    set(app, PROMPTS, json!(kept));
}

fn limit_request_id() -> egui::Id {
    egui::Id::unique("recent-prompts-limit-request")
}

/// Ask for [`set_recent_limit`] from a dialog, which has no access to the preferences; the app
/// applies it at its next frame ([`apply_recent_limit_request`]).
pub fn request_recent_limit(ctx: &egui::Context, n: usize) {
    ctx.data_mut(|d| d.insert_temp(limit_request_id(), n));
}

/// Apply what [`request_recent_limit`] asked for, if anything.
pub fn apply_recent_limit_request(app: &mut PhotocraftApp, ctx: &egui::Context) {
    if let Some(n) = ctx.data_mut(|d| d.remove_temp::<usize>(limit_request_id())) {
        set_recent_limit(app, n);
    }
}

/// The prompts last used (Generative Fill, the Remove tool) that aren't favourites, newest first,
/// at most [`recent_limit`]: a favourite is listed on its own and takes none of their places
/// (user request, 2026-12-01). Whatever else a settings file holds there is left out.
pub fn recent_prompts(app: &PhotocraftApp) -> Vec<String> {
    let limit = recent_limit(app);
    let favorites = favorite_prompts(app);
    let saved = app.session.prefs().dialog_choices.get(PROMPTS).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for p in saved.iter().filter_map(Value::as_str).map(clean_prompt) {
        if !p.is_empty() && !out.contains(&p) && !favorites.contains(&p) && out.len() < limit {
            out.push(p);
        }
    }
    out
}

/// The prompt last used (a favourite too), if one is kept.
pub fn last_prompt(app: &PhotocraftApp) -> Option<String> {
    if recent_limit(app) == 0 {
        return None;
    }
    let saved = app.session.prefs().dialog_choices.get(LAST_PROMPT).and_then(Value::as_str).map(clean_prompt).filter(|p| !p.is_empty());
    saved.or_else(|| recent_prompts(app).into_iter().next())
}

/// The prompts starred as favourites, in the order they were starred.
pub fn favorite_prompts(app: &PhotocraftApp) -> Vec<String> {
    let saved = app.session.prefs().dialog_choices.get(FAVORITE_PROMPTS).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for p in saved.iter().filter_map(Value::as_str).map(clean_prompt) {
        if !p.is_empty() && !out.contains(&p) && out.len() < FAVORITES_MAX {
            out.push(p);
        }
    }
    out
}

/// What a prompt field's ▾ lists: the recent prompts, then the favourites under them (user
/// request, 2026-12-01).
pub fn prompt_list(app: &PhotocraftApp) -> Vec<crate::widgets::prompt_field::ListedPrompt> {
    use crate::widgets::prompt_field::ListedPrompt;
    let recent = recent_prompts(app).into_iter().map(|text| ListedPrompt { text, favorite: false });
    recent.chain(favorite_prompts(app).into_iter().map(|text| ListedPrompt { text, favorite: true })).collect()
}

/// Star or unstar `prompt` (its star in a prompt field's ▾ was clicked).
pub fn toggle_favorite_prompt(app: &mut PhotocraftApp, prompt: &str) {
    let p = clean_prompt(prompt);
    if p.is_empty() {
        return;
    }
    let mut list = favorite_prompts(app);
    if list.contains(&p) {
        list.retain(|q| *q != p);
        set(app, FAVORITE_PROMPTS, json!(list));
        // Back among the recent ones, newest, rather than gone from the list.
        let mut recent = recent_prompts(app);
        recent.insert(0, p);
        recent.truncate(recent_limit(app));
        set(app, PROMPTS, json!(recent));
    } else if list.len() < FAVORITES_MAX {
        list.push(p);
        set(app, FAVORITE_PROMPTS, json!(list));
    }
}

/// A prompt as the list keeps it: trimmed, on one line, at most [`PROMPT_MAX_CHARS`].
fn clean_prompt(p: &str) -> String {
    let one_line: String = p.chars().map(|c| if c.is_control() { ' ' } else { c }).take(PROMPT_MAX_CHARS).collect();
    one_line.trim().to_string()
}

/// After a generative run with `prompt`: put it first in the recent list (moved up if it was
/// there already). An empty prompt (the model's own guess) is not kept, nor a favourite, which
/// is listed already.
pub fn remember_prompt(app: &mut PhotocraftApp, prompt: &str) {
    let p = clean_prompt(prompt);
    if p.is_empty() {
        return;
    }
    // Kept as the last prompt too, a favourite as well, unless no prompts are to be kept.
    if recent_limit(app) > 0 && last_prompt(app).as_deref() != Some(p.as_str()) {
        set(app, LAST_PROMPT, json!(p));
    }
    if favorite_prompts(app).contains(&p) {
        return;
    }
    let mut list = recent_prompts(app);
    if list.first() == Some(&p) {
        return;
    }
    list.retain(|q| *q != p);
    list.insert(0, p);
    list.truncate(recent_limit(app));
    set(app, PROMPTS, json!(list));
}

fn set(app: &mut PhotocraftApp, key: &str, v: Value) {
    let mut m = app.session.prefs().dialog_choices.as_object().cloned().unwrap_or_else(Map::new);
    m.insert(key.into(), v);
    app.session.prefs.edit(|p| p.dialog_choices = Value::Object(m));
}

/// After Color Range's OK: remember its settings (`fields`, the dialog's) and the colours it
/// sampled, as the CIE Lab box an action records (`labRange`): eyedropper points are positions
/// in this document, which mean nothing in the next one. Localized clusters need positions, so
/// they fall back to the foreground colour next time.
pub fn used_color_range(app: &mut PhotocraftApp, fields: &Map<String, Value>, params: &Value) {
    let mut keep = sanitized_color_range(fields);
    keep.remove("labRange");
    let sampled = params.get("select").and_then(Value::as_str) == Some("sampledColors");
    let localized = params.get("localized").and_then(Value::as_bool) == Some(true);
    if sampled && !localized {
        let recorded = photocraft_engine::selection_cmds::recorded_color_range(&app.session, params.clone());
        if let Some(range) = recorded.get("labRange").filter(|r| lab_range(r)) {
            keep.insert("labRange".into(), range.clone());
        }
    }
    let keep = Value::Object(keep);
    if app.session.prefs().dialog_choices.get(COLOR_RANGE) != Some(&keep) {
        set(app, COLOR_RANGE, keep);
    }
}

/// The Color Range settings remembered by [`used_color_range`], checked: only known keys with
/// values of the right kind come back.
pub fn color_range(app: &PhotocraftApp) -> Map<String, Value> {
    app.session.prefs().dialog_choices.get(COLOR_RANGE).and_then(Value::as_object).map(sanitized_color_range).unwrap_or_default()
}

fn sanitized_color_range(f: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(select) = f.get("select").and_then(Value::as_str).filter(|s| crate::color_range_ui::SELECTS.iter().any(|(id, _)| id == s)) {
        out.insert("select".into(), json!(select));
    }
    for key in COLOR_RANGE_NUMBERS {
        if let Some(v) = f.get(*key).and_then(Value::as_f64).filter(|v| v.is_finite() && (-1000.0..=1000.0).contains(v)) {
            out.insert((*key).into(), json!(v));
        }
    }
    for key in COLOR_RANGE_FLAGS {
        if let Some(v) = f.get(*key).and_then(Value::as_bool) {
            out.insert((*key).into(), json!(v));
        }
    }
    if let Some(view) = f.get("__view").and_then(Value::as_str).filter(|v| matches!(*v, "selection" | "image")) {
        out.insert("__view".into(), json!(view));
    }
    if let Some(range) = f.get("labRange").filter(|r| lab_range(r)) {
        out.insert("labRange".into(), range.clone());
    }
    out
}

/// `{"min": [L, a, b], "max": [L, a, b]}` of finite numbers.
fn lab_range(v: &Value) -> bool {
    let corner = |k: &str| v.get(k).and_then(Value::as_array).is_some_and(|a| a.len() == 3 && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)));
    corner("min") && corner("max")
}

/// Remember Color Range's Selection Preview when it changes. Cheap: one string compare a frame.
pub fn persist(app: &mut PhotocraftApp) {
    let now = app.ui.color_range.selection_preview.clone();
    let saved = app.session.prefs().dialog_choices.get(PREVIEW).and_then(Value::as_str).unwrap_or("none").to_string();
    if now != saved {
        set(app, PREVIEW, json!(now));
    }
}

/// Restore Color Range's Selection Preview at launch.
pub fn restore(app: &mut PhotocraftApp) {
    let saved = app.session.prefs().dialog_choices.get(PREVIEW).and_then(Value::as_str).map(str::to_string);
    if let Some(mode) = saved.filter(|m| crate::color_range_ui::is_preview(m)) {
        app.ui.color_range.selection_preview = mode;
    }
}

/// The saved presets of adjustment `kind` (name, params), in the order saved. Entries without a
/// name or a params object are skipped.
pub fn adjust_presets(app: &PhotocraftApp, kind: &str) -> Vec<(String, Value)> {
    app.session
        .prefs()
        .dialog_choices
        .get(ADJUST_PRESETS)
        .and_then(|m| m.get(kind))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    Some((e.get("name")?.as_str().filter(|n| !n.trim().is_empty())?.to_string(), e.get("params").filter(|p| p.is_object())?.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn set_adjust_presets(app: &mut PhotocraftApp, kind: &str, list: Vec<(String, Value)>) {
    let mut all = app.session.prefs().dialog_choices.get(ADJUST_PRESETS).and_then(Value::as_object).cloned().unwrap_or_default();
    all.insert(kind.into(), Value::Array(list.into_iter().map(|(name, params)| json!({"name": name, "params": params})).collect()));
    set(app, ADJUST_PRESETS, Value::Object(all));
}

/// Saves `params` as preset `name` of `kind` (replacing one of that name, else added last).
pub fn save_adjust_preset(app: &mut PhotocraftApp, kind: &str, name: &str, params: Value) {
    let name = name.trim();
    if name.is_empty() || !params.is_object() {
        return;
    }
    let mut list = adjust_presets(app, kind);
    if let Some(entry) = list.iter_mut().find(|(n, _)| n == name) {
        entry.1 = params;
    } else if list.len() < ADJUST_PRESETS_MAX {
        list.push((name.to_string(), params));
    } else {
        return;
    }
    set_adjust_presets(app, kind, list);
}

/// Deletes preset `name` of `kind`.
pub fn delete_adjust_preset(app: &mut PhotocraftApp, kind: &str, name: &str) {
    let mut list = adjust_presets(app, kind);
    let before = list.len();
    list.retain(|(n, _)| n != name);
    if list.len() != before {
        set_adjust_presets(app, kind, list);
    }
}

/// Whether the Home screen lists recent files as a grid of cards (the default) rather than a list.
pub fn home_recent_grid(app: &PhotocraftApp) -> bool {
    app.session.prefs().dialog_choices.get(HOME_RECENT_VIEW).and_then(Value::as_str) != Some("list")
}

/// Remembers the Home screen's Recent view across launches.
pub fn set_home_recent_grid(app: &mut PhotocraftApp, grid: bool) {
    if home_recent_grid(app) != grid {
        set(app, HOME_RECENT_VIEW, json!(if grid { "grid" } else { "list" }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> PhotocraftApp {
        PhotocraftApp::new(photocraft_engine::Session::new(), Default::default())
    }

    /// User report: Color Range's Selection Preview and Generative Fill's model were forgotten at
    /// a restart. Both come back from the preferences; junk keeps the defaults.
    #[test]
    fn dialog_choices_survive_a_restart() {
        let mut a = app();
        assert_eq!(generative_model(&a), "lama");
        a.ui.color_range.selection_preview = "blackMatte".into();
        persist(&mut a);
        used_generative_fill(&mut a, &json!({"model": "lama", "prompt": ""}));
        let saved = a.session.prefs().clone();
        let mut b = app();
        b.session.prefs.edit(|p| *p = saved);
        restore(&mut b);
        assert_eq!(b.ui.color_range.selection_preview, "blackMatte");
        assert_eq!(generative_model(&b), "lama");
        let mut c = app();
        c.session.prefs.edit(|p| p.dialog_choices = json!({"colorRangePreview": "lava", "generativeFillModel": 3}));
        restore(&mut c);
        assert_eq!(c.ui.color_range.selection_preview, "none");
        assert_eq!(generative_model(&c), "lama");
        used_generative_fill(&mut c, &json!({"model": "nope"}));
        assert_eq!(generative_model(&c), "lama");
        // Generative Fill's other settings (user report, 2026-12-11).
        assert_eq!(generative_settings(&c), (false, "auto"));
        used_generative_fill(&mut c, &json!({"model": "nanoBanana3", "object": true, "onlyChanged": "always"}));
        assert_eq!((generative_model(&c), generative_settings(&c)), ("nanoBanana3", (true, "always")));
        // Make Flat Colors' reach and colours (user report, 2026-12-11).
        assert_eq!(flat_colors(&c), ("distinct", FLAT_REACH, false, false));
        used_flat_colors(&mut c, &json!({"colors": "natural", "reach": 12, "prompt": "", "keepLayer": true, "review": true}));
        let saved = c.session.prefs().clone();
        let mut d = app();
        d.session.prefs.edit(|p| *p = saved);
        assert_eq!(flat_colors(&d), ("natural", 12, true, true));
        used_flat_colors(&mut d, &json!({"colors": "distinct", "reach": 0}));
        assert_eq!(flat_colors(&d), ("distinct", 0, false, false));
        // The diffusion model was replaced by OSOR (2026-12-08): a saved choice of it is OSOR.
        c.session.prefs.edit(|p| p.dialog_choices = json!({"generativeFillModel": "diffusion"}));
        assert_eq!(generative_model(&c), "osor");
    }

    /// The prompts last used come back newest first, five at most, each once; empty ones aren't
    /// kept, and a settings file's junk is left out (user request, 2026-11-25).
    #[test]
    fn favourite_prompts_sit_under_the_five_recent_ones() {
        let mut a = PhotocraftApp::new(photocraft_engine::Session::new(), Default::default());
        for p in ["a cat", "grass", "sea"] {
            remember_prompt(&mut a, p);
        }
        toggle_favorite_prompt(&mut a, "a cat");
        let listed = |a: &PhotocraftApp| prompt_list(a).into_iter().map(|p| (p.text, p.favorite)).collect::<Vec<_>>();
        assert_eq!(listed(&a), [("sea".into(), false), ("grass".into(), false), ("a cat".into(), true)]);
        // User request (2026-12-01): a favourite takes none of the five recent places.
        for p in ["1", "2", "3", "4", "5"] {
            remember_prompt(&mut a, p);
        }
        let all = listed(&a);
        assert_eq!(all.len(), 6, "{all:?}");
        assert_eq!(all[..5].iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["5", "4", "3", "2", "1"]);
        assert_eq!(all[5], ("a cat".into(), true), "the favourite at the bottom");
        // Using a favourite again leaves the five as they are.
        remember_prompt(&mut a, "a cat");
        assert_eq!(listed(&a), all);
        // Unstarred, it comes back as the newest recent prompt.
        toggle_favorite_prompt(&mut a, "a cat");
        assert!(favorite_prompts(&a).is_empty());
        assert_eq!(recent_prompts(&a), ["a cat", "5", "4", "3", "2"]);
    }

    /// User request (2026-12-01): a long prompt isn't cut at 500 characters.
    #[test]
    fn the_number_of_recent_prompts_kept_can_be_set() {
        let mut a = app();
        assert_eq!(recent_limit(&a), RECENT_PROMPTS);
        set_recent_limit(&mut a, 8);
        for i in 0..10 {
            remember_prompt(&mut a, &format!("p{i}"));
        }
        assert_eq!(recent_prompts(&a), ["p9", "p8", "p7", "p6", "p5", "p4", "p3", "p2"]);
        // Fewer drops the oldest at once; a favourite stays whatever the number.
        toggle_favorite_prompt(&mut a, "p2");
        set_recent_limit(&mut a, 2);
        assert_eq!(recent_prompts(&a), ["p9", "p8"]);
        assert_eq!(favorite_prompts(&a), ["p2"]);
        set_recent_limit(&mut a, 5);
        assert_eq!(recent_prompts(&a), ["p9", "p8"]);
        // None kept at 0; out-of-range settings are capped.
        set_recent_limit(&mut a, 0);
        remember_prompt(&mut a, "new");
        assert!(recent_prompts(&a).is_empty());
        set_recent_limit(&mut a, 10_000);
        assert_eq!(recent_limit(&a), RECENT_PROMPTS_MAX);
        a.session.prefs.edit(|p| p.dialog_choices = json!({"recentPromptsKept": "lots"}));
        assert_eq!(recent_limit(&a), RECENT_PROMPTS);
        // It survives a restart (it lives in the preferences) and comes from the dialog.
        let ctx = egui::Context::default();
        request_recent_limit(&ctx, 3);
        apply_recent_limit_request(&mut a, &ctx);
        assert_eq!(recent_limit(&a), 3);
        apply_recent_limit_request(&mut a, &ctx);
        assert_eq!(recent_limit(&a), 3);
    }

    #[test]
    fn long_prompts_are_kept_whole() {
        let mut a = app();
        let long = "a detailed description of a fox-tail aperture logo, ".repeat(30);
        assert!(long.trim().chars().count() > 1500);
        remember_prompt(&mut a, &long);
        assert_eq!(recent_prompts(&a)[0], long.trim());
    }

    #[test]
    fn recent_prompts_keep_the_last_five_newest_first() {
        let mut a = app();
        assert!(recent_prompts(&a).is_empty());
        for p in [
            "a cat", "  ", "a dog", "sky
blue", "a cat", "grass", "sea", "rocks", "trees",
        ] {
            remember_prompt(&mut a, p);
        }
        assert_eq!(recent_prompts(&a), ["trees", "rocks", "sea", "grass", "a cat"]);
        // A run through the app keeps its prompt too.
        let _ = a.run("edit.generativeFill", json!({"prompt": "a red door", "model": "lama"}));
        remember_prompt(
            &mut a, "sky
blue",
        );
        assert_eq!(recent_prompts(&a)[0], "sky blue");
        let mut b = app();
        b.session.prefs.edit(|p| p.dialog_choices = json!({"recentPrompts": [3, "", "x", "x", "y", null, "z", "w", "v", "u"]}));
        assert_eq!(recent_prompts(&b), ["x", "y", "z", "w", "v"]);
        b.session.prefs.edit(|p| p.dialog_choices = json!({"recentPrompts": "nope"}));
        assert!(recent_prompts(&b).is_empty());
    }

    /// The last prompt is kept apart from the recent list, so a favourite counts too (user
    /// request, 2026-12-12: a button enters the last used prompt).
    #[test]
    fn the_last_prompt_is_the_newest_used_favourite_or_not() {
        let mut a = app();
        assert_eq!(last_prompt(&a), None);
        remember_prompt(&mut a, "a red door");
        assert_eq!(last_prompt(&a).as_deref(), Some("a red door"));
        toggle_favorite_prompt(&mut a, "a stone wall");
        remember_prompt(&mut a, "a stone wall");
        assert_eq!(last_prompt(&a).as_deref(), Some("a stone wall"), "a favourite is the last prompt too");
        set_recent_limit(&mut a, 0);
        assert_eq!(last_prompt(&a), None, "none kept");
    }
}
