use super::display::{canvas_display, display_image};
use super::drag::Drag;
use super::textures::{canvas_texture_options, shown_as_document};
use super::view_xform::ViewXform;
use super::{Color32, DRect, PhotocraftApp, Pos2, Stroke, Tool, json, pos2};

pub(crate) struct ClonePreviewCache {
    pub(super) key: String,
    /// The brush a clipped overlay took its coverage from: a hardness or tip change redraws it.
    pub(super) brush: Option<photocraft_paint::BrushSettings>,
    /// The document area the texture covers.
    pub(super) rect: DRect,
    pub(super) texture: egui::TextureHandle,
}

/// The most document pixels one dab's coverage is rendered over for the overlay: a 1000 px brush,
/// the largest the overlay draws, at hardness 0 reaches about 1.73 × its radius (`tip_reach`).
const CLONE_PREVIEW_MAX_PIXELS: u64 = 1800 * 1800;

/// The largest side `retouch_cmds::clone_preview_periodic` samples, for the overlay's area and for
/// the source area it reads (`Mapping::source_rect`: the overlay's, mapped, with a 2 px apron).
const CLONE_PREVIEW_MAX_SIDE: u32 = 1024;

/// The coverage of one dab of `brush` at `at`, as the brush engine paints it with opacity and flow
/// at full: its tip, angle, roundness and hardness (a soft tip reaches past its radius). The area
/// it covers and its `width × height` coverage values in 0..1. A very large soft tip, or a source
/// the Clone Source panel scales down (which reads a larger area than it covers), is cropped
/// around `at` to the sampling budget, keeping the middle of the dab.
fn clone_dab_coverage(
    brush: &photocraft_paint::BrushSettings,
    at: [f64; 2],
    map: &photocraft_engine::presets::clone_source::Mapping,
) -> Option<(DRect, Vec<f32>)> {
    let brush = photocraft_paint::BrushSettings { opacity: 1.0, flow: 1.0, erase: false, ..brush.clone() };
    let stroke = photocraft_paint::Stroke { brush, points: vec![photocraft_paint::StrokePoint::new(at[0], at[1], 1.0)] };
    let (rect, cov) = photocraft_paint::retouch::stroke_coverage_within(&stroke, CLONE_PREVIEW_MAX_PIXELS)?;
    let fits = |r: DRect| r.width() <= CLONE_PREVIEW_MAX_SIDE && r.height() <= CLONE_PREVIEW_MAX_SIDE;
    let (cx, cy) = (at[0].floor() as i32, at[1].floor() as i32);
    let around = |half: i32| rect.intersect(&DRect::new(cx.saturating_sub(half), cy.saturating_sub(half), cx.saturating_add(half), cy.saturating_add(half)));
    // The source area scales with the overlay's: shrink by what overflows, a few times for the
    // apron's rounding.
    let mut half = i32::try_from((CLONE_PREVIEW_MAX_SIDE - 4) / 2).unwrap_or(510);
    let mut window = around(half);
    for _ in 0..8 {
        let src = map.source_rect(window);
        if fits(window) && fits(src) {
            break;
        }
        let over = f64::from(src.width().max(src.height())) / f64::from(CLONE_PREVIEW_MAX_SIDE - 4);
        half = ((f64::from(half) / over.max(1.0)).floor() as i32).saturating_sub(2).max(1);
        window = around(half);
    }
    if window.is_empty() || !fits(window) || !fits(map.source_rect(window)) {
        return None;
    }
    if window == rect {
        return Some((rect, cov));
    }
    let stride = rect.width() as usize;
    let mut cropped = Vec::with_capacity(window.width() as usize * window.height() as usize);
    for y in window.y0..window.y1 {
        let row = (y - rect.y0) as usize * stride;
        let from = row + (window.x0 - rect.x0) as usize;
        cropped.extend_from_slice(cov.get(from..from + window.width() as usize)?);
    }
    Some((window, cropped))
}

