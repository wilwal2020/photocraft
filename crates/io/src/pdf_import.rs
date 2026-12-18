//! PDF import: craft-pdf (a Rust PDF reader and renderer built on Hayro) rasterizes the
//! selected pages, and each page becomes one artboard.
//!
//! Raster pages only: editable text and vector import would need craft-pdf's `interpret`
//! device and is not part of this importer. A page past the renderer's hard output bounds
//! (8192 px per side and 64M px) is drawn in tiles ([`tiles`]); this importer's own bounds (a
//! page side and a document-wide strip budget) are respected by lowering the effective DPI, so
//! each page keeps its physical size: pixels / resolution * 72 pt.
//!
//! The renderer is pure Rust and runs on every desktop platform: no shared library is loaded
//! or shipped, and a malformed file is reported as an error rather than taking the process down.
//!
//! A PDF made of CMYK opens as a CMYK document with its inks as they are in the file
//! ([`crate::pdf_color`]): each page is drawn four times, once per ink.
//!
//! Pages are drawn with the interpreter's default annotation settings, so annotations and
//! filled-in form fields are rendered; comments are not hidden.

use crate::{ImportOptions, ImportResult, IoError};
#[cfg(not(target_arch = "wasm32"))]
use craft_pdf::interpret::InterpreterSettings;
#[cfg(not(target_arch = "wasm32"))]
use craft_pdf::interpret::color::{Ink, Plate};
#[cfg(not(target_arch = "wasm32"))]
use craft_pdf::raster::{self, RenderCache};
#[cfg(not(target_arch = "wasm32"))]
use photocraft_color::{ColorMode, PixelFormat, SampleType};
#[cfg(not(target_arch = "wasm32"))]
use photocraft_doc::{Artboard, ArtboardBackground, Document, Group, Layer, LayerContent};
#[cfg(not(target_arch = "wasm32"))]
use photocraft_geom::{Rect, Size};
use photocraft_raster::Interrupt;
#[cfg(not(target_arch = "wasm32"))]
use photocraft_raster::Surface;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

/// `%PDF-` magic. `.ai` files that start with it are PDFs and render through this importer.
pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}

/// PDF import is not available in the web build.
#[cfg(target_arch = "wasm32")]
pub fn import(_name: &str, _bytes: &[u8], _opts: &ImportOptions, _ctl: &Interrupt) -> Result<ImportResult, IoError> {
    Err(IoError::Unsupported("PDF import needs the desktop build".into()))
}

