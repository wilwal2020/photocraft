//! Creative profiles (`crs:Look`) in settings files. A preset either carries the profile's tables
//! in its Look (`crs:LookTable` and `crs:RGBTable` name `crs:Table_…` attributes beside them) or,
//! as Camera Raw writes its own profiles into presets, only names it (`crs:Stubbed`): Camera Raw
//! then takes the tables from the profile's file among its settings, and so does PhotoCraft
//! ([`installed`]: Camera Raw's settings folders on this computer, matched by UUID, else by file
//! name).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use photocraft_algo::camera_raw::{Profile, Table};

use super::{CRS_NS, MAX_XMP_BYTES, RDF_NS, number};

/// A `crs:` attribute of `node`.
fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.namespace() == Some(CRS_NS) && a.name() == name).map(|a| a.value())
}

/// The tables `desc` carries (its `LookTable` and `RGBTable`, and `RGBTableAmount`).
fn tables(desc: roxmltree::Node<'_, '_>) -> (Option<Table>, Option<Table>, f32) {
    let table = |key: &str| attr(desc, key).and_then(|k| attr(desc, &format!("Table_{}", k.trim()))).map(Table::new);
    let amount = attr(desc, "RGBTableAmount").and_then(number).unwrap_or(1.0);
    (table("LookTable"), table("RGBTable"), amount)
}

/// The settings description of a `crs:Look` (or of a profile file): the first `rdf:Description`.
fn description<'a, 'i>(node: roxmltree::Node<'a, 'i>) -> Option<roxmltree::Node<'a, 'i>> {
    node.descendants().find(|n| n.is_element() && n.tag_name().namespace() == Some(RDF_NS) && n.tag_name().name() == "Description")
}

/// The profile a `crs:Look` element names, at its Amount, with its tables: its own, else those of
/// the profile file `find(uuid, name)` returns. `None` when no table is found.
pub(super) fn from_look(look: roxmltree::Node<'_, '_>, name: Option<String>, find: &dyn Fn(&str, &str) -> Option<Vec<u8>>) -> Option<Profile> {
    let desc = description(look)?;
    let name = name.unwrap_or_default();
    let uuid = attr(desc, "UUID").unwrap_or("").trim().to_string();
    let amount = attr(desc, "Amount").and_then(number).unwrap_or(1.0).clamp(0.0, 2.0);
    let (mut look_table, mut rgb_table, mut rgb_table_amount) = tables(desc);
    if look_table.is_none() && rgb_table.is_none() {
        (look_table, rgb_table, rgb_table_amount) = profile_file(&find(&uuid, &name)?)?;
    }
    let p = Profile { name, uuid, amount, look_table, rgb_table, rgb_table_amount };
    p.validate().ok()?;
    Some(p)
}

/// The tables of a profile file (`crs:PresetType="Look"`).
pub(super) fn profile_file(bytes: &[u8]) -> Option<(Option<Table>, Option<Table>, f32)> {
    if bytes.len() > MAX_XMP_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}');
    let doc = crate::xml::parse(text, roxmltree::ParsingOptions::default()).ok()?;
    let desc = description(doc.root())?;
    let found = tables(desc);
    (found.0.is_some() || found.1.is_some()).then_some(found)
}

/// A profile file among Camera Raw's settings.
struct Installed {
    path: PathBuf,
    uuid: String,
}

/// Most files looked at, and the deepest folder, when listing the settings folders.
const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 8;
/// How much of a file is read to tell a profile and its UUID (both come first).
const HEAD_BYTES: usize = 4096;

/// Camera Raw's settings folders on this computer: the shared one (Adobe's own profiles) and the
/// user's.
fn roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if cfg!(windows) {
        out.extend(env("PROGRAMDATA").map(|p| p.join("Adobe").join("CameraRaw").join("Settings")));
        out.extend(env("APPDATA").map(|p| p.join("Adobe").join("CameraRaw").join("Settings")));
    } else if cfg!(target_os = "macos") {
        out.push(PathBuf::from("/Library/Application Support/Adobe/CameraRaw/Settings"));
        out.extend(env("HOME").map(|p| p.join("Library/Application Support/Adobe/CameraRaw/Settings")));
    }
    out
}

/// The `crs:UUID` of a profile file from its first bytes; `None` for anything else.
fn head_uuid(head: &str) -> Option<String> {
    if !head.contains("PresetType=\"Look\"") {
        return None;
    }
    let at = head.find("crs:UUID=\"")? + "crs:UUID=\"".len();
    Some(head[at..].split('"').next()?.trim().to_string())
}

