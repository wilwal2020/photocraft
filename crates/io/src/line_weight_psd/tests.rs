use photocraft_color::{Color, ColorMode, SampleType};
use photocraft_doc::{Document, Fill, Layer, LayerContent, LayerMask, LineWeight, Size, WeightSide};
use photocraft_geom::Rect;

/// Line art in a group, and a Line Weight layer made from it with settings off their defaults.
fn doc() -> Document {
    let mut d = Document::new("Weight", Size::new(40, 20), ColorMode::Rgb, SampleType::U8);
    let mut lines = Layer::raster("Lines", d.pixel_format());
    if let Some(s) = lines.surface_mut() {
        s.fill_rect(Rect::new(5, 8, 35, 11), &[0.0, 0.0, 0.0, 1.0]);
    }
    let source = lines.id;
    d.layers.push(Layer::group("Ink", vec![lines]));
    let mut weight = Layer::new("Line Weight", LayerContent::Fill(Fill::Solid(Color::BLACK)));
    weight.mask = Some(LayerMask::hide_all());
    weight.line_weight = Some(Box::new(LineWeight {
        source,
        strength: 1.6,
        max_add: 5.0,
        smoothing: 0.8,
        curve_side: WeightSide::Outward,
        skip_hatching: false,
        ..LineWeight::default()
    }));
    d.layers.push(weight);
    d
}

fn bytes(d: &Document) -> Vec<u8> {
    crate::psd_export::document_to_psd(d).unwrap().to_bytes().unwrap()
}

/// Saved as a PSD and opened again, the Line Weight layer keeps its settings and is still linked
/// to its line art (which has a new id); the block isn't kept as an unknown one.
#[test]
fn line_weight_settings_survive_a_psd() {
    let d = doc();
    let back = crate::import("weight.psd", &bytes(&d)).unwrap().document;
    let weight = back.layers.iter().find(|l| l.name == "Line Weight").unwrap();
    let lines = back.walk().into_iter().map(|(_, _, l)| l).find(|l| l.name == "Lines").unwrap();
    let got = weight.line_weight.as_deref().expect("the settings came back");
    let want = d.layers[1].line_weight.as_deref().unwrap();
    assert_eq!(got.source, lines.id, "linked to the line art as it was opened");
    assert_eq!(LineWeight { source: want.source, ..got.clone() }, *want, "every setting as saved");
    assert!(matches!(weight.content, LayerContent::Fill(Fill::Solid(_))) && weight.mask.is_some());
    assert!(weight.psd_blocks.iter().all(|(k, _)| *k != super::KEY));
    // Saved again, it still comes back.
    let again = crate::import("weight.psd", &bytes(&back)).unwrap().document;
    assert!(again.layers.iter().find(|l| l.name == "Line Weight").unwrap().line_weight.is_some());
}

/// A damaged block, or one naming no layer, leaves a plain fill layer and a warning.
#[test]
fn a_damaged_block_leaves_a_fill_layer() {
    let good = super::encode(&LineWeight::default(), 7).unwrap();
    let unknown = super::encode(&LineWeight::default(), 99).unwrap();
    for data in [good[..good.len() / 2].to_vec(), b"[]".to_vec(), vec![0xff; 70_000], unknown] {
        let mut d = doc();
        d.layers[0].psd_id = Some(7);
        d.layers[1].line_weight = None;
        d.layers[1].psd_blocks.push((super::KEY, std::sync::Arc::new(data)));
        let mut warnings = Vec::new();
        super::after_import(&mut d, &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert!(d.layers[1].line_weight.is_none() && d.layers[1].psd_blocks.is_empty());
    }
    // The good one links to PSD layer 7.
    let mut d = doc();
    d.layers[0].psd_id = Some(7);
    d.layers[1].psd_blocks.push((super::KEY, std::sync::Arc::new(good)));
    let mut warnings = Vec::new();
    super::after_import(&mut d, &mut warnings);
    assert!(warnings.is_empty());
    assert_eq!(d.layers[1].line_weight.as_ref().unwrap().source, d.layers[0].id);
}

/// A Lighting group saved as a PSD and opened again keeps its settings, and its layers keep
/// their roles (in their XMP).
#[test]
fn lighting_settings_and_roles_survive_a_psd() {
    use photocraft_doc::lighting::{LightKind, RigLight, role_of, role_xmp};
    let mut d = Document::new("Light", Size::new(40, 20), ColorMode::Rgb, SampleType::U8);
    let mut shadow = Layer::new("Shadow", LayerContent::Fill(Fill::Solid(Color::BLACK)));
    shadow.mask = Some(LayerMask::hide_all());
    shadow.xmp = Some(role_xmp("shadow").into());
    let mut g = Layer::group("Lighting", vec![shadow]);
    let mut rig = photocraft_doc::LightRig { hard: false, tones: 2, ..Default::default() };
    rig.lights.push(RigLight { angle: 33.0, ..RigLight::of(LightKind::Rim, 9) });
    g.lighting = Some(Box::new(rig.clone()));
    d.layers.push(g);
    let back = crate::import("light.psd", &bytes(&d)).unwrap().document;
    let g = back.layers.iter().find(|l| l.name == "Lighting").unwrap();
    assert_eq!(g.lighting.as_deref(), Some(&rig.sanitized()));
    assert!(g.psd_blocks.iter().all(|(k, _)| *k != super::LIGHTING_KEY));
    let shadow = g.children().unwrap().iter().find(|l| l.name == "Shadow").unwrap();
    assert_eq!(role_of(shadow.xmp.as_deref()), Some("shadow"));
}