/// A transient source image beneath the brush outline; never part of the document render. The
/// Clone Source panel drives the Clone Stamp and the Healing Brush alike, so both show it.
pub(super) fn draw_clone_preview(app: &mut PhotocraftApp, painter: &egui::Painter, xf: &ViewXform, at: [f64; 2], output: Option<u32>) {
    use photocraft_engine::presets::clone_source::{Mapping, overlay_blend, transform_matrix};
    let overlay = app.session.presets.clone.overlay.clone();
    let tool = app.ui.tool;
    if !matches!(tool, Tool::CloneStamp | Tool::Healing) || !overlay.show || (overlay.auto_hide && app.drag.is_some()) {
        return;
    }
    let slot = app.session.presets.clone.active().clone();
    let Some(source) = slot.source else { return };
    let radius = f64::from(app.session.tools.brush.size) / 2.0;
    if !radius.is_finite() || radius <= 0.0 || radius > 500.0 || !at.iter().all(|v| v.is_finite() && v.abs() < 1_000_000.0) {
        return;
    }
    // View › Pattern Preview repeats the source for the Clone Stamp only (`paint.cloneStamp`'s
    // `wrap`); the Healing Brush samples it as it is.
    let wrap = tool == Tool::CloneStamp && app.ui.view.pattern_preview;
    let stroke_start = app.drag.as_ref().map(|d| d.start);
    let anchor = if app.ui.tool_options.clone_aligned { slot.anchor.or(stroke_start) } else { stroke_start }.unwrap_or(at);
    let map =
        Mapping { source: (source[0], source[1]), anchor: (anchor[0], anchor[1]), m: transform_matrix(slot.scale, slot.rotation, slot.flip_h, slot.flip_v) };
    let Some(st) = app.session.active() else { return };
    let (display, display_key) = canvas_display(app, &st.doc, output);
    let key = format!(
        "{:?}:{}:{:?}:{:?}:{map:?}:{}:{}:{}:{}:{wrap}:{}:{}",
        st.doc.id,
        st.revision,
        st.active_layer,
        at.map(f64::to_bits),
        app.ui.tool_options.clone_sample,
        display_key,
        overlay.invert,
        overlay.blend,
        overlay.clipped,
        radius.to_bits()
    );
    let brush = overlay.clipped.then_some(&app.session.tools.brush);
    if app.clone_preview.as_ref().is_none_or(|c| c.key != key || c.brush.as_ref() != brush) {
        // Clipped (Photoshop's default): the dab the tool paints here, so a soft brush previews
        // soft and a shaped tip keeps its outline. Unclipped: the brush's whole square.
        let (rect, coverage) = match brush {
            Some(b) => {
                let Some((rect, coverage)) = clone_dab_coverage(b, at, &map) else { return };
                (rect, Some(coverage))
            }
            None => (
                DRect::new((at[0] - radius).floor() as i32, (at[1] - radius).floor() as i32, (at[0] + radius).ceil() as i32, (at[1] + radius).ceil() as i32),
                None,
            ),
        };
        let Ok(mut buf) = photocraft_engine::retouch_cmds::clone_preview_periodic(&app.session, rect, &map, &app.ui.tool_options.clone_sample, wrap) else {
            return;
        };
        if overlay.invert {
            for px in &mut buf.px {
                for c in px.iter_mut().take(3) {
                    *c = 1.0 - *c;
                }
            }
        }
        // Darken, Lighten and Difference mix the source with the image under the brush (the
        // composite, whatever Sample reads), so Difference turns black where they line up.
        if overlay.blend != "normal" {
            let here = Mapping { source: (0.0, 0.0), anchor: (0.0, 0.0), m: [1.0, 0.0, 0.0, 1.0] };
            let Ok(under) = photocraft_engine::retouch_cmds::clone_preview_periodic(&app.session, rect, &here, "all", wrap) else {
                return;
            };
            for (px, d) in buf.px.iter_mut().zip(&under.px) {
                *px = overlay_blend(&overlay.blend, *px, *d);
            }
        }
        if let Some(coverage) = &coverage {
            for (px, c) in buf.px.iter_mut().zip(coverage) {
                px[3] *= c.clamp(0.0, 1.0);
            }
        }
        let image = display_image(display.as_deref(), &buf);
        let brush = brush.cloned();
        match app.clone_preview.as_mut() {
            Some(cache) => {
                cache.texture.set(image, canvas_texture_options(1));
                cache.key = key;
                cache.brush = brush;
                cache.rect = rect;
            }
            None => {
                let texture = painter.ctx().load_texture("clone-preview", image, canvas_texture_options(1));
                app.clone_preview = Some(ClonePreviewCache { key, brush, rect, texture });
            }
        }
    }
    let Some(cache) = &app.clone_preview else { return };
    let rect = cache.rect;
    let tint = Color32::from_white_alpha((overlay.opacity.clamp(0.0, 100.0) * 2.55).round() as u8);
    // A textured quad over the covered area: its texels carry the clip, in mirrored and rotated
    // canvas views too.
    let mut mesh = egui::Mesh::with_texture(cache.texture.id());
    for (x, y, u, v) in [(rect.x0, rect.y0, 0.0, 0.0), (rect.x1, rect.y0, 1.0, 0.0), (rect.x1, rect.y1, 1.0, 1.0), (rect.x0, rect.y1, 0.0, 1.0)] {
        mesh.vertices.push(egui::epaint::Vertex { pos: xf.to_screen(x as f32, y as f32), uv: pos2(u, v), color: tint });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// The engine's live stroke of a tool: the Brush, Pencil and Eraser paint dabs; the Clone Stamp,
/// Healing Brush and History Brush composite their source.
pub(super) enum EngineStroke {
    Brush(Box<photocraft_engine::brush_cmds::LiveStroke>),
    Retouch(Box<photocraft_engine::retouch_cmds::LiveRetouch>),
    Dab(Box<photocraft_engine::retouch_cmds::LiveDab>),
    Mixer(Box<photocraft_engine::brush_cmds::mixer_live::LiveMixer>),
}

impl EngineStroke {
    /// The brush engine's strokes can change while the pointer is held still (see
    /// `LiveStroke::wants_time`); the retouch strokes don't.
    pub(super) fn wants_time(&self) -> bool {
        match self {
            EngineStroke::Brush(l) => l.wants_time(),
            EngineStroke::Mixer(l) => l.wants_time(),
            EngineStroke::Retouch(_) | EngineStroke::Dab(_) => false,
        }
    }

    pub(super) fn doc(&self) -> &std::sync::Arc<photocraft_doc::Document> {
        match self {
            Self::Brush(s) => &s.doc,
            Self::Retouch(s) => &s.doc,
            Self::Dab(s) => &s.doc,
            Self::Mixer(s) => &s.doc,
        }
    }
    fn bounds(&self) -> DRect {
        match self {
            Self::Brush(s) => s.bounds(),
            Self::Retouch(s) => s.bounds(),
            Self::Dab(s) => s.bounds(),
            Self::Mixer(s) => s.bounds(),
        }
    }
    fn push(&mut self, pts: &[photocraft_engine::paint::StrokePoint]) -> photocraft_engine::Result<DRect> {
        match self {
            Self::Brush(s) => s.push(pts),
            Self::Retouch(s) => s.push(pts),
            Self::Dab(s) => s.push(pts),
            Self::Mixer(s) => s.push(pts),
        }
    }
    /// The jitter seed the commit must reuse (the Clone Stamp's comes from the session brush).
    fn seed(&self) -> Option<u64> {
        match self {
            Self::Brush(s) => Some(s.seed),
            Self::Mixer(s) => Some(s.seed),
            Self::Retouch(_) => None,
            Self::Dab(_) => None,
        }
    }
}

/// A stroke shown while it is drawn: the engine renders the real result onto a copy of the
/// document, and the canvas redraws only what each step changed.
pub(crate) struct LiveStroke {
    pub(super) preview_failed: bool,
    pub(super) stroke: EngineStroke,
    pub(super) doc: photocraft_doc::DocId,
    revision: u64,
    /// Preview key of the stroke; step `n` displays as `key + n`.
    pub(super) key: u64,
    /// Damage of each step (step 0 = the document before the stroke).
    pub(super) damage: Vec<DRect>,
    /// Drag points rendered so far.
    fed: usize,
    /// What rendering a document pixel of the stroke's path costs, in ms (0 until measured):
    /// how many waiting points fit a frame's [`LIVE_BUDGET_MS`].
    pub(super) ms_per_px: f64,
}

impl LiveStroke {
    pub(super) fn display_key(&self) -> u64 {
        self.key + self.damage.len() as u64
    }

    /// What changed since the canvas showed preview `key` (0 = the document before the stroke).
    pub(super) fn since(&self, key: u64) -> Option<DRect> {
        let seen = if key == 0 { 0 } else { usize::try_from(key.checked_sub(self.key)?).ok()? };
        Some(self.damage.get(seen..)?.iter().fold(DRect::EMPTY, |a, r| a.union(r)))
    }
}

/// A live stroke whose pixels its commit took over (`"fromLive"`): document `doc` at `revision`
/// holds exactly the live stroke's last step, so a cache that showed step `n` of it only misses
/// the steps after `n` (step 0 = the document before the stroke: everything).
pub(crate) struct CommittedStroke {
    pub(crate) doc: photocraft_doc::DocId,
    pub(crate) revision: u64,
    key: u64,
    damage: Vec<DRect>,
    /// What the commit repaints beyond the stroke whatever a cache showed: the layer's whole
    /// composite when effects laid out over its frame moved with it (a Gradient Overlay spans the
    /// grown layer, #4053; `photocraft_compose::relayout_damage`).
    pub(super) relayout: DRect,
}

impl CommittedStroke {
    #[cfg(test)]
    pub(crate) fn for_test(key: u64, damage: Vec<DRect>) -> Self {
        Self { doc: photocraft_doc::DocId(0), revision: 0, key, damage, relayout: DRect::EMPTY }
    }

    /// The raw preview key of the live stroke's last step: what a cache showed at release.
    #[cfg(test)]
    pub(crate) fn last_key(&self) -> u64 {
        self.key + self.damage.len() as u64
    }

    /// What a cache that showed raw preview `key` of this stroke at the revision before misses.
    pub(crate) fn since(&self, key: u64) -> Option<DRect> {
        let seen = if key == 0 { 0 } else { usize::try_from(key.checked_sub(self.key)?).ok()? };
        Some(self.damage.get(seen..)?.iter().fold(DRect::EMPTY, |a, r| a.union(r)))
    }
}

/// The live stroke on document `idx`, while it is current.
pub(super) fn live_stroke(app: &PhotocraftApp, idx: usize) -> Option<&LiveStroke> {
    let st = app.session.documents().get(idx)?;
    app.live_stroke.as_ref().filter(|l| app.drag.is_some() && l.doc == st.doc.id && l.revision == st.revision)
}

/// `paint.stroke` params for a Brush/Eraser drag (shared by the live preview and the commit). The
/// stroke smoothing is the session brush's (the options bar's Smoothing %).
pub(super) fn stroke_params(app: &PhotocraftApp, d: &Drag, points: &[Vec<f64>]) -> serde_json::Value {
    let tool = d.tool;
    let mut p = json!({ "points": points, "erase": d.erase, "zoom": app.point_zoom(), "target": paint_target(app) });
    // `[` / `]` while painting: the stroke keeps the size it began with, each point its share.
    if let Some(base) = d.base_size() {
        p["size"] = json!(base);
        p["points"] = json!(points.iter().enumerate().map(|(i, v)| scaled_point(v, d.scale_at(i))).collect::<Vec<_>>());
    }
    // The Smart Fill brush's right button: its round tip and size, not the session brush's.
    if tool == Tool::Brush
        && let Some(o) = p.as_object_mut()
    {
        o.extend(crate::fill_tool_ui::brush_patch(app));
    }
    unsmoothed_line(&mut p, d.line);
    if d.clear {
        p["mode"] = json!("clear");
    }
    // Turn Tip with View off: the tip keeps its angle on screen, as the cursor shows it
    // (`brush_cursor::keeps_screen_angle`). Painting the brush's own angle there turned a shaped
    // tip's dab away from its cursor (user report, 2026-12-08). The turn goes beside the brush's
    // angle, not into it: there it skewed tips that follow the stroke and flipped the wrong way
    // with Flip Jitter (user report, 2026-12-13). The Smart Fill brush's round tip (its own
    // `brush` patch) has no angle to keep.
    if p.get("brush").is_none()
        && let Some(xf) = crate::canvas::ViewXform::active(app).filter(|xf| crate::brush_cursor::keeps_screen_angle(app, tool, xf))
    {
        let angle = app.session.tools.brush.angle;
        p["brush"] = json!({"viewTurn": crate::brush_cursor::upright_angle(&xf, angle) - angle});
    }
    if tool == Tool::Pencil {
        p["autoErase"] = json!(app.ui.tool_options.pencil_auto_erase);
    }
    // Block mode: the engine sizes the square from the stroke's zoom (16 / zoom px, #2770).
    if crate::eraser_ui::block_mode(app, tool) {
        p["block"] = json!(true);
    }
    p
}

/// A `points` entry (`[x, y, pressure, tiltX, tiltY, rotation, time, wheel]`, any tail left
/// out) with the brush size share `scale` as its ninth value, the tail filled with the defaults.
fn scaled_point(v: &[f64], scale: f32) -> Vec<f64> {
    const DEFAULTS: [f64; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let mut out: Vec<f64> = DEFAULTS.iter().enumerate().map(|(i, d)| v.get(i).copied().unwrap_or(*d)).collect();
    out.push(f64::from(scale));
    out
}

/// A ⇧-click line isn't smoothed, so it ends at the click whatever Catch-up on Stroke End is set
/// to (#11887). Applied to the params of every painting tool's live preview and commit alike, so
/// a retouching stroke's commit still takes the pixels its preview drew.
pub(crate) fn unsmoothed_line(p: &mut serde_json::Value, line: bool) {
    if line && let Some(o) = p.as_object_mut() {
        o.insert("smoothing".into(), json!(0.0));
    }
}

/// Tools whose strokes the engine renders while they are drawn (`LiveStroke`).
pub(crate) fn strokes_live(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Brush
            | Tool::Pencil
            | Tool::MixerBrush
            | Tool::Eraser
            | Tool::ColorReplacement
            | Tool::Blur
            | Tool::Sharpen
            | Tool::Smudge
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
    ) || live_retouch_command(tool).is_some()
}

/// Tools that start their stroke on the press, as the brushes do: the live ones, and the Remove
/// tool and Spot Healing Brush, whose footprint shows as it is painted. They started only once
/// the pointer had moved past the click distance, and a click painted on the release.
pub(crate) fn strokes_on_press(tool: Tool) -> bool {
    strokes_live(tool) || matches!(tool, Tool::Remove | Tool::SpotHealing)
}

/// The Spot Healing Brush's stroke while dragging: Photoshop shows the area it will heal as a
/// semi-opaque dark overlay (an image overlay, the same in every UI theme) and heals on release.
pub(crate) const SPOT_HEALING_TRAIL: Color32 = Color32::from_black_alpha(128);

/// The retouching tools drawn live (`LiveRetouch`; the Background Eraser's and an Impressionist
/// Pattern Stamp's dabs are laid one by one, `LiveDab`), by the command their live stroke
/// previews. The Healing Brush shows its texture while drawing; the blend comes on release.
pub(super) fn live_retouch_command(tool: Tool) -> Option<&'static str> {
    match tool {
        Tool::CloneStamp => Some("paint.cloneStamp"),
        Tool::Healing => Some("paint.healingBrush"),
        Tool::HistoryBrush => Some("paint.historyBrush"),
        Tool::PatternStamp => Some("paint.patternStamp"),
        Tool::BackgroundEraser => Some("paint.backgroundEraser"),
        _ => None,
    }
}

/// The command a live-stroking tool commits: the Pencil's (and the Pencil- or Block-mode
/// Eraser's) `paint.pencil`, else `paint.stroke`.
pub(crate) fn stroke_command(app: &PhotocraftApp, tool: Tool) -> &'static str {
    if tool == Tool::Pencil || crate::eraser_ui::pencil_mode(app, tool) || crate::eraser_ui::block_mode(app, tool) { "paint.pencil" } else { "paint.stroke" }
}

