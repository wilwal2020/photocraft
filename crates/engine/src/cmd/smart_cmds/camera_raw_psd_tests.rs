//! A Camera Raw smart filter survives saving to PSD (user report, 2026-11-30: it was gone after a
//! save).

use serde_json::json;

use crate::Session;
use photocraft_doc::{Document, LayerContent, LayerId};

fn filters(doc: &Document) -> Vec<(String, Vec<String>)> {
    doc.walk()
        .into_iter()
        .filter_map(|(_, _, l)| match &l.content {
            LayerContent::Smart(sm) => Some((l.name.clone(), sm.smart_filters.iter().map(|f| f.command.clone()).collect())),
            _ => None,
        })
        .collect()
}

fn round_trip(doc: &Document) -> Document {
    let psd = photocraft_io::export(doc, "x.psd", &Default::default()).unwrap();
    assert!(!psd.warnings.iter().any(|w| w.contains("not written")), "{:?}", psd.warnings);
    photocraft_io::import("x.psd", &psd.bytes).unwrap().document
}

/// The settings of the first Camera Raw filter in `doc`, without the PSD entry it was opened from.
fn raw_params(doc: &Document) -> serde_json::Value {
    let mut p = doc
        .walk()
        .into_iter()
        .find_map(|(_, _, l)| match &l.content {
            LayerContent::Smart(sm) => sm.smart_filters.iter().find(|f| f.command == "filter.cameraRaw").map(|f| f.params.clone()),
            _ => None,
        })
        .expect("a Camera Raw filter");
    p.as_object_mut().unwrap().retain(|k, _| !k.starts_with("__"));
    p
}

fn painted() -> (Session, LayerId) {
    let mut s = Session::new();
    s.execute("file.new", json!({"width": 32, "height": 24})).unwrap();
    let id = LayerId(s.execute("layer.new.layer", json!({"name": "Paint"})).unwrap()["layer"].as_u64().unwrap());
    s.execute("select.rect", json!({"x": 4, "y": 4, "width": 12, "height": 10})).unwrap();
    s.execute("edit.fill", json!({"color": "#c08040"})).unwrap();
    s.execute("select.deselect", json!({})).unwrap();
    (s, id)
}

#[test]
fn a_new_smart_objects_camera_raw_filter_is_saved() {
    let (mut s, _) = painted();
    s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    s.execute("filter.cameraRaw", json!({"exposure": 0.5})).unwrap();
    let back = round_trip(&s.active().unwrap().doc);
    assert_eq!(filters(&back), [("Paint".to_string(), vec!["filter.cameraRaw".to_string()])]);
}

/// As in the user's file: smart objects that came from a PSD, duplicated, one given Camera Raw.
#[test]
fn camera_raw_on_a_reopened_smart_objects_copy_is_saved() {
    let (mut s, _) = painted();
    s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    let doc = round_trip(&s.active().unwrap().doc);
    let mut s = Session::new();
    s.add_document(doc, None);
    s.execute("layer.duplicate", json!({})).unwrap();
    s.execute("filter.cameraRaw", json!({"exposure": 0.5})).unwrap();
    let back = round_trip(&s.active().unwrap().doc);
    let f = filters(&back);
    assert!(f.iter().any(|(_, f)| f == &["filter.cameraRaw"]), "{f:?}");
    // Again, the reopened file saved once more.
    let mut s = Session::new();
    s.add_document(back, None);
    let again = round_trip(&s.active().unwrap().doc);
    assert_eq!(filters(&again), f);
}

/// The user's case: a document in a wide-gamut profile stores its transfer curve with the filter
/// (`encodingGamma`), which the PSD writer refused, dropping the filter. A setting Photoshop has
/// no place for (Monochrome, a creative profile) comes back exactly from the layer's XMP, and so does the curve.
#[test]
fn camera_raw_on_a_wide_gamut_document_comes_back_exactly() {
    let (mut s, _) = painted();
    s.execute("edit.assignProfile", json!({"profile": "prophoto-compat"})).unwrap();
    s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    let profile = json!({"name": "Test Look", "uuid": "", "amount": 0.75, "rgbTableAmount": 1.0});
    s.execute("filter.cameraRaw", json!({"exposure": 0.5, "monochrome": true, "contrast": 12, "profile": profile})).unwrap();
    let before = raw_params(&s.active().unwrap().doc);
    assert!(before.get("encodingGamma").is_some_and(|g| g.as_f64() != Some(0.0)), "{before}");
    let back = round_trip(&s.active().unwrap().doc);
    assert_eq!(filters(&back), [("Paint".to_string(), vec!["filter.cameraRaw".to_string()])]);
    let after = raw_params(&back);
    assert_eq!(after, before);
    // And saved again from the reopened file.
    let mut s2 = Session::new();
    s2.add_document(back, None);
    assert_eq!(raw_params(&round_trip(&s2.active().unwrap().doc)), before);
}

/// The user's file is Grayscale (Generic Gray Profile).
#[test]
fn camera_raw_on_a_grayscale_document_is_saved() {
    let (mut s, _) = painted();
    s.execute("image.mode.grayscale", json!({})).unwrap();
    s.execute("layer.smartObjects.convertToSmartObject", json!({})).unwrap();
    s.execute("filter.cameraRaw", json!({"exposure": 0.5, "contrast": 12})).unwrap();
    let before = raw_params(&s.active().unwrap().doc);
    let psd = photocraft_io::export(&s.active().unwrap().doc, "x.psd", &Default::default()).unwrap();
    let back = photocraft_io::import("x.psd", &psd.bytes).unwrap().document;
    assert_eq!(raw_params(&back), before);
}