/// Renders the selected PDF pages and opens each as one artboard.
#[cfg(not(target_arch = "wasm32"))]
pub fn import(name: &str, bytes: &[u8], opts: &ImportOptions, ctl: &Interrupt) -> Result<ImportResult, IoError> {
    /// The most pages one import renders.
    const MAX_PAGES: usize = 16;
    /// Gap between the artboards, in document pixels.
    const GAP: u32 = 80;
    /// The document-wide raster budget across every imported page, in pixels.
    const MAX_UNION_PIXELS: u64 = 200_000_000;
    /// The longest page side in pixels (the most a PSD holds).
    const MAX_PAGE_SIDE: u64 = 30_000;
    /// The default pixel-memory budget when the caller sets none: a zero
    /// [`ImportOptions::flat_max_pixel_bytes`] still bounds the import.
    const DEFAULT_MAX_PIXEL_BYTES: u64 = 2 << 30;

    ctl.check().map_err(|_| IoError::Cancelled)?;
    let requested = if opts.pdf_dpi.is_finite() && opts.pdf_dpi > 0.0 { f64::from(opts.pdf_dpi) } else { 300.0 };
    let pdf = craft_pdf::open_slice_with_options(bytes, None, &open_options()).map_err(open_error)?;
    let total = pdf.pages().len();
    if total == 0 {
        return Err(IoError::Unsupported("PDF has no pages".into()));
    }
    let (first, last) = match opts.pdf_pages {
        Some((a, b)) => {
            let a = a.max(1);
            let b = if b == 0 { u32::MAX } else { b.max(a) };
            if u64::from(a) > total as u64 {
                return Err(IoError::Unsupported(format!("PDF page range starts at {a}, but the PDF has {total} pages")));
            }
            ((a as usize).min(total), (b as usize).min(total))
        }
        None => (1, total),
    };
    let page_count = last - first + 1;
    let count = page_count.min(MAX_PAGES);

    // Page sizes in points first: the effective DPI must fit the renderer's bounds without
    // changing any page's physical size.
    let mut sizes = Vec::with_capacity(count);
    for index in 0..count {
        let page = &pdf.pages()[first - 1 + index];
        let (width, height) = page.render_dimensions();
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return Err(IoError::Unsupported(format!("PDF page {} has no area", first + index)));
        }
        sizes.push((f64::from(width), f64::from(height)));
        ctl.check().map_err(|_| IoError::Cancelled)?;
    }
    let dpi = effective_dpi(requested, &sizes, MAX_PAGE_SIDE, MAX_UNION_PIXELS, MAX_UNION_PIXELS);
    // Editable pages become RGB shapes and text, so that import stays RGB.
    let editable = cfg!(feature = "pdf-editable") && opts.pdf_editable;
    let cmyk = if editable { None } else { crate::pdf_color::cmyk(&pdf, &pdf.pages()[first - 1..first - 1 + count], ctl).map_err(|_| IoError::Cancelled)? };
    let format = PixelFormat::new(if cmyk.is_some() { ColorMode::Cmyk } else { ColorMode::Rgb }, SampleType::U8, true);

    let mut doc_width: u64 = 0;
    let mut doc_height: u64 = 0;
    let mut retained: u64 = 0;
    for (index, &(width_pt, height_pt)) in sizes.iter().enumerate() {
        let width = page_pixels(width_pt, dpi);
        let height = page_pixels(height_pt, dpi);
        doc_width = doc_width.saturating_add(u64::from(width)).saturating_add(if index + 1 < count { u64::from(GAP) } else { 0 });
        doc_height = doc_height.max(u64::from(height));
        let tiles_x = (u64::from(width)).div_ceil(256);
        let tiles_y = (u64::from(height)).div_ceil(256);
        retained = retained.saturating_add(tiles_x.saturating_mul(tiles_y).saturating_mul(256 * 256 * format.channels() as u64));
    }
    if doc_width == 0 || doc_height == 0 {
        return Err(IoError::Unsupported("PDF pages have no area".into()));
    }
    if doc_width > u64::from(u32::MAX) || doc_height > u64::from(u32::MAX) {
        return Err(IoError::Unsupported("PDF import is too large at this DPI; lower the import DPI".into()));
    }
    // Retained tiles plus the converting page's raster (4 B/px, and 5 more for the inks gathered
    // from it); the f32 conversion runs in
    // 256-row bands, so it adds only a constant-sized buffer rather than a second full page.
    let max_page = sizes.iter().map(|&(w, h)| u64::from(page_pixels(w, dpi)) * u64::from(page_pixels(h, dpi))).max().unwrap_or(0);
    let estimate = retained.saturating_add(max_page.saturating_mul(if cmyk.is_some() { 9 } else { 4 }));
    let budget = if opts.flat_max_pixel_bytes > 0 { opts.flat_max_pixel_bytes } else { DEFAULT_MAX_PIXEL_BYTES };
    if estimate > budget {
        return Err(IoError::Unsupported(format!(
            "PDF import needs about {} MB of pixel memory; the limit is {} MB (lower the import DPI)",
            estimate >> 20,
            budget >> 20
        )));
    }

    let mut warnings = Vec::new();
    if first > 1 || last < total || count < page_count {
        let shown_last = first + count - 1;
        let reason = if count < page_count { " (the page limit is 16)" } else { "" };
        warnings.push(format!("PDF has {total} pages; imported pages {first}-{shown_last}{reason}"));
    }
    if dpi + 0.5 < requested {
        warnings.push(format!("PDF was rendered at {:.0} dpi to fit the import limits", dpi.max(1.0)));
    }

    let mut doc = Document::new(name, Size::new(doc_width as u32, doc_height as u32), format.mode, SampleType::U8);
    doc.resolution_dpi = dpi as f32;
    doc.icc_profile = cmyk.as_ref().and_then(|cmyk| cmyk.icc.clone()).map(Arc::new);
    #[cfg(feature = "pdf-editable")]
    let mut editable_text = false;
    let mut x: u32 = 0;
    for (index, &(width_pt, height_pt)) in sizes.iter().enumerate() {
        ctl.check().map_err(|_| IoError::Cancelled)?;
        let page_number = first + index;
        let page = &pdf.pages()[page_number - 1];
        let width = page_pixels(width_pt, dpi);
        let height = page_pixels(height_pt, dpi);
        // The DPI solve keeps these inside the bounds unless not even 1 dpi fits.
        if u64::from(width.max(height)) > MAX_PAGE_SIDE || u64::from(width) * u64::from(height) > MAX_UNION_PIXELS {
            return Err(IoError::Unsupported(format!("PDF page {page_number} is too large at {dpi:.0} dpi; lower the import DPI")));
        }
        let rect = Rect::new(x as i32, 0, (x + width) as i32, height as i32);
        #[cfg(feature = "pdf-editable")]
        if opts.pdf_editable {
            match crate::pdf_editable::page(page, rect, ctl) {
                Ok(layers) => {
                    if layers.iter().any(|layer| matches!(&layer.content, LayerContent::Text(_))) {
                        editable_text = true;
                    }
                    let group = Group { children: layers, expanded: true, artboard: Some(page_board(rect)), frame_stroke: None };
                    doc.layers.push(Layer::new(format!("Page {page_number}"), LayerContent::Group(group)));
                    x = x.saturating_add(width).saturating_add(GAP);
                    ctl.progress((index + 1) as f32 / count as f32);
                    continue;
                }
                Err(crate::pdf_editable::EditableError::Cancelled) => return Err(IoError::Cancelled),
                Err(crate::pdf_editable::EditableError::Unsupported(reason)) => {
                    warnings.push(format!("PDF page {page_number}: {reason}; the page was rasterised"));
                }
            }
        }
        #[cfg(not(feature = "pdf-editable"))]
        if opts.pdf_editable {
            warnings.push(format!("PDF page {page_number}: editable PDF import is not built into this binary; the page was rasterised"));
        }
        // A cache per page, deliberately: a shared one would keep decoded images and fonts alive
        // across up to 16 pages outside the pixel budget, and would hide an image-decode warning
        // on a later page after the page that first hit it.
        let cache = RenderCache::new();
        let mut surface = Surface::new(format);
        let (mut image_failed, mut font_replaced, mut truncated) = (false, false, false);
        let parts = tiles(width, height);
        for (part, &[left, top, part_width, part_height]) in parts.iter().enumerate() {
            let options = raster::Options {
                scale: [(dpi / 72.0) as f32; 2],
                size: Some([part_width, part_height]),
                offset: [left as f32, top as f32],
                // What the page doesn't paint stays transparent, as Photoshop opens a PDF (user
                // report 2026-12-12; it used to be painted white, as a viewer shows it).
                background: [0, 0, 0, 0],
                color_replacement: None,
            };
            let mut noted = |rendered: Result<raster::Raster, raster::Error>| -> Result<raster::Raster, IoError> {
                let rendered = rendered.map_err(|error| render_error(page_number, dpi, error))?;
                image_failed |= rendered.diagnostics.image_decode_failed;
                font_replaced |= rendered.diagnostics.unsupported_font;
                truncated |= rendered.diagnostics.content_truncated;
                ctl.check().map_err(|_| IoError::Cancelled)?;
                Ok(rendered)
            };
            let progress = |part_done: f32| ctl.progress((index as f32 + (part as f32 + part_done) / parts.len() as f32) / count as f32);
            let target = Rect::from_xywh((x + left) as i32, top as i32, part_width, part_height);
            if let Some(cmyk) = &cmyk {
                let mut inks = InkPixels::new(part_width as usize * part_height as usize).ok_or_else(|| no_memory(page_number))?;
                // The inks are drawn side by side, each with a cache of its own (it isn't shared
                // between threads): the renderer decodes the page's images again for every ink,
                // which took 38 s one after the other on a 300 dpi print sheet.
                let options = &options;
                std::thread::scope(|scope| -> Result<(), IoError> {
                    let films = Ink::PROCESS.map(|ink| {
                        let plate = cmyk.plate(ink);
                        scope.spawn(move || render_page(page, &RenderCache::new(), options, Some(plate), ctl))
                    });
                    for (k, film) in films.into_iter().enumerate() {
                        inks.add(k, noted(film.join().unwrap_or(Err(raster::Error::BackendPanic)))?.bytes());
                        progress((k + 1) as f32 / 5.0);
                    }
                    Ok(())
                })?;
                inks.write(&mut surface, target, ctl)?;
                progress(1.0);
                continue;
            }
            let rendered = noted(render_page(page, &cache, &options, None, ctl))?;
            let bytes = rendered.bytes();
            // Convert and write in row bands: the f32 buffer stays bounded instead of a second
            // 16-bytes-per-pixel copy of the whole page, and cancellation is polled per band.
            const BAND_ROWS: usize = 256;
            let row_bytes = part_width as usize * 4;
            let band_bytes = row_bytes.saturating_mul(BAND_ROWS);
            let mut data: Vec<f32> = Vec::new();
            if data.try_reserve_exact(band_bytes).is_err() {
                return Err(no_memory(page_number));
            }
            for (band, rows) in bytes.chunks(band_bytes).enumerate() {
                ctl.check().map_err(|_| IoError::Cancelled)?;
                data.clear();
                // craft-pdf returns premultiplied RGBA8; layers hold straight alpha.
                data.extend(rows.as_chunks::<4>().0.iter().flat_map(|p| {
                    let a = f32::from(p[3]);
                    let straight = |v: u8| if a > 0.0 { (f32::from(v) / a).min(1.0) } else { 0.0 };
                    [straight(p[0]), straight(p[1]), straight(p[2]), a / 255.0]
                }));
                let y = top as i32 + (band * BAND_ROWS) as i32;
                let band_height = (rows.len() / row_bytes) as u32;
                surface.write_region(Rect::from_xywh((x + left) as i32, y, part_width, band_height), &data);
            }
            progress(1.0);
        }
        if image_failed {
            warnings.push(format!("PDF page {page_number}: an image could not be decoded and is missing"));
        }
        // craft-pdf's hayro backend does not emit this flag yet (its README says so); keep the
        // warning ready so a backend that starts reporting font substitution needs no change here.
        if font_replaced {
            warnings.push(format!("PDF page {page_number}: a font could not be used and was substituted, so text may look different"));
        }
        if truncated {
            warnings.push(format!("PDF page {page_number}: some content was omitted (a decode or memory limit)"));
        }
        let layer = Layer::new(format!("Page {page_number}"), LayerContent::Raster(surface));
        let group = Group { children: vec![layer], expanded: true, artboard: Some(page_board(rect)), frame_stroke: None };
        doc.layers.push(Layer::new(format!("Page {page_number}"), LayerContent::Group(group)));
        x = x.saturating_add(width).saturating_add(GAP);
        ctl.progress((index + 1) as f32 / count as f32);
    }
    #[cfg(feature = "pdf-editable")]
    if editable_text {
        warnings.push("PDF text uses fonts embedded in the PDF; it may change font when edited or reopened".into());
    }

    Ok(ImportResult { warnings, document: doc, source_read_only: false, preview_only: false })
}

