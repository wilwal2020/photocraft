//! The Blur adjustment layer in the compositor: what its mask hides stays out of the blur (user
//! request, 2026-12-08: a blurred background with the subject masked out had a dark haze around
//! the hair), tiles and sub-rectangles agree, alpha and the canvas edge are respected.

use super::*;
use photocraft_color::{ColorMode, PixelFormat, SampleType};
use photocraft_doc::adjust::{Blur, BlurKind};
use photocraft_doc::{Adjustment, Document, Layer, LayerContent, LayerMask};
use photocraft_geom::Size;

fn blur(b: Blur) -> Layer {
    Layer::new("Blur 1", LayerContent::Adjustment(Adjustment::Blur(b)))
}

/// A light background with a dark subject (a block from x 30 to 50), the blur over it with the
/// subject masked out.
fn scene(depth: SampleType, exclude_masked: bool) -> Document {
    let size = Size::new(80, 40);
    let mut d = Document::new("blur", size, ColorMode::Rgb, depth);
    let fmt = d.pixel_format();
    let mut bg = Layer::raster("photo", fmt);
    let s = bg.surface_mut().unwrap();
    s.fill_rect(Rect::new(0, 0, 80, 40), &[0.9, 0.8, 0.7, 1.0]);
    s.fill_rect(Rect::new(30, 0, 50, 40), &[0.05, 0.05, 0.05, 1.0]);
    // A little texture in the background so the blur has something to do.
    for x in (2..14).step_by(5) {
        s.fill_rect(Rect::new(x, 10, x + 1, 30), &[0.6, 0.5, 0.4, 1.0]);
    }
    d.layers.push(bg);
    let mut layer = blur(Blur { radius: 4.0, exclude_masked, ..Blur::default() });
    let mut mask = photocraft_raster::Surface::new(PixelFormat::GRAY8);
    mask.fill_rect(Rect::new(0, 0, 80, 40), &[1.0]);
    mask.fill_rect(Rect::new(30, 0, 50, 40), &[0.0]);
    layer.mask = Some(LayerMask { surface: mask, enabled: true, linked: true, density: 1.0, feather: 0.0 });
    d.layers.push(layer);
    d
}

fn crop(b: &Buffer, r: Rect) -> Vec<[f32; 4]> {
    let mut out = Vec::new();
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            out.push(b.get(x, y));
        }
    }
    out
}

/// Next to the masked-out subject the background keeps its colour: the subject's dark pixels
/// don't spread into it. A plain blur (Exclude Masked Areas off) darkens it, as reported.
#[test]
fn what_the_mask_hides_leaves_no_halo() {
    for depth in [SampleType::U8, SampleType::U16, SampleType::F32] {
        let kept = render(&scene(depth, true), Rect::new(0, 0, 80, 40));
        let plain = render(&scene(depth, false), Rect::new(0, 0, 80, 40));
        // Just outside the subject, on both sides.
        for x in [28, 29, 50, 51] {
            let k = kept.get(x, 20);
            let p = plain.get(x, 20);
            assert!((k[0] - 0.9).abs() < 0.02 && (k[2] - 0.7).abs() < 0.02, "{depth:?} x {x}: {k:?}");
            assert!(p[0] < 0.75, "{depth:?} x {x}: the plain blur is dark there ({p:?})");
        }
        // The subject itself is untouched (the mask hides the blur there).
        assert!((kept.get(40, 20)[0] - 0.05).abs() < 0.01, "{depth:?}");
        // And the background is blurred: the stripes spread out.
        let before = render(
            &{
                let mut d = scene(depth, true);
                d.layers.pop();
                d
            },
            Rect::new(0, 0, 80, 40),
        );
        assert!((kept.get(8, 20)[0] - before.get(8, 20)[0]).abs() > 0.01, "{depth:?}: the stripes are blurred");
    }
}

