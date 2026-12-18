//! Filter › Other › Bleed (`filter.other.bleed`): carries the colour of the artwork's edge out
//! into the transparency around it, for print sheets that are cut along that edge (user request,
//! 2026-12-13; the algorithm is `photocraft_algo`'s `bleed`, from the user's own Bleed Maker).
//!
//! The amount is in millimetres, as bleed is given in print; the document's resolution turns it
//! into pixels. A smart filter re-renders from its params alone, so the resolution is kept in them
//! ([`keep_resolution`]). Registration marks on a CMYK print sheet get no bleed, as in Bleed Maker.

use photocraft_algo::FilterParams;
use photocraft_color::ColorMode;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// The command id.
pub const ID: &str = "filter.other.bleed";

const AMOUNT: f32 = 0.6;
const LEAST: f32 = 0.1;
const MOST: f32 = 10.0;
const RESOLUTION: &str = "resolution";
/// The resolution of settings that don't say: print's.
const PRINT_DPI: f32 = 300.0;
/// The widest bleed in pixels, whatever the resolution says.
const MOST_PIXELS: f32 = 1000.0;

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::BadParams { cmd: ID.into(), msg: msg.into() }
}

/// Algorithm parameters (lenient: out-of-range values are clamped, unreadable ones fall back to
/// the defaults). [`run`] validates strictly before it gets here.
pub(crate) fn params(p: &Value) -> FilterParams {
    let num = |key: &str| p.get(key).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite());
    let amount = num("amount").unwrap_or(AMOUNT).clamp(LEAST, MOST);
    let dpi = num(RESOLUTION).filter(|dpi| *dpi > 0.0).unwrap_or(PRINT_DPI);
    FilterParams::Bleed { width: (amount / 25.4 * dpi).clamp(0.0, MOST_PIXELS), dpi }
}

/// Notes the document's resolution in `params`, unless they have one.
pub(crate) fn keep_resolution(s: &Session, params: &mut Value) {
    if let (Some(d), Some(map)) = (s.active(), params.as_object_mut()) {
        map.entry(RESOLUTION).or_insert_with(|| json!(d.doc.resolution_dpi));
    }
}

/// Menu state: a layer (or smart object) that can be see-through, in a document whose layers hold
/// their own colours, with pixels and transparency that may change.
fn enabled(s: &Session) -> std::result::Result<(), String> {
    if crate::channel_cmds::edits_channel(s) {
        return Err("Bleed works on layer pixels, not on a channel or mask".into());
    }
    crate::filters::has_filterable_layer(s)?;
    let d = s.active().ok_or("no document open")?;
    if !matches!(d.doc.mode, ColorMode::Rgb | ColorMode::Cmyk | ColorMode::Grayscale | ColorMode::Lab) {
        return Err(format!("Bleed needs an RGB, CMYK, Lab or Grayscale document (this one is {:?})", d.doc.mode));
    }
    let l = crate::active_layer_of(s)?;
    if d.doc.is_background(l.id) {
        return Err("Bleed needs artwork with transparency around it (the Background has none)".into());
    }
    let locks = d.doc.effective_locks(l.id);
    if locks.pixels || locks.all {
        return Err(format!("the layer \"{}\" is locked", l.name));
    }
    if locks.transparency {
        return Err(format!("the transparency of layer \"{}\" is locked", l.name));
    }
    Ok(())
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    if !p.is_object() {
        return Err(bad("params must be a JSON object"));
    }
    if let Some(amount) = p.get("amount")
        && !amount.as_f64().is_some_and(|v| (f64::from(LEAST) - 1e-6..=f64::from(MOST)).contains(&v))
    {
        return Err(bad(format!("`amount` must be a number in {LEAST}..{MOST} (mm)")));
    }
    crate::filters::run_filter(s, ID, p)
}