#[cfg(not(target_arch = "wasm32"))]
fn no_memory(page_number: usize) -> IoError {
    IoError::Unsupported(format!("PDF page {page_number} needs more memory than is available"))
}

/// The CMYK pixels of one part of a page, gathered from the four films it is drawn as.
#[cfg(not(target_arch = "wasm32"))]
struct InkPixels {
    /// Each pixel's cyan, magenta, yellow and black, weighted by how much of the pixel is painted.
    inks: Vec<u8>,
    /// How much of each pixel is painted: the most any film has.
    alpha: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
impl InkPixels {
    /// Room for `pixels` pixels, or `None` when there isn't enough memory.
    fn new(pixels: usize) -> Option<Self> {
        let zeroed = |len: usize| {
            let mut v = Vec::new();
            v.try_reserve_exact(len).ok()?;
            v.resize(len, 0u8);
            Some(v)
        };
        Some(Self { inks: zeroed(pixels.checked_mul(4)?)?, alpha: zeroed(pixels)? })
    }

    /// Takes ink `k` from its film, premultiplied RGBA8 gray: what is painted and not white.
    fn add(&mut self, k: usize, film: &[u8]) {
        for ((inks, alpha), p) in self.inks.as_chunks_mut::<4>().0.iter_mut().zip(&mut self.alpha).zip(film.as_chunks::<4>().0.iter()) {
            inks[k] = p[3].saturating_sub(p[0]);
            *alpha = (*alpha).max(p[3]);
        }
    }