pub(super) fn begin_live_stroke(app: &PhotocraftApp) -> Option<LiveStroke> {
    static STROKES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let st = app.session.active()?;
    let d = app.drag.as_ref()?;
    let stroke = if d.tool == Tool::MixerBrush {
        let points = app.stylus.stroke_points(&d.points);
        let p = stroke_params(app, d, points.get(..1)?);
        EngineStroke::Mixer(Box::new(photocraft_engine::brush_cmds::mixer_live::LiveMixer::begin(&app.session, &p).ok()?))
    } else if d.tool == Tool::ColorReplacement {
        // The params `retouch_ui::finish_stroke` commits.
        let mut p = crate::retouch_ui::color_replacement_params(app);
        p["points"] = json!(d.points);
        unsmoothed_line(&mut p, d.line);
        EngineStroke::Dab(Box::new(photocraft_engine::brush_cmds::live_color_replacement(&app.session, &p).ok()?))
    } else if let Some((cmd, mut p)) = crate::retouch_ui::dab_params(app, d.tool) {
        // The params `retouch_ui::finish_stroke` commits; Sample All Layers isn't previewed.
        p["points"] = json!(d.points);
        p["target"] = paint_target(app);
        unsmoothed_line(&mut p, d.line);
        EngineStroke::Dab(Box::new(photocraft_engine::retouch_cmds::LiveDab::begin(&app.session, cmd, &p).ok()?))
    } else if d.tool == Tool::PatternStamp {
        // The params `retouch_ui::finish_stroke` commits.
        let mut p = crate::retouch_ui::pattern_stamp_params(app, &d.points);
        p["points"] = json!(d.points);
        p["target"] = paint_target(app);
        unsmoothed_line(&mut p, d.line);
        if app.ui.tool_options.pattern_stamp_impressionist {
            EngineStroke::Dab(Box::new(photocraft_engine::retouch_cmds::live_pattern_impressionist(&app.session, &p).ok()?))
        } else {
            EngineStroke::Retouch(Box::new(photocraft_engine::retouch_cmds::LiveRetouch::begin(&app.session, "paint.patternStamp", &p).ok()?))
        }
    } else if d.tool == Tool::BackgroundEraser {
        // The params `eraser_ui::finish_stroke` commits (layer pixels only).
        let mut p = crate::eraser_ui::background_eraser_params(app, &d.points);
        unsmoothed_line(&mut p, d.line);
        EngineStroke::Dab(Box::new(photocraft_engine::eraser_cmds::live_background_eraser(&app.session, &p).ok()?))
    } else if let Some(cmd) = live_retouch_command(d.tool) {
        // The params `retouch_ui::finish_stroke` commits.
        let mut p = if d.tool == Tool::HistoryBrush {
            d.history_params.clone().unwrap_or_else(|| crate::retouch_ui::history_brush_params(app))
        } else {
            crate::retouch_ui::clone_params(app)?
        };
        p["points"] = json!(d.points);
        p["target"] = paint_target(app);
        unsmoothed_line(&mut p, d.line);
        EngineStroke::Retouch(Box::new(photocraft_engine::retouch_cmds::LiveRetouch::begin(&app.session, cmd, &p).ok()?))
    } else {
        let p = stroke_params(app, d, &app.stylus.stroke_points(&d.points));
        EngineStroke::Brush(Box::new(photocraft_engine::brush_cmds::LiveStroke::begin_with(&app.session, stroke_command(app, d.tool), &p).ok()?))
    };
    let n = STROKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xff_ffff;
    let damage = vec![stroke.bounds()];
    Some(LiveStroke {
        stroke,
        doc: st.doc.id,
        revision: st.revision,
        key: (1 << 44) | (n << 20),
        damage,
        fed: if d.tool == Tool::MixerBrush { 1 } else { d.points.len() },
        ms_per_px: 0.0,
        preview_failed: false,
    })
}

