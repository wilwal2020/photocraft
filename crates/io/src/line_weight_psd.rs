//! PhotoCraft's Line Weight and Line Thinning settings (`Layer::line_weight`, `line_thin`) in a
//! PSD. The layer itself is the Solid Color fill and mask it is, which Photoshop and every other
//! reader shows; a private `pcLw` (`pcLt`) block on it keeps the settings, with the line art
//! named by its PSD layer id, which PhotoCraft reads back so the layer is still linked. A file
//! saved again by Photoshop loses the block and keeps the fill and its mask, as Unlink would. (A
//! Line Thinning fill is the line art's colour clipped to it, so Photoshop shows the lines as they
//! were drawn, unthinned.)

use std::collections::HashMap;

use photocraft_doc::{Document, Layer, LayerContent, LayerId, LineThin, LineWeight};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The private blocks' keys.
pub const KEY: [u8; 4] = *b"pcLw";
pub const THIN_KEY: [u8; 4] = *b"pcLt";
/// A Lighting group's settings (`Layer::lighting`), as JSON. Its layers are named by roles in
/// their XMP, so nothing in it needs relinking.
pub const LIGHTING_KEY: [u8; 4] = *b"pcLr";
/// The largest Lighting block read (bytes).
const MAX_LIGHTING_BYTES: usize = 1 << 20;
/// The largest block read (bytes), as a guard against hostile files.
const MAX_BYTES: usize = 64 << 10;
/// Deepest group nesting walked.
const MAX_DEPTH: usize = 256;

/// The block for a Line Weight (or Line Thinning) layer's settings `s`, its line art being PSD
/// layer `psd_source`.
pub(crate) fn encode<T: Serialize>(s: &T, psd_source: u32) -> Option<Vec<u8>> {
    let mut v = serde_json::to_value(s).ok()?;
    v.as_object_mut()?.insert("source".into(), Value::from(psd_source));
    serde_json::to_vec(&v).ok()
}

/// After import: layers with a `pcLw` block get their Line Weight settings back, linked to the
/// layer the block names (the block is dropped either way, so a save writes it fresh). A block
/// that doesn't decode leaves an ordinary fill layer.
pub fn after_import(doc: &mut Document, warnings: &mut Vec<String>) {
    fn ids(layers: &[Layer], out: &mut HashMap<u32, LayerId>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for l in layers {
            if let Some(p) = l.psd_id {
                out.entry(p).or_insert(l.id);
            }
            if let Some(ch) = l.children() {
                ids(ch, out, depth + 1);
            }
        }
    }
    fn walk(layers: &mut [Layer], ids: &HashMap<u32, LayerId>, warnings: &mut Vec<String>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for l in layers {
            if let LayerContent::Group(g) = &mut l.content {
                walk(&mut g.children, ids, warnings, depth + 1);
            }
            if let Some(i) = l.psd_blocks.iter().position(|(k, _)| *k == KEY) {
                let (_, data) = l.psd_blocks.remove(i);
                match decode::<LineWeight>(&data, ids) {
                    Some((mut s, source)) if source != l.id => {
                        s.source = source;
                        l.line_weight = Some(Box::new(s));
                    }
                    _ => warnings.push(format!("layer \"{}\": its Line Weight settings could not be read; it stays a fill layer", l.name)),
                }
            }
            if let Some(i) = l.psd_blocks.iter().position(|(k, _)| *k == LIGHTING_KEY) {
                let (_, data) = l.psd_blocks.remove(i);
                let end = data.iter().rposition(|b| *b != 0).map_or(0, |n| n.saturating_add(1));
                match data.get(..end).filter(|d| d.len() <= MAX_LIGHTING_BYTES && l.is_group()).and_then(|d| serde_json::from_slice::<photocraft_doc::LightRig>(d).ok()) {
                    Some(r) => l.lighting = Some(Box::new(r.sanitized())),
                    None => warnings.push(format!("group \"{}\": its Lighting settings could not be read; it stays an ordinary group", l.name)),
                }
            }
            if let Some(i) = l.psd_blocks.iter().position(|(k, _)| *k == THIN_KEY) {
                let (_, data) = l.psd_blocks.remove(i);
                match decode::<LineThin>(&data, ids) {
                    Some((mut s, source)) if source != l.id => {
                        s.source = source;
                        l.line_thin = Some(Box::new(s));
                    }
                    _ => warnings.push(format!("layer \"{}\": its Line Thinning settings could not be read; it stays a fill layer", l.name)),
                }
            }
        }
    }
    let mut map = HashMap::new();
    ids(&doc.layers, &mut map, 0);
    walk(&mut doc.layers, &map, warnings, 0);
}

/// The settings in a block and the layer of the PSD id it names (`None` when there is no such
/// layer or the block doesn't parse).
fn decode<T: DeserializeOwned>(data: &[u8], ids: &HashMap<u32, LayerId>) -> Option<(T, LayerId)> {
    if data.len() > MAX_BYTES {
        return None;
    }
    // Blocks are padded with zeros.
    let end = data.iter().rposition(|b| *b != 0).map_or(0, |n| n.saturating_add(1));
    let mut v: Value = serde_json::from_slice(data.get(..end)?).ok()?;
    let obj = v.as_object_mut()?;
    let psd_source = u32::try_from(obj.remove("source")?.as_u64()?).ok()?;
    let source = *ids.get(&psd_source)?;
    let s: T = serde_json::from_value(v).ok()?;
    Some((s, source))
}

#[cfg(test)]
mod tests;
