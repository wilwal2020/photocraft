//! File › Save As's file types: the list the save dialog offers, which of them it shows and in
//! what order (Preferences ▸ File Handling › Save As File Types), and the type Save As suggests
//! for a document that already has a file (› Save As on a Saved File).

/// File › Save As formats: (type name, extensions). PSD, PSB and PhotoCraft's own format, which
/// keep the most of a document, then the rest by name, so a long list stays easy to search. The
/// PSD type takes `.psb` too: Windows adds the selected type's extension to a name whose
/// extension isn't one of the type's, so `art.psb` typed under the PSD type would come back as
/// `art.psb.psd`.
pub const SAVE_TYPES: &[(&str, &[&str])] = &[
    ("PSD Document", &["psd", "psb"]),
    ("PSB Large Document", &["psb"]),
    ("PhotoCraft", &["pcraft"]),
    ("Amiga IFF", &["iff"]),
    ("BMP", &["bmp", "dib"]),
    ("Cineon", &["cin"]),
    // Game and 3D textures; DDS Options asks for the compression and mipmaps (#1327).
    ("DDS", &["dds"]),
    ("DPX", &["dpx"]),
    ("FITS", &["fits", "fit"]),
    ("GIF", &["gif"]),
    // BMP and GIF are also in Photoshop's Save As list; ICO is PhotoCraft's own (#4357): up to
    // 256×256, with alpha.
    ("ICO", &["ico"]),
    ("JPEG", &["jpg", "jpeg"]),
    ("JPEG XL", &["jxl"]),
    // The encoder picks P5, P6, P7 or PFM from the image, not from the name, so only the neutral
    // .pnm is offered: a .pbm or .pgm name would hold pixmap data (CodeRabbit on #9775).
    ("Netpbm", &["pnm"]),
    ("OpenEXR", &["exr"]),
    ("OpenRaster", &["ora"]),
    ("PDF", &["pdf"]),
    ("PNG", &["png"]),
    ("Radiance HDR", &["hdr"]),
    ("Targa", &["tga"]),
    ("TIFF", &["tif", "tiff"]),
    ("WebP", &["webp"]),
];

/// Save As on a document that already has a file suggests: `same`, the file's own type, or the
/// type with that first extension ([`SAVE_TYPES`]).
pub const RESAVE_CHOICES: &[&str] =
    &["same", "psd", "psb", "pcraft", "iff", "bmp", "cin", "dds", "dpx", "fits", "gif", "ico", "jpg", "jxl", "pnm", "exr", "ora", "pdf", "png", "hdr", "tga", "tif", "webp"];

/// The name of the type whose first extension is `ext` (`png` → PNG).
pub fn type_named_by(ext: &str) -> Option<&'static str> {
    SAVE_TYPES.iter().find(|(_, exts)| exts.first() == Some(&ext)).map(|(name, _)| *name)
}

/// The types the save dialog shows, in order: those named in `shown` (Preferences ▸ File
/// Handling › Save As File Types) in its order, unknown names skipped; all of them, as listed,
/// when it names none.
pub fn shown_types(shown: &[String]) -> Vec<(&'static str, &'static [&'static str])> {
    let picked: Vec<_> = shown.iter().filter_map(|n| SAVE_TYPES.iter().find(|(name, _)| name == n).copied()).collect();
    if picked.is_empty() { SAVE_TYPES.to_vec() } else { picked }
}

/// Every type in the order the preference puts them, each with whether it is shown: the shown
/// ones first, in their order, then the rest as [`SAVE_TYPES`] lists them.
pub fn all_in_order(shown: &[String]) -> Vec<(&'static str, bool)> {
    let on = shown_types(shown);
    let all_shown = on.len() == SAVE_TYPES.len();
    let mut v: Vec<(&'static str, bool)> = on.iter().map(|(n, _)| (*n, true)).collect();
    v.extend(SAVE_TYPES.iter().filter(|(n, _)| !on.iter().any(|(m, _)| m == n)).map(|(n, _)| (*n, all_shown)));
    v
}

/// Checks a `fileHandling.saveTypes` value: a list of distinct type names.
pub fn check(v: &serde_json::Value) -> Result<(), String> {
    let items = v.as_array().ok_or("`fileHandling.saveTypes` must be a list of file type names")?;
    let mut seen: Vec<&str> = Vec::with_capacity(items.len());
    for item in items {
        let name = item.as_str().filter(|n| SAVE_TYPES.iter().any(|(t, _)| t == n)).ok_or_else(|| {
            format!("unknown file type {item} in `fileHandling.saveTypes` (one of {})", SAVE_TYPES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))
        })?;
        if seen.contains(&name) {
            return Err(format!("`{name}` is listed twice in `fileHandling.saveTypes`"));
        }
        seen.push(name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every Save As on a Saved File choice but `same` names a type by its first extension, and
    /// every type is a choice.
    #[test]
    fn the_resave_choices_are_the_types() {
        assert_eq!(RESAVE_CHOICES.first(), Some(&"same"));
        assert_eq!(RESAVE_CHOICES.len(), SAVE_TYPES.len() + 1);
        for (name, exts) in SAVE_TYPES {
            let ext = exts.first().unwrap();
            assert!(RESAVE_CHOICES.contains(ext), "{name}");
            assert_eq!(type_named_by(ext), Some(*name));
        }
    }

    #[test]
    fn the_shown_types_keep_the_users_order() {
        let shown = ["PNG", "PSD Document", "nope", "JPEG"].map(String::from);
        let names: Vec<_> = shown_types(&shown).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["PNG", "PSD Document", "JPEG"]);
        assert_eq!(shown_types(&[]).len(), SAVE_TYPES.len(), "none named: all");
        let all = all_in_order(&shown);
        assert_eq!(all.len(), SAVE_TYPES.len());
        assert_eq!(&all[..4], &[("PNG", true), ("PSD Document", true), ("JPEG", true), ("PSB Large Document", false)]);
        assert!(all_in_order(&[]).iter().all(|(_, on)| *on));
        assert!(check(&serde_json::json!(["PNG", "JPEG"])).is_ok());
        assert!(check(&serde_json::json!([])).is_ok());
        assert!(check(&serde_json::json!(["PNG", "PNG"])).is_err());
        assert!(check(&serde_json::json!(["Photoshop 2"])).is_err());
        assert!(check(&serde_json::json!("PNG")).is_err());
        assert!(check(&serde_json::json!([1])).is_err());
    }
}