/// Drop the painting stroke in progress without committing it: nothing it drew stays and History
/// doesn't hear of it (`spring_tools::take_over_stroke`).
pub(crate) fn drop_stroke(app: &mut PhotocraftApp) {
    app.drag = None;
    app.live_stroke = None;
    app.session.clear_live_stroke();
}

/// Cancel uncommitted mixer paint when its document, tool or input context goes away.
pub(crate) fn cancel_mixer_on_context_change(app: &mut PhotocraftApp, ctx: &egui::Context) -> bool {
    if !app.drag.as_ref().is_some_and(|drag| drag.tool == Tool::MixerBrush) {
        return false;
    }
    let changed = app.ui.tool != Tool::MixerBrush
        || app.live_stroke.as_ref().is_some_and(|live| !app.session.active().is_some_and(|st| st.doc.id == live.doc && st.revision == live.revision));
    if changed || ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        app.drag = None;
        app.live_stroke = None;
        return true;
    }
    false
}

/// Render the drag points the live stroke hasn't seen yet, with the pen pressure, tilt and
/// rotation the commit's `paint.stroke` gets for them.
/// The most dab rendering a frame gives the live stroke, in ms; the points past it wait for the
/// next frames, and the release renders what is left. A heavy brush (a large sampled tip, 2 ms a
/// dab) rendering each frame's whole path took 100-400 ms frames, and Windows merges the pointer
/// moves of a window that busy into one: the stroke got a point or two a frame and a circle came
/// out a polygon (user report). Within the budget the window keeps reading the pen. Each push
/// also composites (10-20 ms on a large page), so a much smaller budget would fall behind.
pub(super) const LIVE_BUDGET_MS: f64 = 40.0;