    /// Writes the pixels into `target` of `surface`, which holds straight alpha.
    fn write(&self, surface: &mut Surface, target: Rect, ctl: &Interrupt) -> Result<(), IoError> {
        const BAND_ROWS: usize = 256;
        let width = target.width() as usize;
        let mut data: Vec<f32> = Vec::with_capacity(width * BAND_ROWS * 5);
        let bands = self.inks.chunks(width * BAND_ROWS * 4).zip(self.alpha.chunks(width * BAND_ROWS));
        for (band, (inks, alpha)) in bands.enumerate() {
            ctl.check().map_err(|_| IoError::Cancelled)?;
            data.clear();
            data.extend(inks.as_chunks::<4>().0.iter().zip(alpha).flat_map(|(ink, &a)| {
                let straight = |v: u8| if a > 0 { (f32::from(v) / f32::from(a)).min(1.0) } else { 0.0 };
                [straight(ink[0]), straight(ink[1]), straight(ink[2]), straight(ink[3]), f32::from(a) / 255.0]
            }));
            let y = target.y0 + (band * BAND_ROWS) as i32;
            surface.write_region(Rect::from_xywh(target.x0, y, target.width(), (alpha.len() / width) as u32), &data);
        }
        Ok(())
    }
}

/// Renders one page, or one ink of it when `plate` is given, forwarding `ctl`'s cancellation to craft-pdf while it interprets content.
///
/// craft-pdf checks `InterpreterSettings::cancelled` between content operators, so a dense
/// vector page (CAD, maps) can be stopped part-way through. `Interrupt` is a borrowed callback
/// while the setting needs an owned flag, so a scoped watcher thread copies one into the other
/// every few milliseconds until the render returns.
#[cfg(not(target_arch = "wasm32"))]
fn render_page<'a>(
    page: &'a craft_pdf::syntax::page::Page<'a>,
    cache: &RenderCache<'a>,
    options: &raster::Options,
    plate: Option<Plate>,
    ctl: &Interrupt,
) -> Result<raster::Raster, raster::Error> {
    if ctl.cancelled() {
        return Err(raster::Error::Cancelled);
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let settings = InterpreterSettings { cancelled: Some(Arc::clone(&cancelled)), plate, ..InterpreterSettings::default() };
    std::thread::scope(|scope| {
        let flag = Arc::clone(&cancelled);
        let done = Arc::clone(&finished);
        let ctl = *ctl;
        scope.spawn(move || {
            while !done.load(Ordering::Relaxed) {
                if ctl.cancelled() {
                    flag.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let rendered = raster::render(page, cache, &settings, options);
        finished.store(true, Ordering::Relaxed);
        rendered
    })
}

/// How PDFs are opened: with no size limit of the importer's own. craft-pdf's default refuses
/// files past 512 MiB, which print-ready sheets with uncompressed-size images pass (user report
/// 2026-12-12). The file is in memory already by now (`photocraft_format::read` refuses one that
/// doesn't fit), and the reader's copy of it is reserved fallibly.
#[cfg(not(target_arch = "wasm32"))]
fn open_options() -> craft_pdf::OpenOptions {
    craft_pdf::OpenOptions { max_input_bytes: usize::MAX, ..craft_pdf::OpenOptions::default() }
}

/// The parts `[left, top, width, height]` a page of `width` x `height` pixels is drawn in, each
/// within the renderer's bounds: one for all but the largest pages.
#[cfg(not(target_arch = "wasm32"))]
fn tiles(width: u32, height: u32) -> Vec<[u32; 4]> {
    let across = width.div_ceil(raster::MAX_SIDE).max(1);
    let tile_width = width.div_ceil(across).max(1);
    let most_rows = (raster::MAX_PIXELS / u64::from(tile_width)).min(u64::from(raster::MAX_SIDE)) as u32;
    let tile_height = height.div_ceil(height.div_ceil(most_rows).max(1)).max(1);
    let mut parts = Vec::new();
    for top in (0..height).step_by(tile_height as usize) {
        for left in (0..width).step_by(tile_width as usize) {
            parts.push([left, top, tile_width.min(width - left), tile_height.min(height - top)]);
        }
    }
    parts
}

/// The artboard of a page: no colour of its own, so the page's transparency shows.
#[cfg(not(target_arch = "wasm32"))]
fn page_board(rect: Rect) -> Artboard {
    Artboard { background: ArtboardBackground::Transparent, ..Artboard::new(rect) }
}

/// One page's raster width or height in pixels at `dpi`, at least one.
#[cfg(not(target_arch = "wasm32"))]
fn page_pixels(points: f64, dpi: f64) -> u32 {
    (points * dpi / 72.0).round().max(1.0) as u32
}

/// A DPI not above `requested` that keeps every page inside the importer's side and
/// pixel bounds and the whole strip inside `max_union_pixels`. Rendering at that DPI keeps each
/// page's physical size unchanged; unreachable bounds report 1 DPI and the render call then fails
/// with a clear message.
#[cfg(not(target_arch = "wasm32"))]
fn effective_dpi(requested: f64, sizes: &[(f64, f64)], max_side: u64, max_page_pixels: u64, max_union_pixels: u64) -> f64 {
    let mut dpi = requested.clamp(1.0, 2400.0);
    loop {
        let mut union = 0u64;
        let mut fits = true;
        for &(width_pt, height_pt) in sizes {
            let width = u64::from(page_pixels(width_pt, dpi));
            let height = u64::from(page_pixels(height_pt, dpi));
            if width > max_side || height > max_side || width.saturating_mul(height) > max_page_pixels {
                fits = false;
                break;
            }
            union = union.saturating_add(width.saturating_mul(height));
        }
        if fits && union <= max_union_pixels {
            return dpi;
        }
        if dpi <= 1.0 {
            return 1.0;
        }
        // The strip's gaps contribute a constant width, so a geometric step converges without
        // needing a closed form per page.
        dpi = (dpi * 0.9).max(1.0);
    }
}

/// Maps a craft-pdf open failure to the importer's error.
#[cfg(not(target_arch = "wasm32"))]
fn open_error(error: craft_pdf::OpenError) -> IoError {
    use craft_pdf::OpenError;
    match error {
        OpenError::InputLimit { limit } => IoError::Unsupported(format!("PDF is larger than the {limit}-byte input limit")),
        OpenError::Allocation => IoError::Unsupported("PDF needs more memory than is available".into()),
        OpenError::BackendPanic => IoError::Unsupported("PDF reader failed on this file; it may be damaged".into()),
        OpenError::Load(error) => IoError::Unsupported(format!("PDF: {error:?}")),
    }
}

/// Maps a craft-pdf render failure to the importer's error.
#[cfg(not(target_arch = "wasm32"))]
fn render_error(page: usize, dpi: f64, error: raster::Error) -> IoError {
    use raster::Error;
    match error {
        Error::Cancelled => IoError::Cancelled,
        Error::OutputLimit => IoError::Unsupported(format!("PDF page {page} is too large at {dpi:.0} dpi; lower the import DPI")),
        Error::InvalidPage => IoError::Unsupported(format!("PDF page {page} has an empty or invalid page box")),
        Error::Allocation => IoError::Unsupported(format!("PDF page {page} needs more memory than is available")),
        Error::BackendPanic => IoError::Unsupported(format!("PDF renderer failed on page {page}; it may be damaged")),
        Error::InvalidOptions | Error::BufferLength => IoError::Unsupported(format!("PDF page {page} could not be rendered")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use lopdf::{Document as PdfDocument, Object, Stream, dictionary};

    use super::*;

    /// A one-page PDF whose content stream is `operators` short strokes: rendering costs time
    /// per operator, not per pixel.
    fn dense_operator_pdf(operators: usize) -> Result<Vec<u8>, lopdf::Error> {
        let mut pdf = PdfDocument::with_version("1.5");
        let pages_id = pdf.new_object_id();
        let mut content = String::with_capacity(operators.saturating_mul(24));
        content.push_str("0 0 1 RG 0.5 w\n");
        for i in 0..operators {
            let x = (i % 200) as f32 * 0.5;
            let y = ((i / 200) % 100) as f32 * 0.5;
            content.push_str(&format!("{x:.1} {y:.1} m {:.1} {y:.1} l S\n", x + 0.4));
        }
        let content_id = pdf.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let page_id = pdf.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(200.0), Object::Real(100.0)]),
            "Contents" => content_id,
            "Resources" => dictionary! {},
        });
        pdf.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => Object::Array(vec![Object::Reference(page_id)]),
                "Count" => 1,
            }),
        );
        let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        pdf.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        pdf.save_to(&mut bytes)?;
        Ok(bytes)
    }

    /// craft-pdf refuses files past 512 MiB by default; print sheets are larger (user report
    /// 2026-12-12).
    #[test]
    fn files_past_the_readers_default_size_are_accepted() {
        let size = craft_pdf::MAX_INPUT_BYTES.saturating_mul(2);
        assert!(craft_pdf::check_input_size(size).is_err(), "the reader's own default refuses it");
        assert!(craft_pdf::check_input_size_with(size, &open_options()).is_ok());
    }

    #[test]
    fn tiles_cover_the_page_once_within_the_renderer_bounds() {
        assert_eq!(tiles(8192, 5000), [[0, 0, 8192, 5000]], "a page within the bounds is one part");
        for (width, height) in [(8268, 5906), (5906, 8268), (8192, 8192), (30_000, 6_000), (14_000, 14_000), (1, 30_000)] {
            let parts = tiles(width, height);
            assert!(parts.iter().all(|&[_, _, w, h]| w > 0 && h > 0 && w <= raster::MAX_SIDE && h <= raster::MAX_SIDE && u64::from(w) * u64::from(h) <= raster::MAX_PIXELS), "{parts:?}");
            assert_eq!(parts.iter().map(|&[_, _, w, h]| u64::from(w) * u64::from(h)).sum::<u64>(), u64::from(width) * u64::from(height), "{parts:?}");
        }
    }

    /// Parts drawn at their offsets meet without a seam: the same pixels as the whole page.
    #[test]
    fn a_page_drawn_in_parts_matches_the_whole_page() {
        let pdf = dense_operator_pdf(4_000).expect("writing the PDF");
        let document = craft_pdf::open_slice_with_options(&pdf, None, &open_options()).expect("the PDF opens");
        let page = &document.pages()[0];
        let draw = |[left, top, w, h]: [u32; 4]| {
            let options = raster::Options { scale: [4.17; 2], size: Some([w, h]), offset: [left as f32, top as f32], background: [0; 4], color_replacement: None };
            render_page(page, &RenderCache::new(), &options, None, &Interrupt::NONE).expect("rendering").bytes().to_vec()
        };
        let whole = draw([0, 0, 834, 417]);
        assert!(whole.iter().any(|&v| v > 0), "the page has something on it");
        for [left, top, w, h] in [[0, 0, 133, 300], [133, 0, 701, 300], [0, 300, 133, 117], [133, 300, 701, 117]] {
            let part = draw([left, top, w, h]);
            for y in 0..h {
                let at = (((top + y) * 834 + left) * 4) as usize;
                let row = (y * w * 4) as usize;
                let n = (w * 4) as usize;
                let apart = whole[at..at + n].iter().zip(&part[row..row + n]).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
                assert!(apart <= 2, "row {y} of the part at {left},{top} differs by {apart}");
            }
        }
    }

    /// Hundreds of thousands of path operators take far longer than the watcher's polling
    /// interval, so the interrupt lands mid-render and the page reports Cancelled. A million
    /// strokes leaves a wide margin even on a fast, optimised test build.
    #[test]
    fn a_dense_page_stops_when_the_interrupt_fires_mid_render() {
        let pdf = dense_operator_pdf(1_000_000).expect("writing the dense PDF");
        let document = craft_pdf::open_slice_with_options(&pdf, None, &craft_pdf::OpenOptions::default()).expect("the dense PDF opens");
        let cache = RenderCache::new();
        let options =
            raster::Options { scale: [1.0, 1.0], size: Some([200, 100]), offset: [0.0, 0.0], background: [255, 255, 255, 255], color_replacement: None };
        let polls = AtomicUsize::new(0);
        // `render_page` checks once before spawning; the watcher then polls every 5 ms. Ten
        // polls put the cancellation about 45 ms into a render that takes much longer.
        let cancel = || polls.fetch_add(1, Ordering::SeqCst) >= 9;
        let ctl = Interrupt::cancel_only(&cancel);
        let error = match render_page(&document.pages()[0], &cache, &options, None, &ctl) {
            Err(error) => error,
            Ok(_) => panic!("the dense page rendered to completion before the interrupt fired"),
        };
        assert!(matches!(render_error(1, 72.0, error), IoError::Cancelled), "the render error maps to Cancelled");
        assert!(polls.load(Ordering::SeqCst) >= 10, "the watcher must keep polling the interrupt");
    }
}
