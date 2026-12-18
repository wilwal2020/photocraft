//! Which colour mode a PDF opens in (pdf_import.rs): CMYK when its pages are made of CMYK, as
//! Photoshop opens a print-ready file, so its inks stay exactly what they are in the file (user
//! request, 2026-12-13). A PDF that mixes in or only uses RGB, gray or spot colours is RGB unless
//! its page says it is blended in CMYK.

use craft_pdf::interpret::color::{CmykSimulation, Ink, Plate};
use craft_pdf::syntax::Pdf;
use craft_pdf::syntax::content::UntypedIter;
use craft_pdf::syntax::object::{Array, Dict, Name, Object, ObjectIdentifier, Stream};
use craft_pdf::syntax::page::Page;
use photocraft_raster::Interrupt;
use std::collections::HashSet;

/// The most bytes of an ICC profile that are read.
const MAX_PROFILE_BYTES: usize = 64 << 20;
/// The most bytes of one form's content that are searched for colour operators.
const MAX_FORM_BYTES: usize = 64 << 20;
/// How deep forms and patterns inside each other are searched.
const MAX_DEPTH: usize = 16;

/// What a PDF opened as CMYK is drawn with.
pub(crate) struct CmykPdf {
    /// The CMYK profile the file names (its output intent's, else its own colours'). `None`: the
    /// document is untagged, and the working CMYK space shows it.
    pub icc: Option<Vec<u8>>,
    /// The printing condition the file's RGB and Lab colours convert to.
    simulation: Option<CmykSimulation>,
}

impl CmykPdf {
    /// The renderer's setting that draws `ink` alone: spot colours through their CMYK recipe, and
    /// objects knocking out what is under them (no overprint), as the RGB import draws them.
    pub fn plate(&self, ink: Ink) -> Plate {
        Plate { ink, overprint: false, simulation: self.simulation.clone(), spots_as_process: true }
    }
}

/// How `pages` of `pdf` open as CMYK, or `None` when they open as RGB: a document has one mode, so
/// one RGB page makes it RGB. `Err` when `ctl` stops the search.
pub(crate) fn cmyk(pdf: &Pdf, pages: &[Page<'_>], ctl: &Interrupt) -> Result<Option<CmykPdf>, photocraft_raster::Cancelled> {
    let intent = output_intent(pdf);
    let mut found_cmyk = false;
    let mut icc = None;
    for page in pages {
        let found = Found::on_page(page, ctl)?;
        match found.cmyk_page(intent.is_some()) {
            Some(true) => found_cmyk = true,
            Some(false) => return Ok(None),
            None => {}
        }
        icc = icc.or(found.profile);
    }
    if !found_cmyk {
        return Ok(None);
    }
    let icc = intent.or(icc);
    let simulation = match &icc {
        Some(icc) => CmykSimulation::new(icc).ok(),
        None => CmykSimulation::new(&photocraft_cms::Builtin::CoatedCmyk.profile().to_bytes()).ok(),
    };
    Ok(Some(CmykPdf { icc, simulation }))
}

/// The CMYK profile of the file's output intent (PDF/X, PDF/A), if it has one.
fn output_intent(pdf: &Pdf) -> Option<Vec<u8>> {
    let xref = pdf.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id())?;
    let intents = catalog.get::<Array<'_>>(b"OutputIntents")?;
    intents.iter::<Dict<'_>>().take(16).find_map(|intent| cmyk_profile(&intent.get::<Stream<'_>>(b"DestOutputProfile")?))
}

/// The ICC profile in `stream`, when it is a usable CMYK one.
fn cmyk_profile(stream: &Stream<'_>) -> Option<Vec<u8>> {
    let icc = stream.decoded_within(MAX_PROFILE_BYTES).ok()?;
    photocraft_cms::Profile::parse(&icc).is_ok_and(|p| p.color_space == photocraft_cms::ColorSpace::Cmyk).then(|| icc.into_owned())
}

/// The kinds of colour a page is made of.
#[derive(Default)]
struct Found {
    cmyk: bool,
    rgb: bool,
    /// Whether the page is blended in CMYK (`true`) or RGB; `None` when it doesn't say. Programs
    /// write the mode of their document here.
    blended_in_cmyk: Option<bool>,
    /// The first CMYK profile a colour on the page uses.
    profile: Option<Vec<u8>>,
    seen: HashSet<ObjectIdentifier>,
}