/// The end of the drag points `from..` that one frame renders: as many as `ms_per_px` (the cost
/// of a pixel of path) says fit `budget` ms, and one at least. With no cost measured yet, all.
pub(super) fn budgeted_end(points: &[[f64; 3]], from: usize, ms_per_px: f64, budget: f64) -> usize {
    if ms_per_px <= 0.0 || !ms_per_px.is_finite() {
        return points.len();
    }
    let Some(mut prev) = from.checked_sub(1).and_then(|i| points.get(i)).or(points.get(from)).copied() else { return points.len() };
    let mut cost = 0.0;
    let mut end = from;
    for p in points.iter().skip(from) {
        let step = ms_per_px * (p[0] - prev[0]).hypot(p[1] - prev[1]);
        if end > from && cost + step > budget {
            break;
        }
        cost += step;
        end += 1;
        prev = *p;
    }
    end
}

/// The length in document pixels of the path through `points` `from..to`, from the point before.
fn path_px(points: &[[f64; 3]], from: usize, to: usize) -> f64 {
    let mut prev = from.checked_sub(1).and_then(|i| points.get(i)).or(points.get(from)).copied();
    let mut len = 0.0;
    for p in points.get(from..to).unwrap_or_default() {
        if let Some(q) = prev {
            len += (p[0] - q[0]).hypot(p[1] - q[1]);
        }
        prev = Some(*p);
    }
    len
}

/// Brings in the Line Weight the live stroke's layers worked out on their thread (a stroke on a
/// Line Weight layer's second mask, or on its line art) as a step of its own. Whether more is
/// on the way: the canvas then keeps polling, pen moving or not.
pub(super) fn poll_live_weight(app: &mut PhotocraftApp) -> bool {
    let Some(l) = app.live_stroke.as_mut().filter(|l| !l.preview_failed) else { return false };
    let EngineStroke::Brush(s) = &mut l.stroke else { return false };
    let r = s.poll_weight();
    if !r.is_empty() {
        l.damage.push(r);
    }
    s.weight_busy()
}

/// Whether the live stroke has drag points it hasn't rendered yet (the frame budget left them):
/// the canvas keeps repainting until it catches up.
pub(super) fn live_backlog(app: &PhotocraftApp) -> bool {
    matches!((&app.live_stroke, &app.drag), (Some(l), Some(d)) if !l.preview_failed && l.fed < d.points.len())
}

/// Render the drag points the live stroke hasn't yet, within the frame's [`LIVE_BUDGET_MS`].
pub(super) fn feed_live_stroke(app: &mut PhotocraftApp) {
    feed_live_stroke_within(app, Some(LIVE_BUDGET_MS));
}

/// [`feed_live_stroke`] with every waiting point (a release that commits the live pixels).
pub(super) fn feed_live_stroke_all(app: &mut PhotocraftApp) {
    feed_live_stroke_within(app, None);
}

fn feed_live_stroke_within(app: &mut PhotocraftApp, budget: Option<f64>) {
    // A batched move replays several samples in one frame and calls this once at the end, so the
    // per-sample calls from `tool_event` are skipped (see `canvas_view`).
    if app.defer_live_stroke {
        return;
    }
    let (Some(l), Some(d)) = (app.live_stroke.as_mut(), app.drag.as_ref()) else { return };
    if l.preview_failed {
        return;
    }
    let pose = &app.stylus.stroke;
    // The same times `stroke_points` gives the commit (from the drag's first point).
    let t0 = app.stylus.point_ms(0);
    let from = l.fed;
    let end = budget.map_or(d.points.len(), |b| budgeted_end(&d.points, from, l.ms_per_px, b));
    let pts: Vec<_> = (from..end)
        .filter_map(|i| {
            let p = d.points.get(i)?;
            let t = pose.get(i).or(pose.last()).copied().unwrap_or_default();
            let mut sp = photocraft_engine::paint::StrokePoint::new(p[0], p[1], p[2] as f32);
            (sp.tilt_x, sp.tilt_y, sp.rotation) = (t[0], t[1], t[2]);
            sp.time = app.stylus.point_ms(i) - t0;
            sp.scale = d.scale_at(i);
            Some(sp)
        })
        .collect();
    if pts.is_empty() {
        return;
    }
    l.fed = end;
    let px = path_px(&d.points, from, end);
    let started = crate::gpu_canvas::now_ms();
    match l.stroke.push(&pts) {
        Ok(r) => {
            l.damage.push(r);
            // The cost of a pixel of path: the brush's dab time (its composite is paid once a
            // push, whatever the length), else the whole push.
            let ms = match &l.stroke {
                EngineStroke::Brush(b) => b.stats.dabs_ms,
                _ => crate::gpu_canvas::now_ms() - started,
            };
            if px >= 1.0 && ms.is_finite() {
                let sample = ms.max(0.0) / px;
                l.ms_per_px = if l.ms_per_px > 0.0 { 0.6 * l.ms_per_px + 0.4 * sample } else { sample };
            }
        }
        Err(e) => {
            if d.tool == Tool::MixerBrush {
                // Keep the last valid preview and its document/revision guard. All input
                // stays in the drag; release replays it without the preview tile budget.
                l.preview_failed = true;
                app.ui.status = e.to_string();
                app.ui.status_error = true;
            } else {
                app.live_stroke = None;
            }
        }
    }
    let took = crate::gpu_canvas::now_ms() - started;
    app.perf.stage.stroke_ms += took;
    // Names the live stroke in the slow-frame log line (user report: 1.3 s "ui: document" builds).
    app.perf.span("live stroke", took);
    if let Some(l) = &app.live_stroke {
        log_slow_push(&l.stroke, took, pts.len());
    }
}