/// Tiles of any size and any rectangle rendered on its own match the whole composite (each reads
/// its apron), with the mask in play. At 8, 16 and 32 bits.
#[test]
fn tiles_and_sub_rectangles_agree() {
    for depth in [SampleType::U8, SampleType::U16, SampleType::F32] {
        let d = scene(depth, true);
        let whole = render_tiled(&d, d.bounds(), 10_000);
        for tile in [7, 16, 64] {
            assert_eq!(render_tiled(&d, d.bounds(), tile).px, whole.px, "{depth:?}, tile {tile}");
        }
        for r in [Rect::new(10, 9, 30, 21), Rect::new(0, 0, 5, 5), Rect::new(70, 30, 80, 40), Rect::new(29, 17, 31, 18)] {
            assert_eq!(render(&d, r).px, crop(&whole, r), "{depth:?}, {r:?}");
        }
    }
}

/// A flat colour stays flat up to the canvas edge (nothing outside the canvas is read), alpha is
/// kept, transparent pixels lend no colour, and a radius of 0 changes nothing.
#[test]
fn edges_alpha_and_identity() {
    let mut d = Document::new("flat", Size::new(30, 20), ColorMode::Rgb, SampleType::F32);
    let fmt = d.pixel_format();
    let mut l = Layer::raster("half", fmt);
    // Opaque red on the left, half-transparent red in the middle, transparent on the right.
    let s = l.surface_mut().unwrap();
    s.fill_rect(Rect::new(0, 0, 12, 20), &[1.0, 0.0, 0.0, 1.0]);
    s.fill_rect(Rect::new(12, 0, 20, 20), &[1.0, 0.0, 0.0, 0.5]);
    d.layers.push(l);
    let before = render(&d, d.bounds());
    d.layers.push(blur(Blur { radius: 3.0, exclude_masked: true, ..Blur::default() }));
    let after = render(&d, d.bounds());
    for (a, b) in before.px.iter().zip(&after.px) {
        assert_eq!(a[3], b[3], "alpha kept");
        if b[3] > 0.0 {
            assert!((b[0] - 1.0).abs() < 1e-5 && b[1].abs() < 1e-5 && b[2].abs() < 1e-5, "still red: {b:?}");
        }
    }
    d.layers.last_mut().unwrap().content = LayerContent::Adjustment(Adjustment::Blur(Blur { radius: 0.0, exclude_masked: true, ..Blur::default() }));
    assert_eq!(render(&d, d.bounds()).px, before.px);
}

/// Its reach counts towards the stack's apron (nested ones too); hidden or at 0 it asks for none.
#[test]
fn reach_counts_in_the_apron() {
    let mut d = scene(SampleType::U8, true);
    assert_eq!(adjust::chromatic::stack_reach(&d.layers), 12);
    d.layers.last_mut().unwrap().visible = false;
    assert_eq!(adjust::chromatic::stack_reach(&d.layers), 0);
    assert_eq!(Blur { radius: 0.0, exclude_masked: true, ..Blur::default() }.reach(), 0);
    assert_eq!(Blur { radius: 1e9, exclude_masked: true, ..Blur::default() }.reach(), 300);
    assert_eq!(Blur { radius: 8.0, exclude_masked: true, ..Blur::default() }.scaled(2.0).reach(), 12);
}

fn last_blur(d: &mut Document) -> &mut Blur {
    match &mut d.layers.last_mut().unwrap().content {
        LayerContent::Adjustment(Adjustment::Blur(b)) => b,
        other => panic!("{other:?}"),
    }
}