impl Found {
    fn on_page(page: &Page<'_>, ctl: &Interrupt) -> Result<Self, photocraft_raster::Cancelled> {
        let mut found = Self::default();
        if let Some(space) = page.raw().get::<Dict<'_>>(b"Group").and_then(|g| g.get::<Object<'_>>(b"CS")) {
            let mut group = Self::default();
            group.space(&space, false, 0);
            found.blended_in_cmyk = (group.cmyk || group.rgb).then_some(group.cmyk);
            found.profile = group.profile;
        }
        let r = page.resources();
        found.resources(&r.color_spaces, &r.x_objects, &r.patterns, &r.shadings, 0, ctl)?;
        if !(found.cmyk && found.rgb)
            && let Some(content) = page.page_stream()
        {
            found.content(content, ctl)?;
        }
        Ok(found)
    }

    /// Whether the page opens as CMYK (`true`) or RGB; `None` when nothing on it decides (it is
    /// empty or gray).
    fn cmyk_page(&self, cmyk_intent: bool) -> Option<bool> {
        match (self.cmyk, self.rgb, self.blended_in_cmyk) {
            (true, false, _) | (_, _, Some(true)) => Some(true),
            (true, true, None) => Some(cmyk_intent),
            (_, true, _) => Some(false),
            (false, false, _) => cmyk_intent.then_some(true),
        }
    }

    /// Notes the colour space `object`. `spot`: it is the recipe of a spot colour, which only
    /// counts when it is CMYK (spot libraries give Lab recipes to files of either mode).
    fn space(&mut self, object: &Object<'_>, spot: bool, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match object {
            Object::Name(name) => self.named(name.as_ref(), spot),
            Object::Array(array) => {
                let mut parts = array.iter::<Object<'_>>();
                let Some(Object::Name(family)) = parts.next() else { return };
                match family.as_ref() {
                    b"ICCBased" => {
                        let Some(Object::Stream(stream)) = parts.next() else { return };
                        match stream.dict().get::<u8>(b"N") {
                            Some(4) => {
                                self.cmyk = true;
                                if self.profile.is_none() && self.seen.insert(stream.obj_id()) {
                                    self.profile = cmyk_profile(&stream);
                                }
                            }
                            Some(3) if !spot => self.rgb = true,
                            _ => {}
                        }
                    }
                    b"Indexed" | b"I" | b"Pattern" => {
                        if let Some(base) = parts.next() {
                            self.space(&base, spot, depth + 1);
                        }
                    }
                    b"Separation" | b"DeviceN" => {
                        if let Some(recipe) = parts.nth(1) {
                            self.space(&recipe, true, depth + 1);
                        }
                    }
                    other => self.named(other, spot),
                }
            }
            _ => {}
        }
    }

    fn named(&mut self, name: &[u8], spot: bool) {
        match name {
            b"DeviceCMYK" | b"CMYK" | b"CalCMYK" => self.cmyk = true,
            b"DeviceRGB" | b"RGB" | b"CalRGB" | b"Lab" if !spot => self.rgb = true,
            _ => {}
        }
    }

    /// Notes the colours of a resource dictionary's parts, and of the forms and patterns in it.
    fn resources(
        &mut self,
        spaces: &Dict<'_>,
        x_objects: &Dict<'_>,
        patterns: &Dict<'_>,
        shadings: &Dict<'_>,
        depth: usize,
        ctl: &Interrupt,
    ) -> Result<(), photocraft_raster::Cancelled> {
        ctl.check()?;
        for name in spaces.keys() {
            if let Some(space) = spaces.get::<Object<'_>>(name.as_ref()) {
                self.space(&space, false, 0);
            }
        }
        for name in shadings.keys() {
            if let Some(shading) = shadings.get::<Object<'_>>(name.as_ref()) {
                self.shading(&shading);
            }
        }
        for name in patterns.keys() {
            match patterns.get::<Object<'_>>(name.as_ref()) {
                Some(Object::Dict(pattern)) => {
                    if let Some(shading) = pattern.get::<Object<'_>>(b"Shading") {
                        self.shading(&shading);
                    }
                }
                Some(Object::Stream(tile)) => self.form(&tile, depth, ctl)?,
                _ => {}
            }
        }
        for name in x_objects.keys() {
            let Some(object) = x_objects.get::<Stream<'_>>(name.as_ref()) else { continue };
            if object.dict().get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Image") {
                if let Some(space) = object.dict().get::<Object<'_>>(b"ColorSpace") {
                    self.space(&space, false, 0);
                }
            } else {
                self.form(&object, depth, ctl)?;
            }
        }
        Ok(())
    }

    fn shading(&mut self, shading: &Object<'_>) {
        let dict = match shading {
            Object::Dict(dict) => dict,
            Object::Stream(stream) => stream.dict(),
            _ => return,
        };
        if let Some(space) = dict.get::<Object<'_>>(b"ColorSpace") {
            self.space(&space, false, 0);
        }
    }

    /// Notes the colours of a form or tiling pattern: its resources' and its content's.
    fn form(&mut self, form: &Stream<'_>, depth: usize, ctl: &Interrupt) -> Result<(), photocraft_raster::Cancelled> {
        if depth >= MAX_DEPTH || (self.cmyk && self.rgb) || !self.seen.insert(form.obj_id()) {
            return Ok(());
        }
        if let Some(r) = form.dict().get::<Dict<'_>>(b"Resources") {
            let part = |key: &[u8]| r.get::<Dict<'_>>(key).unwrap_or_default();
            self.resources(&part(b"ColorSpace"), &part(b"XObject"), &part(b"Pattern"), &part(b"Shading"), depth + 1, ctl)?;
        }
        if let Ok(content) = form.decoded_within(MAX_FORM_BYTES) {
            self.content(&content, ctl)?;
        }
        Ok(())
    }

    /// Notes the colours set by name-less operators in `content`: `k`/`K` (CMYK), `rg`/`RG` (RGB).
    fn content(&mut self, content: &[u8], ctl: &Interrupt) -> Result<(), photocraft_raster::Cancelled> {
        let mut operators = UntypedIter::new(content);
        let mut count = 0u32;
        while !(self.cmyk && self.rgb) {
            let Some(instruction) = operators.next() else { break };
            match &**instruction.operator {
                b"k" | b"K" => self.cmyk = true,
                b"rg" | b"RG" => self.rgb = true,
                _ => {}
            }
            count = count.wrapping_add(1);
            if count.is_multiple_of(4096) {
                ctl.check()?;
            }
        }
        Ok(())
    }
}