/// A live brush push of 100 ms or more says where the time went (user report: 200–800 ms
/// "live stroke" spans that a test of the same brush and page doesn't show).
pub(super) fn log_slow_push(stroke: &EngineStroke, ms: f64, points: usize) {
    if let EngineStroke::Brush(l) = stroke
        && ms >= 100.0
    {
        let s = l.stats;
        log::warn!(
            "slow live stroke push: {ms:.0} ms for {points} points: layer {:.0} ms, {} dabs {:.0} ms, composite {:.0} ms",
            s.prep_ms,
            s.dabs,
            s.dabs_ms,
            s.composite_ms
        );
    }
}

/// The points the live retouching stroke has rendered.
#[cfg(test)]
pub(crate) fn live_retouch_points(app: &PhotocraftApp) -> Option<Vec<photocraft_engine::paint::StrokePoint>> {
    match &app.live_stroke.as_ref()?.stroke {
        EngineStroke::Retouch(l) => Some(l.points().to_vec()),
        _ => None,
    }
}

/// Offer the Clone Stamp's or History Brush's live stroke, or a Dodge, Burn, Sponge, Blur, Sharpen
/// or Smudge one, with the drag points it hasn't rendered yet, to the command
/// `retouch_ui::finish_stroke` commits, which then takes its pixels instead of rendering the
/// stroke again.
pub(super) fn offer_live_retouch(app: &mut PhotocraftApp, d: &Drag) {
    let dab = crate::retouch_ui::dab_params(app, d.tool).is_some();
    if !dab && !matches!(d.tool, Tool::CloneStamp | Tool::HistoryBrush) {
        return;
    }
    let Some(LiveStroke { stroke, fed, .. }) = app.live_stroke.take() else { return };
    let rest: Vec<_> = d.points.get(fed..).unwrap_or_default().iter().map(|q| photocraft_engine::paint::StrokePoint::new(q[0], q[1], q[2] as f32)).collect();
    // A refused offer (the brush changed mid-stroke, say) leaves the commit to render the stroke.
    match stroke {
        EngineStroke::Retouch(mut live) if !dab => {
            if rest.is_empty() || live.push(&rest).is_ok() {
                let _ = app.session.offer_live_retouch(*live);
            }
        }
        EngineStroke::Dab(mut live) if dab => {
            if rest.is_empty() || live.push(&rest).is_ok() {
                let _ = app.session.offer_live_dab(*live);
            }
        }
        _ => {}
    }
}

/// A pen tap (a drag still at its one press point when released) paints its dab at the highest
/// pressure the pen reached during the contact, not just the first sample's (#1798). A mouse is
/// unchanged at full pressure.
pub(super) fn tap_at_peak_pressure(app: &mut PhotocraftApp) {
    if app.stylus.sample().is_none() {
        return;
    }
    let peak = f64::from(app.stylus.tap_pressure());
    let mut refresh_mixer = false;
    if let Some(d) = app.drag.as_mut().filter(|d| d.points.len() == 1)
        && let Some(p) = d.points.first_mut()
    {
        refresh_mixer = d.tool == Tool::MixerBrush && peak > p[2];
        p[2] = p[2].max(peak);
    }
    if refresh_mixer {
        app.live_stroke = begin_live_stroke(app);
    }
}

/// While a stroke is held still, its point repeats this often (in ms) so time-based brush
/// features (airbrush build-up, smoothing catch-up) keep going, as when the pen moves.
pub(super) const HOLD_REPEAT_MS: f64 = 16.0;

/// Is the live stroke one that changes while the pointer is held still (airbrush Build-up, or
/// smoothing catching up)? Only then does a held pointer repeat its point and keep repainting.
pub(super) fn stroke_wants_time(app: &PhotocraftApp) -> bool {
    app.live_stroke.as_ref().is_some_and(|l| l.stroke.wants_time())
}

/// Time of sample `k` of the `n` samples a frame delivered, spread evenly after `base` (the
/// previous point) up to `now` (this frame): egui's pointer events carry no timestamps.
pub(crate) fn spread_ms(base: f64, now: f64, k: usize, n: usize) -> f64 {
    // Not after `base` (or not comparable, NaN): every sample takes the frame time.
    if n == 0 || now.partial_cmp(&base) != Some(std::cmp::Ordering::Greater) {
        return now;
    }
    base + (now - base) * (k + 1) as f64 / n as f64
}

/// Tools whose gesture follows a freehand path (a polyline of the input points), so every pointer
/// sample the OS delivered improves the result. Other tools are driven by the pointer's latest
/// position (endpoints, anchors, guides), so feeding them a whole frame's moves only repeats work.
pub(crate) fn freehand_tool(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Brush
            | Tool::Pencil
            | Tool::MixerBrush
            | Tool::ColorReplacement
            | Tool::Eraser
            | Tool::BackgroundEraser
            | Tool::HistoryBrush
            | Tool::Remove
            | Tool::ArtHistoryBrush
            | Tool::SpotHealing
            | Tool::Healing
            | Tool::CloneStamp
            | Tool::PatternStamp
            | Tool::Blur
            | Tool::Sharpen
            | Tool::Smudge
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
            | Tool::Lasso
            | Tool::MagneticLasso
            | Tool::Patch
            | Tool::ContentAwareMove
            | Tool::QuickSelection
            | Tool::FreeformPen
    )
}