/// The `.xmp` files under `dir`, by their folders' listings alone: none is opened.
fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, seen: &mut usize) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        if *seen >= MAX_FILES {
            return;
        }
        *seen += 1;
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() && depth < MAX_DEPTH {
            walk(&path, depth + 1, out, seen);
        } else if kind.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("xmp")) {
            out.push(path);
        }
    }
}

/// The settings files there are, listed once per run.
fn files() -> &'static [PathBuf] {
    static FILES: OnceLock<Vec<PathBuf>> = OnceLock::new();
    FILES.get_or_init(|| {
        let (mut out, mut seen) = (Vec::new(), 0);
        for root in roots() {
            walk(&root, 0, &mut out, &mut seen);
        }
        out
    })
}

/// The UUID of the profile file at `path`; `None` for anything else.
fn file_uuid(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = Vec::with_capacity(HEAD_BYTES);
    std::fs::File::open(path).and_then(|f| f.take(HEAD_BYTES as u64).read_to_end(&mut head)).ok()?;
    head_uuid(&String::from_utf8_lossy(&head))
}

/// The profile files in Camera Raw's settings folders by UUID, listed once per run. Opening all
/// of them (over a thousand) takes seconds when a virus scanner looks at each on its first open,
/// so [`prefetch`] does it in the background and [`find`] tries the profile's own file first.
fn index() -> &'static [Installed] {
    static INDEX: OnceLock<Vec<Installed>> = OnceLock::new();
    INDEX.get_or_init(|| files().iter().filter_map(|path| Some(Installed { path: path.clone(), uuid: file_uuid(path)? })).collect())
}

/// Lists the installed profiles, for a thread that may take its time (at startup).
pub(crate) fn prefetch() {
    index();
}

/// The profile file with `uuid` among `files`, else the one named `name` (its file name). Adobe
/// names a profile's file after the profile, so the files called `name` are looked at first and
/// `index` (every file opened) is only asked when none of them is it.
fn find<'a>(files: &'a [PathBuf], index: impl FnOnce() -> &'a [Installed], uuid: &str, name: &str) -> Option<&'a Path> {
    let mut by_name = None;
    for path in files.iter().filter(|p| !name.is_empty() && p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name))) {
        let Some(found) = file_uuid(path) else { continue };
        if uuid.is_empty() || found.eq_ignore_ascii_case(uuid) {
            return Some(path);
        }
        by_name = by_name.or(Some(path.as_path()));
    }
    let by_uuid = || index().iter().find(|p| p.uuid.eq_ignore_ascii_case(uuid)).map(|p| p.path.as_path());
    (!uuid.is_empty()).then(by_uuid).flatten().or(by_name)
}

/// The installed profile file with `uuid`, else the one named `name`; its bytes.
pub(crate) fn installed(uuid: &str, name: &str) -> Option<Vec<u8>> {
    let path = find(files(), index, uuid, name)?;
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_XMP_BYTES as u64 {
        return None;
    }
    std::fs::read(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_found_by_its_own_file_before_any_other_is_opened() {
        let dir = std::env::temp_dir().join(format!("photocraft-profiles-{}", std::process::id()));
        let sub = dir.join("Artistic");
        std::fs::create_dir_all(&sub).unwrap();
        let file = |name: &str, uuid: &str, kind: &str| {
            let path = sub.join(name);
            std::fs::write(&path, format!("<rdf:Description crs:PresetType=\"{kind}\" crs:UUID=\"{uuid}\"/>")).unwrap();
            path
        };
        let named = file("Artistic 04.xmp", "AA", "Look");
        let renamed = file("Other.xmp", "BB", "Look");
        file("Preset.xmp", "CC", "Normal");
        std::fs::write(sub.join("notes.txt"), "").unwrap();
        let (mut files, mut seen) = (Vec::new(), 0);
        walk(&dir, 0, &mut files, &mut seen);
        assert_eq!(files.len(), 3);
        let opened_all = || panic!("every file was opened");
        assert_eq!(find(&files, opened_all, "aa", "artistic 04"), Some(named.as_path()));
        assert_eq!(find(&files, opened_all, "", "Artistic 04"), Some(named.as_path()));
        let all: Vec<Installed> = files.iter().filter_map(|p| Some(Installed { path: p.clone(), uuid: file_uuid(p)? })).collect();
        assert_eq!(all.len(), 2, "a preset is no profile");
        // Under another file name: by UUID. An unknown UUID: by name, as before. Neither: none.
        assert_eq!(find(&files, || &all, "BB", "Artistic 04"), Some(renamed.as_path()));
        assert_eq!(find(&files, || &all, "ZZ", "Artistic 04"), Some(named.as_path()));
        assert_eq!(find(&files, || &all, "ZZ", "Preset"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