/// The command spec.
pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Bleed…",
        menu: &["Filter", "Other"],
        shortcut: None,
        params: r#"{"amount":0.1..10=0.6} (mm, at the document's resolution)"#,
        enabled,
        run,
        journal: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_geom::Rect;

    const SIDE: i32 = 100;

    /// A 100 px document at `dpi` with a red 40 px square in the middle of a see-through layer.
    fn session(mode: &str, dpi: f32) -> Session {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": SIDE, "height": SIDE, "mode": mode, "resolution": dpi})).unwrap();
        s.execute("layer.new.layer", json!({})).unwrap();
        s.edit("square", |doc, active| {
            doc.resolution_dpi = dpi;
            let surf = doc.layer_mut(active.unwrap()).unwrap().surface_mut().unwrap();
            surf.fill_rect(Rect::new(30, 30, 70, 70), &photocraft_raster::from_rgba(&surf.format(), [0.8, 0.1, 0.1, 1.0]));
            Ok(())
        })
        .unwrap();
        s
    }

    /// The layer's pixels along the middle row.
    fn row(s: &Session) -> Vec<[f32; 4]> {
        let d = s.active().unwrap();
        let l = d.doc.layer(d.active_layer.unwrap()).unwrap();
        (0..SIDE).map(|x| l.surface().unwrap().rgba(x, 50)).collect()
    }

    /// How many pixels left of the square are painted, counting parts.
    fn width(s: &Session) -> f32 {
        row(s)[..30].iter().map(|p| p[3]).sum()
    }

    #[test]
    fn the_amount_is_millimetres_at_the_documents_resolution() {
        for mode in ["rgb", "cmyk", "gray", "lab"] {
            for (dpi, amount) in [(300.0, 0.6), (300.0, 1.5), (150.0, 1.0)] {
                let mut s = session(mode, dpi);
                let before = row(&s);
                let steps = s.active().unwrap().history.past_len();
                s.execute(ID, json!({"amount": amount})).unwrap_or_else(|e| panic!("{mode}: {e}"));
                let want = amount as f32 / 25.4 * dpi;
                assert!((width(&s) - want).abs() < 0.01, "{mode} {dpi} {amount}: {} for {want}", width(&s));
                let after = row(&s);
                assert!(after[29].iter().zip(before[30]).all(|(a, b)| (a - b).abs() < 1e-3), "{mode}: {:?}", after[29]);
                assert_eq!(after[30..70], before[30..70], "{mode}: the artwork is untouched");
                assert_eq!(s.active().unwrap().history.past_len(), steps + 1);
                assert_eq!(s.active().unwrap().history.undo_label(), Some("Bleed"));
                s.execute("edit.undo", json!({})).unwrap();
                assert_eq!(row(&s), before, "{mode}: undo");
            }
        }
    }

    #[test]
    fn the_default_is_bleed_makers() {
        let mut s = session("cmyk", 300.0);
        s.execute(ID, json!({})).unwrap();
        assert!((width(&s) - 0.6 / 25.4 * 300.0).abs() < 0.01);
    }

    #[test]
    fn a_smart_object_gets_a_smart_filter_that_keeps_the_resolution() {
        let mut s = session("rgb", 150.0);
        s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
        s.execute(ID, json!({"amount": 1.0})).unwrap();
        let filter = |s: &Session| {
            let d = s.active().unwrap();
            let photocraft_doc::LayerContent::Smart(sm) = &d.doc.layer(d.active_layer.unwrap()).unwrap().content else { panic!("not a smart object") };
            let painted: f32 = (0..30).map(|x| sm.cache.as_ref().unwrap().rgba(x, 50)[3]).sum();
            (sm.smart_filters[0].params.clone(), painted)
        };
        assert_eq!(filter(&s).0, json!({"amount": 1.0, "resolution": 150.0}));
        assert!((filter(&s).1 - 150.0 / 25.4).abs() < 0.01);
        s.execute("layer.smartFilter.setParams", json!({"index": 0, "params": {"amount": 2.0}})).unwrap();
        assert!((filter(&s).1 - 300.0 / 25.4).abs() < 0.01, "{:?}", filter(&s));
    }

    #[test]
    fn last_filter_uses_the_resolution_of_the_document_it_runs_in() {
        let mut s = session("rgb", 300.0);
        s.execute(ID, json!({"amount": 0.5})).unwrap();
        s.execute("edit.undo", json!({})).unwrap();
        s.edit("resolution", |doc, _| {
            doc.resolution_dpi = 600.0;
            Ok(())
        })
        .unwrap();
        s.execute("filter.lastFilter", json!({})).unwrap();
        assert!((width(&s) - 0.5 / 25.4 * 600.0).abs() < 0.01, "{}", width(&s));
    }

    #[test]
    fn what_cannot_have_bleed_is_refused() {
        let mut s = Session::new();
        assert!(!s.is_enabled(ID));
        s.execute("file.new", json!({"width": 8, "height": 8})).unwrap();
        assert!(!s.is_enabled(ID), "the Background");
        let mut s = session("rgb", 300.0);
        assert!(s.is_enabled(ID));
        s.execute("layer.lockLayers", json!({"transparency": true})).unwrap();
        assert!(!s.is_enabled(ID));
        let mut s = session("rgb", 300.0);
        let before = row(&s);
        for p in [json!(null), json!({"amount": 0}), json!({"amount": 10.5}), json!({"amount": "1"}), json!({"amount": -1})] {
            assert!(s.execute(ID, p.clone()).is_err(), "{p}");
        }
        assert_eq!(row(&s), before);
    }
}