/// The pointer moves this frame delivered while `button` was held, in order. `down_at_start` is
/// whether the button was already down when the frame began. A move before a press or after a
/// release in the same frame is dropped, so a gesture never picks up input from outside its own
/// press..release interval.
pub(super) fn pointer_moves(events: &[egui::Event], button: egui::PointerButton, down_at_start: bool) -> Vec<Pos2> {
    let mut down = down_at_start;
    let mut out = Vec::new();
    for e in events {
        match e {
            egui::Event::PointerButton { button: b, pressed, .. } if *b == button => down = *pressed,
            egui::Event::PointerMoved(p) if down => out.push(*p),
            _ => {}
        }
    }
    out
}

/// Modifiers attached to the pointer event itself. Some input sources provide these without a
/// separate `ModifiersChanged` event, so use them for click gestures before falling back to the
/// frame-wide modifier state.
pub(super) fn pointer_button_modifiers(events: &[egui::Event], button: egui::PointerButton) -> Option<egui::Modifiers> {
    events.iter().rev().find_map(|e| match e {
        egui::Event::PointerButton { button: b, modifiers, .. } if *b == button => Some(*modifiers),
        _ => None,
    })
}

/// The line from the brush to the pointer while stroke smoothing lags (Pulled String Mode and
/// Stroke Catch-up, #3479): a dark underlay and a light line stay visible on any pixels, and a dot
/// marks the brush end.
/// The smoothing leash, from the lagging brush to the pointer: only once the brush trails out of
/// its own outline (`radius`, screen points), so the usual few pixels of lag don't put a dot in
/// the middle of the cursor (user report: "a dot in the middle of the eraser when it's moving").
pub(super) fn draw_smoothing_string(painter: &egui::Painter, xf: &ViewXform, (brush, pointer): ([f64; 2], [f64; 2]), radius: f32) {
    let (a, b) = (xf.to_screen(brush[0] as f32, brush[1] as f32), xf.to_screen(pointer[0] as f32, pointer[1] as f32));
    if !leash_shows(a.distance(b), radius) {
        return;
    }
    painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(110)));
    painter.line_segment([a, b], Stroke::new(1.0, Color32::WHITE));
    painter.circle_filled(a, 2.5, Color32::WHITE);
}

/// Whether the smoothing leash shows for a brush `lag` screen points behind the pointer.
pub(super) fn leash_shows(lag: f32, radius: f32) -> bool {
    lag >= radius.max(8.0)
}

/// Commit a Brush, Pencil or Eraser drag. The live stroke already rendered it: its pixels are
/// offered to the commit (`Session::offer_live_stroke`), so release costs no second render, and
/// the canvas then refreshes only what it hadn't shown yet (`CommittedStroke`).
pub(super) fn commit_brush_stroke(app: &mut PhotocraftApp, d: &Drag) {
    let live = app.live_stroke.take();
    let mut p = stroke_params(app, d, &app.stylus.stroke_points(&d.points));
    if let Some(seed) = live.as_ref().and_then(|l| l.stroke.seed()) {
        p["seed"] = json!(seed);
    }
    let Some(mut l) = live else {
        let _ = app.run(stroke_command(app, d.tool), p);
        return;
    };
    // Points the live stroke hasn't rendered yet (the release frame's last moves).
    let t0 = app.stylus.point_ms(0);
    let rest: Vec<_> = (l.fed..d.points.len())
        .filter_map(|i| {
            let q = d.points.get(i)?;
            let t = app.stylus.stroke.get(i).or(app.stylus.stroke.last()).copied().unwrap_or_default();
            let mut sp = photocraft_engine::paint::StrokePoint::new(q[0], q[1], q[2] as f32);
            (sp.tilt_x, sp.tilt_y, sp.rotation) = (t[0], t[1], t[2]);
            sp.time = app.stylus.point_ms(i) - t0;
            sp.scale = d.scale_at(i);
            Some(sp)
        })
        .collect();
    if !rest.is_empty() {
        match l.stroke.push(&rest) {
            Ok(r) => l.damage.push(r),
            // The live stroke can't show these points: the commit renders the stroke itself.
            Err(_) => {
                let _ = app.run(stroke_command(app, d.tool), p);
                return;
            }
        }
    }
    // What the live Line Weight showed: the commit makes it again from the finished stroke.
    let weight_shown = match &l.stroke {
        EngineStroke::Brush(s) => s.weight_shown(),
        _ => DRect::EMPTY,
    };
    let LiveStroke { stroke, doc, key, damage, .. } = l;
    let before = app.session.documents().iter().find(|st| st.doc.id == doc).map(|st| st.doc.clone());
    if let EngineStroke::Brush(stroke) = stroke
        && app.session.offer_live_stroke(*stroke).is_err()
    {
        app.session.clear_live_stroke();
    }
    let started = crate::gpu_canvas::now_ms();
    let result = app.run(stroke_command(app, d.tool), p);
    let took = crate::gpu_canvas::now_ms() - started;
    app.perf.stage.stroke_ms += took;
    app.perf.span("stroke commit", took);
    app.session.clear_live_stroke();
    let Ok(r) = result else { return };
    // The live stroke's pixels were refused: the stroke was drawn again at pen-up (a hitch on a
    // large page). Say why in the log (user report: lag spikes while painting).
    if let Some(why) = r.get("liveMissed").and_then(serde_json::Value::as_str) {
        log::warn!("stroke drawn again at pen-up in {took:.0} ms: {why}");
    }
    let after = app.session.documents().iter().find(|st| st.doc.id == doc).map(|st| (st.revision, st.doc.clone(), st.derived_damage));
    if r.get("fromLive").and_then(serde_json::Value::as_bool) == Some(true)
        && let Some((revision, after, derived)) = after
    {
        // Line Weight layers that followed the stroke changed at the commit, past what the live
        // stroke showed (user report: a Line Weight layer's second mask often didn't update).
        let relayout = before.map_or(DRect::EMPTY, |b| photocraft_compose::relayout_damage(&b, &after)).union(&derived).union(&weight_shown);
        app.committed_stroke = Some(CommittedStroke { doc, revision, key, damage, relayout });
    } else {
        // Rendered again from scratch: the commit's damage rect refreshes the stroke.
        let shown = CommittedStroke { doc, revision: 0, key, damage, relayout: DRect::EMPTY };
        // Raw preview key 0 = the document itself (its colour display folded in).
        shown_as_document(app, doc, |k| shown.since(k).is_some());
    }
}

