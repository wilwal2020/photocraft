use super::composite::composite_stack_at;
use super::content::RENDER_TILE;
use super::ctx::{Ctx, RenderVectorMasks, prepare_effects, prepare_tones};
use super::prefix::{PrefixCache, Prepared};
use super::{Buffer, Document, Layer, Rect, Surface, adjust, advanced, cmyk, multichannel, native, native_lab, pattern, psblend};

/// Every layer the compositor draws, groups before their children: hidden layers and everything
/// inside hidden groups are left out.
pub(crate) fn visible_layers(layers: &[Layer]) -> Vec<&Layer> {
    fn rec<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
        for l in layers.iter().filter(|l| l.visible) {
            out.push(l);
            if let Some(children) = l.children() {
                rec(children, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(layers, &mut out);
    out
}

/// Composite the whole document over `rect`, in parallel 256² tiles on
/// native targets (single-threaded on wasm).
pub fn render(doc: &Document, rect: Rect) -> Buffer {
    render_tiled(doc, rect, RENDER_TILE)
}

/// Most pixels one [`render`] call will produce (2^30, a 16 GiB buffer; 32768² px). Larger rects
/// (a hostile canvas size is up to 300000 px a side) return an empty buffer instead of aborting
/// on allocation; callers wanting more render in pieces.
pub const MAX_RENDER_PIXELS: u64 = 1 << 30;

/// [`render`] with an explicit tile size (tests check tile independence).
pub fn render_tiled(doc: &Document, rect: Rect, tile: i32) -> Buffer {
    let patterns = pattern::PreparedPatterns::new(&doc.patterns, pattern::PREPARED_PATTERN_BYTES).in_mode(doc.pixel_format().mode);
    let cx = Ctx::for_doc(doc, &patterns);
    render_tiled_with(doc, rect, tile, &cx)
}

pub(crate) fn render_tiled_with(doc: &Document, rect: Rect, tile: i32, cx: &Ctx) -> Buffer {
    render_tiled_cached(doc, rect, tile, cx, None)
}

/// [`render`] through a [`PrefixCache`]: the tiles resume from the composite of the lowest root
/// layers the cache holds for them, unchanged since its last render, and keep it for the next.
/// The pixels are the ones [`render`] gives.
pub fn render_cached(doc: &Document, rect: Rect, cache: &PrefixCache) -> Buffer {
    let patterns = pattern::PreparedPatterns::new(&doc.patterns, pattern::PREPARED_PATTERN_BYTES).in_mode(doc.pixel_format().mode);
    let cx = Ctx::for_doc(doc, &patterns);
    render_tiled_cached(doc, rect, RENDER_TILE, &cx, Some(cache))
}

/// `doc` over `r`, what tile `t` draws (`t` and its apron): its backdrop and the root stack,
/// through `prefix` (the cache and the root layer index this render captures at) when given.
fn render_tile(doc: &Document, t: Rect, r: Rect, cx: &Ctx, prefix: Option<(&PrefixCache, Prepared)>) -> Buffer {
    let Some((cache, p)) = prefix else {
        let mut b = multichannel::backdrop(doc, r);
        composite_stack_at(&doc.layers, &mut b, cx, advanced::Scope::ROOT);
        return b;
    };
    // The highest composite cached for the tile: the root stack below `from` is unchanged.
    let at = p.at;
    let (mut b, from) = match cache.lookup(r, p) {
        Some((from, buf)) if from <= doc.layers.len() => ((*buf).clone(), from),
        _ => (multichannel::backdrop(doc, r), 0),
    };
    if from < at {
        composite_stack_at(&doc.layers[from..at], &mut b, cx, advanced::Scope::ROOT);
        if on_grid(doc, t) {
            cache.store(r, p, &b);
        }
    }
    composite_stack_at(&doc.layers[from.max(at)..], &mut b, cx, advanced::Scope::ROOT);
    b
}

/// Whether `t` is a whole tile of the [`RENDER_TILE`] grid, cut at the document's edge: the
/// tiles a full refresh or a background redraw block draws. Others (a brush stroke's damage)
/// would never hit again, and only fill the cache.
fn on_grid(doc: &Document, t: Rect) -> bool {
    let (w, h) = (doc.size.width as i32, doc.size.height as i32);
    let edge = |v: i32, end: i32| v.rem_euclid(RENDER_TILE) == 0 || v == end;
    t.x0.rem_euclid(RENDER_TILE) == 0 && t.y0.rem_euclid(RENDER_TILE) == 0 && edge(t.x1, w) && edge(t.y1, h)
}

/// The end of the `tile` grid cell that starts at or holds `v`.
fn next_cut(v: i32, tile: i32) -> i32 {
    v.div_euclid(tile).saturating_mul(tile).saturating_add(tile)
}

/// The tiles of `rect`'s rows `y0..y1`, left to right, cut on the document's `tile` grid.
fn row_tiles(rect: Rect, tile: i32, y0: i32, y1: i32) -> Vec<Rect> {
    let mut v = Vec::new();
    let mut x = rect.x0;
    while x < rect.x1 {
        let x1 = next_cut(x, tile).min(rect.x1);
        v.push(Rect::new(x, y0, x1, y1));
        x = x1;
    }
    v
}

/// The tiles a render of `rect` draws, row by row.
fn tile_rects(rect: Rect, tile: i32) -> Vec<Rect> {
    let mut out = Vec::new();
    let mut y = rect.y0;
    while y < rect.y1 {
        let y1 = next_cut(y, tile).min(rect.y1);
        out.extend(row_tiles(rect, tile, y, y1));
        y = y1;
    }
    out
}

fn render_tiled_cached(doc: &Document, rect: Rect, tile: i32, cx: &Ctx, cache: Option<&PrefixCache>) -> Buffer {
    let tile = tile.max(1);
    // Lab documents mix Normal blending in CIELAB, as Photoshop does (psblend::LAB_MIX); 32-bit
    // documents don't clip Add / Divide or Hue / Saturation / Color / Luminosity at 1 (psblend::HDR).
    let lab = doc.mode == photocraft_color::ColorMode::Lab;
    let hdr = doc.depth == photocraft_color::SampleType::F32;
    // CMYK layers are read through the document's own CMYK profile (thread-local scope).
    let cmyk = cmyk_space(doc);
    let cmyk = cmyk.as_ref();
    if rect.is_empty() {
        return Buffer::transparent(rect);
    }
    // Refuse rects too large to hold: an empty buffer, not an allocation failure.
    if u64::from(rect.width()) * u64::from(rect.height()) > MAX_RENDER_PIXELS {
        return Buffer::transparent(Rect::EMPTY);
    }
    // A CMYK stack with adjustment layers the inks carry exactly composites on its inks.
    if let Some(buf) = native::render_cmyk(doc, rect, tile) {
        return buf;
    }
    // A Lab stack with adjustment layers that work on L, a and b composites on its stored values.
    if let Some(buf) = native_lab::render_lab(doc, rect, tile) {
        return buf;
    }
    // Chromatic Aberration reads around each pixel: every tile composites over the pixels within
    // its reach too and keeps its middle, so tiles agree at their seams.
    let apron = adjust::chromatic::stack_reach(&doc.layers);
    cx.set_fx_clip(rect.inflate(apron));
    let prefix = cache.and_then(|c| c.prepare(doc, apron).map(|p| (c, p)));
    let run = |t: Rect| {
        photocraft_color::convert::with_cmyk_space(cmyk, || with_apron(t, apron, |r| in_blend_space(lab, hdr, || render_tile(doc, t, r, cx, prefix))))
    };
    if i64::from(rect.width()) <= i64::from(tile) && i64::from(rect.height()) <= i64::from(tile) {
        return run(rect);
    }
    // Effect maps are built once, here, before any tile needs them (#276): only those of the
    // layers above the cached composite when it covers every tile.
    let covered = |&(c, p): &(&PrefixCache, Prepared)| c.covers(tile_rects(rect, tile).into_iter().map(|t| t.inflate(apron)), p);
    let skip = prefix.filter(covered).map_or(0, |(_, p)| p.at);
    prepare_effects(&doc.layers[skip..], rect.inflate(apron), cx, |f| {
        photocraft_color::convert::with_cmyk_space(cmyk, || in_blend_space(lab, hdr, f));
    });
    // Tiles are written straight into the output, one row of tiles (a band) at a time, so the
    // peak is the output plus the tiles in flight, not a second full-size copy. Bands and tiles
    // are cut on the document's `tile` grid, whatever `rect`'s origin: a rect off the grid (a
    // merge grown by a layer effect's reach) put every render tile across four of the layers'
    // stored tiles, so no mask skip applied (user report: Merge Layers 0.2 s → 0.75 s).
    let w = rect.width() as usize;
    let mut out = Buffer::transparent(rect);
    let band_tiles = |y0: i32, y1: i32| row_tiles(rect, tile, y0, y1);
    let put = |band: &mut [[f32; 4]], y0: i32, part: &Buffer| {
        let pw = part.rect.width() as usize;
        for (row, src) in part.px.chunks_exact(pw).enumerate() {
            let o = ((part.rect.y0 - y0) as usize + row) * w + (part.rect.x0 - rect.x0) as usize;
            band[o..o + pw].copy_from_slice(src);
        }
    };
    // The output split into its bands: (rows, first row, end row).
    let mut bands: Vec<(&mut [[f32; 4]], i32, i32)> = Vec::new();
    let mut rest = out.px.as_mut_slice();
    let mut y = rect.y0;
    while y < rect.y1 {
        let y1 = next_cut(y, tile).min(rect.y1);
        let (band, tail) = std::mem::take(&mut rest).split_at_mut(w * (y1 - y) as usize);
        bands.push((band, y, y1));
        rest = tail;
        y = y1;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        if bands.len() >= 2 * rayon::current_num_threads() {
            // Enough bands to keep every core busy: one band per task, its tiles in turn.
            bands.par_iter_mut().for_each(|(band, y0, y1)| {
                for t in band_tiles(*y0, *y1) {
                    put(band, *y0, &run(t));
                }
            });
        } else {
            // Few, wide bands: the tiles of each band in parallel, and the bands too, so a band's
            // slowest tile doesn't leave the other cores idle until the next band starts. Each
            // tile is written as soon as it is done, so only the tiles in flight are held.
            bands.par_iter_mut().for_each(|(band, y0, y1)| {
                let band = std::sync::Mutex::new(&mut **band);
                band_tiles(*y0, *y1).into_par_iter().for_each(|t| {
                    let part = run(t);
                    let mut band = band.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    put(&mut band, *y0, &part);
                });
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    for (band, y0, y1) in &mut bands {
        for t in band_tiles(*y0, *y1) {
            put(band, *y0, &run(t));
        }
    }
    drop(bands);
    out
}

/// `render(rect.inflate(apron))` cropped back to `rect`: the composite of `rect` when something
/// in it reads up to `apron` pixels around (Chromatic Aberration, [`adjust::chromatic::stack_reach`]).
/// Just `render(rect)` without an apron.
pub(crate) fn with_apron(rect: Rect, apron: i32, render: impl FnOnce(Rect) -> Buffer) -> Buffer {
    if apron <= 0 || rect.is_empty() {
        return render(rect);
    }
    let padded = rect.inflate(apron);
    // A padded rect too large to hold renders unpadded rather than not at all.
    if u64::from(padded.width()) * u64::from(padded.height()) > MAX_RENDER_PIXELS {
        return render(rect);
    }
    let big = render(padded);
    if big.rect != padded {
        return big;
    }
    let mut out = Buffer::transparent(rect);
    let (w, pw) = (rect.width() as usize, padded.width() as usize);
    let (dx, dy) = ((rect.x0 - padded.x0) as usize, (rect.y0 - padded.y0) as usize);
    for (row, dst) in out.px.chunks_exact_mut(w).enumerate() {
        let start = (dy + row) * pw + dx;
        if let Some(src) = big.px.get(start..start + w) {
            dst.copy_from_slice(src);
        }
    }
    out
}

/// Runs `f` with this thread's document blend flags set ([`psblend::LAB_MIX`], [`psblend::HDR`]),
/// then restores the values they had (also on unwind): a nested rayon job can run another tile
/// on this thread mid-composite, and clearing the flags there broke the outer tile (#1112).
pub(crate) fn in_blend_space<R>(lab: bool, hdr: bool, f: impl FnOnce() -> R) -> R {
    psblend::with_lab_mix(lab, || psblend::with_hdr(hdr, f))
}

/// The document's own CMYK profile for reading its CMYK pixels (`None`: not a CMYK document,
/// untagged, or the built-in coated CMYK). Enter it with `photocraft_color::convert::with_cmyk_space`
/// around code that converts the document's CMYK pixels or colours to RGB.
pub fn cmyk_space(doc: &Document) -> Option<std::sync::Arc<photocraft_color::convert::CmykSpace>> {
    if doc.mode != photocraft_color::ColorMode::Cmyk {
        return None;
    }
    photocraft_color::convert::CmykSpace::for_profile(doc.icc_profile.as_ref())
}

/// Pixels per band of [`render_bands`] (a 14000 px wide band is ~600 rows, ~130 MB of f32).
pub const BAND_PIXELS: u64 = 8 << 20;

/// Composite `rect` in horizontal bands, top to bottom, handing each band to `sink` (tiles inside
/// a band render in parallel). Peak memory is one band instead of the whole composite, so huge
/// documents can be exported or displayed without a full-size float copy. `band_rows` of 0 picks
/// about [`BAND_PIXELS`] per band; bands are whole multiples of [`RENDER_TILE`] rows.
pub fn render_bands<E>(doc: &Document, rect: Rect, band_rows: i32, sink: impl FnMut(Buffer) -> Result<(), E>) -> Result<(), E> {
    render_bands_with(doc, rect, band_rows, None, sink)
}

/// [`render_bands`] through a [`PrefixCache`] (see [`render_cached`]).
pub fn render_bands_cached<E>(doc: &Document, rect: Rect, band_rows: i32, cache: &PrefixCache, sink: impl FnMut(Buffer) -> Result<(), E>) -> Result<(), E> {
    render_bands_with(doc, rect, band_rows, Some(cache), sink)
}

fn render_bands_with<E>(
    doc: &Document,
    rect: Rect,
    band_rows: i32,
    cache: Option<&PrefixCache>,
    mut sink: impl FnMut(Buffer) -> Result<(), E>,
) -> Result<(), E> {
    if rect.is_empty() {
        return Ok(());
    }
    // Keep prepared pixels and compiled vector masks across bands without retaining any rendered band.
    let patterns = pattern::PreparedPatterns::new(&doc.patterns, pattern::PREPARED_PATTERN_BYTES).in_mode(doc.pixel_format().mode);
    let cx = Ctx::for_doc(doc, &patterns);
    let rows = band_rows_for(rect.width(), band_rows);
    let mut y = rect.y0;
    while y < rect.y1 {
        // On the tile grid, as `render_tiled_with` cuts its tiles.
        let y1 = y.div_euclid(RENDER_TILE).saturating_mul(RENDER_TILE).saturating_add(rows).min(rect.y1);
        sink(render_tiled_cached(doc, Rect::new(rect.x0, y, rect.x1, y1), RENDER_TILE, &cx, cache))?;
        y = y1;
    }
    Ok(())
}

/// Band height for [`render_bands`]: `requested` rounded up to whole tiles, or ~[`BAND_PIXELS`].
pub fn band_rows_for(width: u32, requested: i32) -> i32 {
    let want = if requested > 0 { i64::from(requested) } else { (BAND_PIXELS / u64::from(width.max(1))) as i64 };
    let tiles = (want + i64::from(RENDER_TILE) - 1) / i64::from(RENDER_TILE);
    (tiles.clamp(1, 1 << 16) * i64::from(RENDER_TILE)) as i32
}

/// The document's composite as a pixel surface in `fmt` (straight RGBA converted to its model
/// and depth), optionally flattened over an opaque `background`; rendered and written in bands,
/// so no full-size float composite is held. Tiles equal to the default pixel are pruned.
///
/// Fully transparent pixels are written as the default pixel. Converting transparent black
/// leaves colour behind in CMYK (K = 100%) and Lab (neutral a/b = 0.5), and those pixels would
/// otherwise count as content: the result would span the whole canvas.
///
/// A CMYK document flattened to CMYK is composited in its ink values instead, so flattening
/// doesn't round-trip its pixels through RGB: plain Normal layers by [`native::flatten_cmyk`]
/// (#3778), and masks, groups, clipping, other blend modes and the other layer kinds by [`cmyk`]
/// where its layers mix on their inks (#2220). Otherwise the composite goes back to CMYK through
/// the document's own profile, the one its layers were read through. A Lab document of plain
/// layers is composited in its L, a and b ([`native_lab::flatten_lab`]).
pub fn flatten_to_surface(doc: &Document, fmt: photocraft_color::PixelFormat, background: Option<[f32; 3]>) -> Surface {
    composite_to_surface(doc, doc.bounds(), fmt, background)
}

/// [`flatten_to_surface`] over `rect` only (the rest of the surface stays empty).
pub fn composite_to_surface(doc: &Document, rect: Rect, fmt: photocraft_color::PixelFormat, background: Option<[f32; 3]>) -> Surface {
    let paper = background.is_some_and(|bg| bg == [1.0; 3]);
    if (background.is_none() || paper)
        && let Some(s) = native::flatten_cmyk(doc, rect, fmt, paper)
    {
        return s;
    }
    if (background.is_none() || paper)
        && let Some(s) = native_lab::flatten_lab(doc, rect, fmt, paper)
    {
        return s;
    }
    let space = cmyk_space(doc);
    let to_cmyk = fmt.mode == photocraft_color::ColorMode::Cmyk && doc.mode == photocraft_color::ColorMode::Cmyk;
    if to_cmyk && cmyk::renders_inks(doc) {
        return composite_inks_to_surface(doc, rect, fmt, background, space.as_ref());
    }
    // The composite separates back to CMYK through the document's own profile, the one its
    // pixels were read through.
    let mut s = Surface::new(fmt);
    let n = fmt.channels();
    let empty = s.default_pixel();
    let mut data: Vec<f32> = Vec::new();
    let _ = render_bands(doc, rect, 0, |band| -> Result<(), ()> {
        let band = match background {
            Some(bg) => band.over_background(bg),
            None => band,
        };
        data.clear();
        data.resize(band.px.len() * n, 0.0);
        let convert = |px: &[[f32; 4]], data: &mut [f32]| {
            photocraft_color::convert::with_cmyk_space(space.as_ref(), || {
                for (p, out) in px.iter().zip(data.chunks_exact_mut(n)) {
                    if fmt.alpha && (p[3] <= 0.0 || p[3].is_nan()) && empty.len() == n {
                        out.copy_from_slice(&empty);
                    } else {
                        photocraft_raster::from_rgba_into(&fmt, *p, out);
                    }
                }
            });
        };
        // On every core off wasm: one core took 0.7 s of a 6486 × 7000 Merge Visible.
        #[cfg(not(target_arch = "wasm32"))]
        {
            use rayon::prelude::*;
            const CHUNK: usize = 16 * 1024;
            band.px.par_chunks(CHUNK).zip(data.par_chunks_mut(CHUNK * n)).for_each(|(px, data)| convert(px, data));
        }
        #[cfg(target_arch = "wasm32")]
        convert(&band.px, &mut data);
        s.write_region_par(band.rect, &data);
        Ok(())
    });
    s.prune();
    s
}

/// One CMYK pixel's output channels into `data`: its inks (over `paper` when given) and alpha.
fn push_ink_pixel(data: &mut Vec<f32>, p: &[f32; 5], paper: Option<[f32; 4]>, fmt: photocraft_color::PixelFormat, empty: &[f32]) {
    if paper.is_none() && fmt.alpha && (p[4] <= 0.0 || p[4].is_nan()) && empty.len() == fmt.channels() {
        data.extend_from_slice(empty);
        return;
    }
    // Over the paper (fully covered pixels keep their inks exactly), or straight.
    let ink = |c: usize| match paper {
        Some(bg) if p[4] < 1.0 => p[c] * p[4] + bg[c] * (1.0 - p[4]),
        _ => p[c],
    };
    data.extend((0..4).map(ink));
    if fmt.alpha {
        data.push(if paper.is_some() { 1.0 } else { p[4] });
    }
}

/// [`composite_to_surface`] for a CMYK document flattened to CMYK, composited in its inks.
fn composite_inks_to_surface(
    doc: &Document,
    rect: Rect,
    fmt: photocraft_color::PixelFormat,
    background: Option<[f32; 3]>,
    space: Option<&std::sync::Arc<photocraft_color::convert::CmykSpace>>,
) -> Surface {
    let mut s = Surface::new(fmt);
    let n = fmt.channels();
    let empty = s.default_pixel();
    let mut data = Vec::new();
    // White paper is no ink; another background colour goes through the profile.
    let paper = background
        .map(|bg| if bg == [1.0; 3] { [0.0; 4] } else { photocraft_color::convert::with_cmyk_space(space, || photocraft_color::convert::rgb_to_cmyk(bg)) });
    let _ = cmyk::render_cmyk_bands(doc, rect, 0, |band| -> Result<(), ()> {
        data.clear();
        data.reserve(band.px.len() * n);
        for p in &band.px {
            push_ink_pixel(&mut data, p, paper, fmt, &empty);
        }
        s.write_region(band.rect, &data);
        Ok(())
    });
    s.prune();
    s
}

/// Composite the full canvas.
pub fn flatten(doc: &Document) -> Buffer {
    render(doc, doc.bounds())
}

/// Render an arbitrary subset: a single layer (e.g. for thumbnails), isolated.
/// Rects past [`MAX_RENDER_PIXELS`] give an empty buffer.
pub fn render_layer(layer: &Layer, rect: Rect) -> Buffer {
    if u64::from(rect.width()) * u64::from(rect.height()) > MAX_RENDER_PIXELS {
        return Buffer::transparent(Rect::EMPTY);
    }
    let patterns = pattern::PreparedPatterns::new(&[], pattern::PREPARED_PATTERN_BYTES);
    let apron = adjust::chromatic::stack_reach(std::slice::from_ref(layer));
    with_apron(rect, apron, |r| render_layer_bare(layer, r, rect, &patterns))
}

/// [`render_layer`] over `r`, without an apron; `canvas` is the rect asked for.
fn render_layer_bare(layer: &Layer, r: Rect, canvas: Rect, patterns: &pattern::PreparedPatterns) -> Buffer {
    let mut buf = Buffer::transparent(r);
    composite_stack_at(
        std::slice::from_ref(layer),
        &mut buf,
        &Ctx {
            canvas,
            transfer: adjust::Transfer::Srgb,
            light: photocraft_doc::GlobalLight::default(),
            patterns,
            mode: photocraft_color::ColorMode::Rgb,
            depth: photocraft_color::SampleType::F32,
            vector_masks: RenderVectorMasks::default(),
            fx_maps: Default::default(),
            fx_clip: Default::default(),
            fx_over_budget: false,
            tone_luts: prepare_tones(std::slice::from_ref(layer), 0),
            doc: None,
            layer_keys: Default::default(),
        },
        advanced::Scope::ROOT,
    );
    buf
}

/// [`render_layer`] in `doc`'s context: the layer alone over `rect`, with the document's patterns,
/// Global Light, colour mode, depth and canvas (fill layers and gradients are laid out on it), as
/// the canvas composites it. Bakes (Scripts › Flatten All Layer Effects) render through this so
/// the pixels match what was on screen (#5719). Rects past [`MAX_RENDER_PIXELS`] give an empty
/// buffer.
pub fn render_layer_in(doc: &Document, layer: &Layer, rect: Rect) -> Buffer {
    if rect.is_empty() {
        return Buffer::transparent(rect);
    }
    if u64::from(rect.width()) * u64::from(rect.height()) > MAX_RENDER_PIXELS {
        return Buffer::transparent(Rect::EMPTY);
    }
    let patterns = pattern::PreparedPatterns::new(&doc.patterns, pattern::PREPARED_PATTERN_BYTES).in_mode(doc.pixel_format().mode);
    // A lone layer: a deep knockout reveals transparency, not the document's Background.
    let cx = Ctx { doc: None, ..Ctx::for_doc(doc, &patterns) };
    let lab = doc.mode == photocraft_color::ColorMode::Lab;
    let hdr = doc.depth == photocraft_color::SampleType::F32;
    let cmyk = cmyk_space(doc);
    let apron = adjust::chromatic::stack_reach(std::slice::from_ref(layer));
    photocraft_color::convert::with_cmyk_space(cmyk.as_ref(), || {
        with_apron(rect, apron, |r| {
            let mut buf = Buffer::transparent(r);
            in_blend_space(lab, hdr, || composite_stack_at(std::slice::from_ref(layer), &mut buf, &cx, advanced::Scope::ROOT));
            buf
        })
    })
}

/// Composite in bounded bands, retaining native colour-model paths, with cancellation.
pub fn composite_to_surface_with_interrupt(
    doc: &Document,
    rect: Rect,
    fmt: photocraft_color::PixelFormat,
    background: Option<[f32; 3]>,
    ctl: &photocraft_raster::Interrupt,
) -> Result<Surface, photocraft_raster::Cancelled> {
    ctl.check()?;
    let mut out = Surface::new(fmt);
    let rows = band_rows_for(rect.width(), 64);
    let mut y = rect.y0;
    while y < rect.y1 {
        ctl.check()?;
        let end = y.saturating_add(rows).min(rect.y1);
        let band = Rect::new(rect.x0, y, rect.x1, end);
        let part = composite_to_surface(doc, band, fmt, background);
        ctl.check()?;
        let mut pixels = Vec::new();
        part.read_region_into(band, &mut pixels);
        out.write_region(band, &pixels);
        y = end;
    }
    out.prune();
    Ok(out)
}