fn pixel_mask(size: Rect, f: impl Fn(i32, i32) -> f32) -> LayerMask {
    let mut s = photocraft_raster::Surface::new(PixelFormat::GRAY8);
    let v: Vec<f32> = (size.y0..size.y1).flat_map(|y| (size.x0..size.x1).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect();
    s.write_region(size, &v);
    LayerMask { surface: s, enabled: true, linked: true, density: 1.0, feather: 0.0 }
}

/// Every kind with settings that exercise it.
fn kinds() -> Vec<Blur> {
    let d = Blur::default();
    vec![
        Blur { radius: 4.0, ..d.clone() },
        Blur { radius: 9.0, radius_y: 2.0, linked: false, linear: true, ..d.clone() },
        Blur { kind: BlurKind::Lens, radius: 6.0, blades: 5, blade_curvature: 0.0, highlight_boost: 0.5, linear: true, ..d.clone() },
        Blur { kind: BlurKind::Lens, radius: 18.0, blades: 0, ..d.clone() },
        Blur { kind: BlurKind::Motion, distance: 15.0, angle: 30.0, ..d.clone() },
        Blur { kind: BlurKind::Spin, distance: 14.0, center: [0.3, 0.6], ..d.clone() },
        Blur { kind: BlurKind::Zoom, distance: 20.0, ..d.clone() },
        Blur { kind: BlurKind::Surface, radius: 5.0, ..d.clone() },
        Blur { kind: BlurKind::Surface, radius: 16.0, surface_threshold: 60.0, ..d },
    ]
}

/// No kind lets a masked-out subject into the background, whatever else is on, and a sub-rectangle
/// or small tile renders as the whole does (every read lies within `reach`).
#[test]
fn every_kind_keeps_the_subject_out_and_tiles_agree() {
    for b in kinds() {
        for (fill, amount) in [(0.0, false), (6.0, false), (3.0, true)] {
            let mut d = scene(SampleType::F32, true);
            *last_blur(&mut d) = Blur { fill_reach: fill, edge_threshold: 0.5, noise: 0.1, second_mask_amount: amount, ..b.clone() };
            d.layers.last_mut().unwrap().second_mask = amount.then(|| pixel_mask(d.bounds(), |x, y| (x + 2 * y) as f32 / 160.0));
            let whole = render_tiled(&d, d.bounds(), 10_000);
            for tile in [16, 64] {
                assert_eq!(render_tiled(&d, d.bounds(), tile).px, whole.px, "{b:?} fill {fill} amount {amount} tile {tile}");
            }
            let r = Rect::new(29, 17, 55, 23);
            assert_eq!(render(&d, r).px, crop(&whole, r), "{b:?}");
            last_blur(&mut d).noise = 0.0;
            let clean = render(&d, d.bounds());
            for x in [29, 50, 51] {
                let p = clean.get(x, 20);
                assert!((p[0] - 0.9).abs() < 0.03, "{b:?} fill {fill} amount {amount} x {x}: {p:?}");
            }
        }
    }
}

/// A flat picture stays flat under every kind, up to the canvas edge.
#[test]
fn every_kind_keeps_a_flat_colour() {
    for b in kinds() {
        let mut d = Document::new("flat", Size::new(50, 30), ColorMode::Rgb, SampleType::F32);
        let fmt = d.pixel_format();
        let mut l = Layer::raster("bg", fmt);
        l.surface_mut().unwrap().fill_rect(Rect::new(0, 0, 50, 30), &[0.4, 0.2, 0.6, 1.0]);
        d.layers.push(l);
        d.layers.push(blur(Blur { blur_alpha: true, ..b.clone() }));
        for p in &render(&d, d.bounds()).px {
            assert!((p[0] - 0.4).abs() < 1e-4 && (p[2] - 0.6).abs() < 1e-4 && (p[3] - 1.0).abs() < 1e-4, "{b:?}: {p:?}");
        }
    }
}

/// Half-hidden mask pixels (hair) that still hold the subject's colour: the edge threshold keeps
/// them out of the blur.
#[test]
fn the_edge_threshold_keeps_soft_edges_out() {
    let mut d = scene(SampleType::F32, true);
    // The mask starts hiding only two pixels inside the subject's edge, at 40 %.
    let hidden = |x: i32| {
        if (32..48).contains(&x) {
            0.0
        } else if (30..50).contains(&x) {
            0.4
        } else {
            1.0
        }
    };
    d.layers.last_mut().unwrap().mask = Some(pixel_mask(d.bounds(), |x, _| hidden(x)));
    let haze = render(&d, d.bounds()).get(28, 20)[0];
    last_blur(&mut d).edge_threshold = 0.5;
    let clean = render(&d, d.bounds()).get(28, 20)[0];
    assert!(haze < 0.86, "a haze without it: {haze}");
    assert!((clean - 0.9).abs() < 0.01, "none with it: {clean}");
}

/// The second mask sets the strength: black is sharp, white blurs as much as without it, and it
/// no longer hides the layer. The focal distance moves the sharp value.
#[test]
fn the_second_mask_sets_the_strength() {
    let mut d = Document::new("amount", Size::new(90, 30), ColorMode::Rgb, SampleType::F32);
    let fmt = d.pixel_format();
    let mut l = Layer::raster("stripes", fmt);
    let s = l.surface_mut().unwrap();
    s.fill_rect(Rect::new(0, 0, 90, 30), &[0.0, 0.0, 0.0, 1.0]);
    for x in (0..90).step_by(2) {
        s.fill_rect(Rect::new(x, 0, x + 1, 30), &[1.0, 1.0, 1.0, 1.0]);
    }
    d.layers.push(l);
    let sharp = render(&d, d.bounds());
    for kind in [BlurKind::Gaussian, BlurKind::Lens, BlurKind::Motion] {
        let mut d = d.clone();
        d.layers.push(blur(Blur { kind, radius: 3.0, distance: 8.0, second_mask_amount: true, ..Blur::default() }));
        d.layers.last_mut().unwrap().second_mask = Some(pixel_mask(d.bounds(), |x, _| {
            if x < 30 {
                0.0
            } else if x < 60 {
                0.2
            } else {
                1.0
            }
        }));
        let contrast = |b: &Buffer, x: i32| (b.get(x, 15)[0] - b.get(x + 1, 15)[0]).abs();
        let out = render(&d, d.bounds());
        assert_eq!(out.get(10, 15), sharp.get(10, 15), "{kind:?}: black is sharp");
        assert!(contrast(&out, 75) < 0.2, "{kind:?}: white is blurred: {}", contrast(&out, 75));
        assert!(contrast(&out, 45) > contrast(&out, 75), "{kind:?}: grey in between");
        last_blur(&mut d).focal_distance = 1.0;
        let out = render(&d, d.bounds());
        assert_eq!(out.get(80, 15), sharp.get(80, 15), "{kind:?}: white is sharp at 100 %");
        assert!(contrast(&out, 15) < 0.2, "{kind:?}: black blurred");
        // The curve: level at nothing up to half way, so the grey is sharp and white still blurs.
        let at = |input: f32, output: f32| photocraft_doc::adjust::CurvePoint { input, output };
        (last_blur(&mut d).focal_distance, last_blur(&mut d).amount_curve) = (0.0, vec![at(0.0, 0.0), at(0.5, 0.0), at(1.0, 1.0)]);
        let out = render(&d, d.bounds());
        assert_eq!(out.get(45, 15), sharp.get(45, 15), "{kind:?}: grey is sharp under the curve");
        assert!(contrast(&out, 75) < 0.2, "{kind:?}: white is blurred under the curve");
    }
}

/// A wide Gaussian done in two steps is the Gaussian: an edge blurred by it follows the error
/// function, and a bright dot under Lens is an even disc.
#[test]
fn wide_kernels_have_the_right_shape() {
    for sigma in [8.0f32, 16.0, 30.0, 100.0] {
        // Taps summed over the passes: the step response at x.
        let mut k = std::collections::BTreeMap::from([(0i32, 1.0f64)]);
        for pass in adjust::blur::kernel::line(sigma, false) {
            let mut next = std::collections::BTreeMap::new();
            for (x, w) in &k {
                for t in &pass {
                    *next.entry(x + t[0] as i32).or_insert(0.0) += w * f64::from(t[2]);
                }
            }
            k = next;
        }
        assert!(k.keys().all(|x| x.abs() <= (sigma * 3.0).ceil() as i32));
        let peak = 1.0 / (f64::from(sigma) * std::f64::consts::TAU.sqrt());
        for (x, w) in k.iter().filter(|(x, _)| (x.abs() as f32) < sigma * 2.0) {
            let want = peak * (-f64::from(x * x) / (2.0 * f64::from(sigma * sigma))).exp();
            assert!((w - want).abs() < peak * 0.02, "sigma {sigma} at {x}: {w} for {want}");
        }
    }
    let mut d = Document::new("dot", Size::new(201, 201), ColorMode::Rgb, SampleType::F32);
    let fmt = d.pixel_format();
    let mut l = Layer::raster("dot", fmt);
    let s = l.surface_mut().unwrap();
    s.fill_rect(Rect::new(0, 0, 201, 201), &[0.0, 0.0, 0.0, 1.0]);
    s.fill_rect(Rect::new(100, 100, 101, 101), &[1000.0, 1000.0, 1000.0, 1.0]);
    d.layers.push(l);
    d.layers.push(blur(Blur { kind: BlurKind::Lens, radius: 40.0, blades: 0, ..Blur::default() }));
    let out = render(&d, d.bounds());
    let flat = 1000.0 / (std::f32::consts::PI * 1600.0);
    for y in 0..201 {
        for x in 0..201 {
            let r = ((x - 100) as f32).hypot((y - 100) as f32);
            let v = out.get(x, y)[0];
            if r < 34.0 {
                assert!((v / flat - 1.0).abs() < 0.03, "inside the disc at {x},{y}: {v} for {flat}");
            } else if r > 47.0 {
                assert!(v < flat * 0.01, "outside it at {x},{y}: {v}");
            }
        }
    }
}

/// The amount curve goes through its points, never past them, and any points are safe.
#[test]
fn the_amount_curve_keeps_to_its_points() {
    let at = |input: f32, output: f32| photocraft_doc::adjust::CurvePoint { input, output };
    let table = |p: &[(f32, f32)]| Blur { amount_curve: p.iter().map(|(x, y)| at(*x, *y)).collect(), ..Blur::default() }.amount_table(101);
    assert_eq!(table(&[]), None);
    assert_eq!(table(&[(0.0, 0.0), (1.0, 1.0)]), None, "the straight line");
    let t = table(&[(0.2, 0.0), (0.4, 0.1), (0.5, 0.9), (0.8, 0.9)]).unwrap();
    for (i, want) in [(0, 0.0), (20, 0.0), (40, 0.1), (50, 0.9), (65, 0.9), (80, 0.9), (100, 0.9)] {
        assert!((t[i] - want).abs() < 1e-3, "at {i}: {}", t[i]);
    }
    assert!(t.windows(2).all(|w| w[1] >= w[0] - 1e-6), "no swing: {t:?}");
    for odd in [&[(f32::NAN, 1.0), (0.5, 0.5)][..], &[(0.5, 0.1), (0.5, 0.9), (0.5, 0.4)], &[(9.0, -4.0), (-3.0, f32::INFINITY), (0.1, 7.0)]] {
        assert!(table(odd).is_none_or(|t| t.iter().all(|v| (0.0..=1.0).contains(v))), "{odd:?}");
    }
}

/// No blur reads farther than the reach tiles are grown by.
#[test]
fn kernels_stay_inside_their_reach() {
    let canvas = Rect::new(0, 0, 300, 200);
    for kind in [BlurKind::Gaussian, BlurKind::Lens, BlurKind::Surface] {
        for radius in (1..=200).map(|i| i as f32 * 0.5) {
            for (draft, blades, radius_y) in [(false, 0, radius), (true, 6, radius), (true, 3, 2.0), (false, 5, 0.0)] {
                let b = Blur { kind, radius, radius_y, linked: false, blades, draft, ..Blur::default() };
                let mut read = [0.0f32; 2];
                for pass in adjust::blur::kernel::passes(&b, canvas) {
                    let adjust::blur::kernel::BlurPass::Taps { taps, .. } = pass else { panic!("taps") };
                    assert!((taps.iter().map(|t| t[2]).sum::<f32>() - 1.0).abs() < 1e-3, "{b:?}");
                    assert!(taps.len() <= 900, "{b:?}: {}", taps.len());
                    for (i, r) in read.iter_mut().enumerate() {
                        *r += taps.iter().fold(0.0f32, |m, t| m.max(t[i].abs()));
                    }
                }
                assert!(read[0].max(read[1]) <= b.reach() as f32, "{b:?}: reads {read:?}, reach {}", b.reach());
            }
        }
    }
}

/// Surface Blur keeps a strong edge and smooths faint texture.
#[test]
fn surface_keeps_edges() {
    let mut d = scene(SampleType::F32, false);
    d.layers.last_mut().unwrap().mask = None;
    *last_blur(&mut d) = Blur { kind: BlurKind::Surface, radius: 8.0, surface_threshold: 40.0, ..Blur::default() };
    let out = render(&d, d.bounds());
    assert!(out.get(29, 20)[0] > 0.85 && out.get(30, 20)[0] < 0.1, "{:?} {:?}", out.get(29, 20), out.get(30, 20));
}

/// Blur Transparency softens a layer's outline (inside a group too); without it alpha is kept. A
/// clipped blur keeps its base's shape.
#[test]
fn blur_transparency_softens_the_outline() {
    let mut d = Document::new("alpha", Size::new(60, 40), ColorMode::Rgb, SampleType::F32);
    let fmt = d.pixel_format();
    let mut l = Layer::raster("square", fmt);
    l.surface_mut().unwrap().fill_rect(Rect::new(20, 10, 40, 30), &[0.2, 0.7, 0.3, 1.0]);
    let soft = Blur { radius: 3.0, blur_alpha: true, ..Blur::default() };
    d.layers = vec![l.clone(), blur(soft.clone())];
    let top = render(&d, d.bounds());
    d.layers = vec![Layer::group("group", vec![l.clone(), blur(soft.clone())])];
    let group = render(&d, d.bounds());
    for (name, out) in [("top", &top), ("group", &group)] {
        let (inside, outside) = (out.get(20, 20), out.get(17, 20));
        assert!(inside[3] > 0.4 && inside[3] < 0.7, "{name}: {inside:?}");
        assert!(outside[3] > 0.05 && outside[3] < 0.3, "{name}: {outside:?}");
        assert!((outside[1] - 0.7).abs() < 0.01, "{name}: the square's colour, {outside:?}");
    }
    assert_eq!(render_tiled(&d, d.bounds(), 16).px, group.px);
    let mut clipped = blur(soft);
    clipped.clipped = true;
    d.layers = vec![l, clipped];
    let out = render(&d, d.bounds());
    assert_eq!((out.get(20, 20)[3], out.get(19, 20)[3]), (1.0, 0.0));
}

/// Hostile numbers never panic and end up in range.
#[test]
fn odd_settings_are_harmless() {
    for v in [f32::NAN, f32::INFINITY, -5.0, 1e30] {
        for kind in [BlurKind::Gaussian, BlurKind::Lens, BlurKind::Motion, BlurKind::Spin, BlurKind::Zoom, BlurKind::Surface] {
            let mut d = scene(SampleType::U8, true);
            let b = Blur {
                kind,
                radius: if v > 1e9 { 3.0 } else { v },
                fill_reach: v,
                edge_threshold: v,
                noise: v,
                focal_distance: v,
                second_mask_amount: true,
                blades: u32::MAX,
                blade_rotation: v,
                blade_curvature: v,
                highlight_threshold: v,
                highlight_boost: v,
                angle: v,
                distance: if v > 1e9 { 9.0 } else { v },
                center: [v, v],
                surface_threshold: v,
                ..Blur::default()
            };
            *last_blur(&mut d) = b;
            d.layers.last_mut().unwrap().second_mask = Some(LayerMask::reveal_all());
            assert!(render(&d, Rect::new(20, 10, 40, 20)).px.iter().flatten().all(|v| v.is_finite()), "{kind:?} {v}");
        }
    }
}