/// Pencil (and a Pencil-mode Eraser) dabs sit on the pixel grid. Clicks anywhere inside one
/// pixel must produce the same point, or a ⇧-click line changes with the sub-pixel position.
pub(super) fn snap_aliased_tip(app: &PhotocraftApp, tool: Tool, x: f64, y: f64) -> (f64, f64) {
    let pencil = tool == Tool::Pencil || crate::eraser_ui::pencil_mode(app, tool);
    if !pencil {
        return (x, y);
    }
    let (cx, cy) = photocraft_engine::paint::grid_center(x, y, app.session.tools.brush.size);
    (f64::from(cx), f64::from(cy))
}

/// "mask" when the Layers panel targets (or the canvas shows) the active layer's mask, or the layer
/// is an adjustment layer with one (it has no pixels: #4298), else "pixels".
pub fn paint_target(app: &PhotocraftApp) -> serde_json::Value {
    use photocraft_engine::channel_cmds::ChannelTarget;
    let Some(st) = app.session.active() else { return json!("pixels") };
    // A targeted alpha channel (Channels panel) or Quick Mask mode wins over the layer.
    match st.channel_view.target {
        ChannelTarget::Alpha(i) if i < st.doc.channels.len() => return json!({ "channel": i }),
        ChannelTarget::Composite if st.doc.quick_mask.is_some() => return json!("quickMask"),
        ChannelTarget::LayerMask => return json!(app.mask_target_name()),
        ChannelTarget::Color(_) => {
            if let Some(view) = photocraft_engine::mask_view_cmds::current(st) {
                // The mask shown alone: the layer mask, the second mask, an effect's or the filter mask.
                return json!(view.target());
            }
            // A colour set edits a raster layer's own pixels. The rows stay selected across layer
            // switches, so an adjustment layer's mask and a layer that needs rasterizing first
            // keep the layer's own target below.
            let raster = st.active_layer.and_then(|id| st.doc.layer(id)).is_some_and(|l| matches!(l.content, photocraft_doc::LayerContent::Raster(_)));
            if raster && let Some(colors) = photocraft_engine::color_channels::selected(&app.session) {
                return colors.params();
            }
        }
        _ => {}
    }
    // A smart object's targeted (or shown) filter mask takes the paint (FILE-215-3).
    if app.filter_mask_targeted() {
        return json!("filterMask");
    }
    // An effect's own mask, its thumbnail on the effect's row clicked.
    if let Some(i) = app.fx_mask_targeted() {
        return json!(photocraft_engine::commands::fx_mask_target(i));
    }
    let has_mask = st.active_layer.and_then(|id| st.doc.layer(id)).is_some_and(|l| l.mask.is_some());
    // Viewing the mask (⌥-click its thumbnail, #196) paints the mask.
    let viewing = photocraft_engine::mask_view_cmds::current(st).is_some_and(|v| !v.filter);
    let mask = app.ui.mask_target || viewing || crate::adjustment_layer_active(st);
    json!(if mask && has_mask { app.mask_target_name() } else { "pixels" })
}

/// Colour rows can remain selected behind a viewed mask; restrictions follow what is edited.
/// Several rows stop Move and transforms on any layer, which the engine refuses there too.
pub(crate) fn multiple_color_target(app: &PhotocraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    matches!(st.channel_view.target, photocraft_engine::channel_cmds::ChannelTarget::Color(_))
        && photocraft_engine::mask_view_cmds::current(st).is_none()
        && photocraft_engine::color_channels::selected(&app.session).is_some_and(|colors| colors.len() > 1)
}

#[cfg(test)]
mod tip_angle_tests {
    use super::*;

    /// Brush › Turn Tip with View off: the stroke paints with the angle that keeps the tip's angle
    /// on screen in the rotated view, as the cursor shows it, the Brush only; on (the default) the
    /// brush's own angle. (Painting the own angle with it off turned a shaped tip's dab away from
    /// its cursor: user report, 2026-12-08.)
    #[test]
    fn strokes_keep_the_tips_screen_angle_when_it_doesnt_turn_with_the_view() {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.sync_views();
        app.session.tools.brush.angle = 20.0;
        app.ui.views[0].rotation = 30.0;
        app.last_canvas_rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
        let drag = |tool| Drag::new(tool, [10.0, 10.0], vec![[10.0, 10.0, 1.0]], egui::Modifiers::NONE, false);
        assert!(stroke_params(&app, &drag(Tool::Brush), &[]).get("brush").is_none(), "turns with the view by default");
        app.ui.tool_options.brush_tip_turns_with_view = false;
        let xf = crate::canvas::ViewXform::active(&app).unwrap();
        assert!(crate::brush_cursor::keeps_screen_angle(&app, Tool::Brush, &xf), "the cursor keeps the tip upright");
        let p = stroke_params(&app, &drag(Tool::Brush), &[]);
        let want = crate::brush_cursor::upright_angle(&xf, 20.0);
        assert!((p["brush"]["viewTurn"].as_f64().unwrap() as f32 + 20.0 - want).abs() < 1e-3, "{p}");
        assert!(p["brush"].get("angle").is_none(), "the brush's own angle stays: {p}");
        assert!((want - 20.0).abs() > 10.0, "the view's turn is taken out: {want}");
        assert!(stroke_params(&app, &drag(Tool::Eraser), &[]).get("brush").is_none(), "the Brush only");
        app.ui.views[0].rotation = 0.0;
        assert!(stroke_params(&app, &drag(Tool::Brush), &[]).get("brush").is_none(), "an upright view changes nothing");
    }
}
