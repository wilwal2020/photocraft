use super::*;

/// A page of line art: coverage 0..=1, drawn as anti-aliased strokes.
struct Art {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Art {
    fn new(w: usize, h: usize) -> Self {
        Art { w, h, a: vec![0.0; w * h] }
    }
    /// A straight stroke `width` px wide with round caps.
    fn line(&mut self, p: (f32, f32), q: (f32, f32), width: f32) {
        let r = width * 0.5;
        let (x0, x1) = (p.0.min(q.0) - r - 1.0, p.0.max(q.0) + r + 1.0);
        let (y0, y1) = (p.1.min(q.1) - r - 1.0, p.1.max(q.1) + r + 1.0);
        for y in (y0.max(0.0) as usize)..=(y1.max(0.0) as usize).min(self.h - 1) {
            for x in (x0.max(0.0) as usize)..=(x1.max(0.0) as usize).min(self.w - 1) {
                let d = seg_dist((x as f32, y as f32), p, q);
                let c = (r + 0.5 - d).clamp(0.0, 1.0);
                let v = &mut self.a[y * self.w + x];
                *v = v.max(c);
            }
        }
    }
    fn poly(&mut self, pts: &[(f32, f32)], width: f32, closed: bool) {
        for k in 0..pts.len() - usize::from(!closed) {
            self.line(pts[k], pts[(k + 1) % pts.len()], width);
        }
    }
    fn rect(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        for y in y0..y1 {
            for x in x0..x1 {
                self.a[y * self.w + x] = 1.0;
            }
        }
    }
    fn alpha(&self) -> Vec<u8> {
        self.a.iter().map(|v| (v * 255.0).round() as u8).collect()
    }
    fn weight(&self, o: &LineWeightOptions) -> Vec<u8> {
        line_weight(&self.alpha(), self.w, self.h, o).expect("weight")
    }
}

fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// Added coverage (sum of mask values / 255) within `r` of `c`.
fn added_near(m: &[u8], w: usize, c: (f32, f32), r: f32) -> f32 {
    m.iter()
        .enumerate()
        .filter(|(i, _)| ((i % w) as f32 - c.0).hypot((i / w) as f32 - c.1) <= r)
        .map(|(_, v)| f32::from(*v) / 255.0)
        .sum()
}

fn total(m: &[u8]) -> f32 {
    m.iter().map(|v| f32::from(*v) / 255.0).sum()
}

type Points = Vec<(f32, f32)>;

fn star(cx: f32, cy: f32, outer: f32, inner: f32) -> (Points, Points, Points) {
    let mut pts = Vec::new();
    let (mut tips, mut dents) = (Vec::new(), Vec::new());
    for k in 0..10 {
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        let r = if k % 2 == 0 { outer } else { inner };
        let p = (cx + r * a.cos(), cy + r * a.sin());
        pts.push(p);
        if k % 2 == 0 { tips.push(p) } else { dents.push(p) }
    }
    (pts, tips, dents)
}

#[test]
fn bad_sizes_and_blank_pages_add_nothing_and_never_panic() {
    let o = LineWeightOptions::default();
    assert!(line_weight(&[], 0, 0, &o).is_none());
    assert!(line_weight(&[0; 10], 4, 4, &o).is_none());
    assert!(line_weight(&[0; 16], 4, 4, &o).is_some_and(|m| m.iter().all(|v| *v == 0)));
    assert!(line_weight(&[255; 400], 20, 20, &o).is_some_and(|m| m.iter().all(|v| *v == 0)));
    let odd = LineWeightOptions { max_add: f32::NAN, join_reach: -5.0, sharp_angle: f32::INFINITY, solid_width: f32::NAN, ..o };
    let mut art = Art::new(80, 80);
    art.poly(&[(10.0, 10.0), (70.0, 10.0), (40.0, 70.0)], 5.0, true);
    assert!(line_weight(&art.alpha(), 80, 80, &odd).is_some());
    assert!(line_weight_classes(&art.alpha(), 80, 80, &odd).is_some());
}

/// The user's example: a star keeps its tips, and gets heavier where its lines meet (the inner
/// corners).
#[test]
fn a_star_keeps_its_tips_and_gets_heavier_at_its_inner_corners() {
    let mut art = Art::new(240, 240);
    let (pts, tips, dents) = star(120.0, 125.0, 90.0, 38.0);
    art.poly(&pts, 6.0, true);
    let m = art.weight(&LineWeightOptions::default());
    for d in &dents {
        // Just outside the corner, on the paper between two points.
        let out = (d.0 + (d.0 - 120.0) * 0.18, d.1 + (d.1 - 125.0) * 0.18);
        assert!(added_near(&m, 240, out, 6.0) > 4.0, "the inner corner at {d:?}: {}", added_near(&m, 240, out, 6.0));
    }
    for t in &tips {
        assert!(added_near(&m, 240, *t, 7.0) < 1.0, "the tip at {t:?}: {}", added_near(&m, 240, *t, 7.0));
    }
}

#[test]
fn a_straight_line_gets_a_little_and_a_curve_more() {
    let mut line = Art::new(300, 120);
    line.line((20.0, 60.0), (280.0, 60.0), 5.0);
    let o = LineWeightOptions::default();
    let straight = line.weight(&o);
    let mut ring = Art::new(300, 300);
    let pts: Vec<(f32, f32)> = (0..64).map(|k| k as f32 / 64.0 * std::f32::consts::TAU).map(|a| (150.0 + 41.4 * a.cos(), 150.0 + 41.4 * a.sin())).collect();
    ring.poly(&pts, 5.0, true);
    let curved = ring.weight(&o);
    // Per pixel of line: the ring is the same length as the line (260 px).
    let (s, c) = (total(&straight) / 260.0, total(&curved) / 260.0);
    assert!(s > 0.05 && s < 1.0, "the straight line: {s}");
    assert!(c > s * 2.0, "the ring {c} against the straight line {s}");
}

#[test]
fn a_z_s_corners_are_no_curve_but_an_s_s_bends_are() {
    let o = LineWeightOptions { straight: 0.0, joins: 0.0, curves: 1.0, max_add: 4.0, ..LineWeightOptions::default() };
    // A Z: two sharp corners joined by straight strokes.
    let mut z = Art::new(320, 220);
    z.poly(&[(30.0, 40.0), (290.0, 40.0), (30.0, 180.0), (290.0, 180.0)], 5.0, false);
    // An S: two round bends of radius 50.
    let mut s = Art::new(320, 320);
    let mut pts = Vec::new();
    for k in 0..=40 {
        let a = std::f32::consts::FRAC_PI_2 + k as f32 / 40.0 * std::f32::consts::PI;
        pts.push((160.0 + 50.0 * a.cos(), 110.0 - 50.0 * a.sin()));
    }
    for k in 1..=40 {
        let a = std::f32::consts::FRAC_PI_2 - k as f32 / 40.0 * std::f32::consts::PI;
        pts.push((160.0 + 50.0 * a.cos(), 210.0 - 50.0 * a.sin()));
    }
    s.poly(&pts, 5.0, false);
    let (zt, st) = (total(&z.weight(&o)), total(&s.weight(&o)));
    // Per pixel of line: the Z is about 2 × 260 + 295 long, the S 2 × 157.
    let (zp, sp) = (zt / 815.0, st / 314.0);
    assert!(sp > 1.0, "the S's bends: {sp}");
    assert!(zp < sp * 0.15, "the Z {zp} against the S {sp}");
}

#[test]
fn pixel_steps_in_a_nearly_flat_line_make_no_bumps() {
    // A 3 px line rising 1 px every 60 px: its edge steps, but it is straight.
    let mut art = Art::new(400, 60);
    art.line((20.0, 26.0), (380.0, 32.0), 3.0);
    let o = LineWeightOptions { straight: 0.0, joins: 0.0, curves: 1.0, max_add: 6.0, ..LineWeightOptions::default() };
    let m = art.weight(&o);
    // Nothing grows out past the line's edge anywhere along it (a bump would): what is added
    // stays within its soft edge pixels.
    let a = art.alpha();
    let out = |x: usize| (0..60).map(|y| y * 400 + x).filter(|&i| a[i] < 64).map(|i| f32::from(m[i]) / 255.0).sum::<f32>();
    let most = (40..360).map(out).fold(0f32, f32::max);
    assert!(most < 0.5, "the most one column grows past the edge: {most}");
}

#[test]
fn a_join_gets_heavier_and_its_corners_fill() {
    let mut art = Art::new(260, 200);
    art.line((20.0, 60.0), (240.0, 60.0), 5.0);
    art.line((130.0, 60.0), (130.0, 190.0), 5.0); // a T
    let o = LineWeightOptions { straight: 0.0, curves: 0.0, ..LineWeightOptions::default() };
    let m = art.weight(&o);
    // The corners either side of the stem.
    assert!(added_near(&m, 260, (135.0, 65.0), 3.0) > 1.0, "the right corner");
    assert!(added_near(&m, 260, (125.0, 65.0), 3.0) > 1.0, "the left corner");
    // Heavier by the join than far along.
    let near = added_near(&m, 260, (130.0, 75.0), 8.0);
    let far = added_near(&m, 260, (130.0, 160.0), 8.0);
    assert!(near > far + 2.0, "near {near}, far {far}");
}

#[test]
fn a_join_thickens_only_on_the_side_the_lines_meet() {
    // A T: the bar thickens under it, by the stem, and not on top (no bump over the join).
    let mut art = Art::new(260, 200);
    art.line((20.0, 60.0), (240.0, 60.0), 5.0);
    art.line((130.0, 60.0), (130.0, 190.0), 5.0);
    let o = LineWeightOptions { straight: 0.0, curves: 0.0, ..LineWeightOptions::default() };
    let m = art.weight(&o);
    let under = added_near(&m, 260, (118.0, 64.0), 2.0);
    // Above the bar's top edge, by the join: nothing grows out past it.
    let a = art.alpha();
    let over: f32 = (40..58).flat_map(|y| (110..150).map(move |x| y * 260 + x)).filter(|&i| a[i] < 64).map(|i| f32::from(m[i]) / 255.0).sum();
    assert!(under > 1.0, "under the bar: {under}");
    // At most a faint trace of the soft edge (a bump over the join was several pixels' worth).
    assert!(over < 2.0, "over the bar: {over}");
}

#[test]
fn where_two_lines_run_together_the_corner_fills_along_them() {
    // A narrow V (20°): the wedge between its arms fills well out from the point.
    let mut art = Art::new(260, 160);
    art.line((30.0, 80.0), (230.0, 80.0 - 200.0 * 10f32.to_radians().tan()), 3.0);
    art.line((30.0, 80.0), (230.0, 80.0 + 200.0 * 10f32.to_radians().tan()), 3.0);
    art.line((10.0, 80.0), (30.0, 80.0), 3.0); // a tail, so the point is a join
    let m = art.weight(&LineWeightOptions { straight: 0.0, curves: 0.0, ..LineWeightOptions::default() });
    assert!(added_near(&m, 260, (45.0, 80.0), 2.0) > 3.0, "in the wedge near its point");
}

#[test]
fn faint_grey_lines_are_lines_and_what_they_gain_is_as_grey() {
    let mut art = Art::new(300, 80);
    art.line((20.0, 40.0), (280.0, 40.0), 3.0);
    let grey: Vec<u8> = art.alpha().iter().map(|a| (u16::from(*a) * 90 / 255) as u8).collect();
    let o = LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() };
    let m = line_weight(&grey, 300, 80, &o).unwrap();
    let most = m.iter().copied().max().unwrap_or(0);
    assert!(most > 40, "it grows: {most}");
    assert!(most <= 95, "no darker than the line: {most}");
}

/// The traced line art is kept for the next run (a slider moved), but only for the same line art
/// and Solid Width: after other art, the first art's weight is what it was.
#[test]
fn the_traced_line_art_is_kept_only_for_the_same_art() {
    let mut t = Art::new(160, 120);
    t.line((20.0, 30.0), (140.0, 30.0), 4.0);
    t.line((80.0, 30.0), (80.0, 100.0), 4.0);
    let mut z = Art::new(160, 120);
    z.poly(&[(20.0, 20.0), (140.0, 20.0), (20.0, 100.0), (140.0, 100.0)], 4.0, false);
    let o = LineWeightOptions::default();
    let run = |art: &Art, o: &LineWeightOptions| line_weight(&art.alpha(), art.w, art.h, o).expect("weight");
    let first = run(&t, &o);
    assert_eq!(run(&t, &o), first);
    assert!(total(&run(&t, &LineWeightOptions { strength: 2.0, ..o })) > total(&first) * 1.2, "a slider still counts");
    assert_ne!(run(&z, &o), first);
    assert_eq!(run(&t, &o), first);
    let narrow = LineWeightOptions { solid_width: 3.0, ..o };
    let solid = run(&t, &narrow);
    assert!(total(&solid) < total(&first) * 0.5, "4 px lines are solid at a Solid Width of 3");
    assert_eq!(run(&t, &o), first);
}

/// Solid black with white highlights in it and a line running down beside it into it (user
/// report, 2026-12-05): the highlights and the thin white gap stay open and the black's edge
/// doesn't grow, though the centre lines round the highlights look like lines.
#[test]
fn solid_black_its_highlights_and_a_gap_beside_it_are_left_alone() {
    let mut art = Art::new(240, 200);
    art.rect(20, 10, 130, 190);
    art.line((180.0, 10.0), (133.0, 190.0), 3.0);
    // Highlights: slanted white slits, as in black hair.
    for k in 0..2 {
        let x = 50.0 + k as f32 * 38.0;
        let (p, q) = ((x, 50.0), (x + 6.0, 150.0));
        for y in 0..art.h {
            for xx in 20..130 {
                if seg_dist((xx as f32, y as f32), p, q) < 1.5 {
                    art.a[y * art.w + xx] = 0.0;
                }
            }
        }
    }
    // And specks of white in it (grain), too big to count as pinholes.
    let mut seed = 7u32;
    for _ in 0..40 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let (x, y) = (24 + (seed >> 8) as usize % 100, 14 + (seed >> 20) as usize % 170);
        for yy in y..y + 5 {
            for xx in x..x + 5 {
                art.a[yy * art.w + xx] = 0.0;
            }
        }
    }
    let alpha = art.alpha();
    let m = line_weight(&alpha, art.w, art.h, &LineWeightOptions::default()).unwrap();
    // Paper inside the black (the highlights) and within 5 px of its edge (the gap).
    let mut filled = 0.0;
    for y in 10..190 {
        for x in 20..135 {
            let i = y * art.w + x;
            if alpha[i] < 64 {
                filled += f32::from(m[i]) / 255.0;
            }
        }
    }
    assert!(filled < 3.0, "white in and beside the black fills: {filled}");
}

#[test]
fn line_ends_keep_their_shape() {
    let mut art = Art::new(320, 80);
    art.line((20.0, 40.0), (300.0, 40.0), 5.0);
    let o = LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() };
    let m = art.weight(&o);
    assert!(added_near(&m, 320, (160.0, 40.0), 10.0) > 3.0, "the middle grows");
    // The cap itself; the line widens to its full weight over End Keep from there.
    assert!(added_near(&m, 320, (17.5, 40.0), 3.0) < 0.5, "the left end: {}", added_near(&m, 320, (17.5, 40.0), 3.0));
    assert!(added_near(&m, 320, (302.5, 40.0), 3.0) < 0.5, "the right end");
}

#[test]
fn hatching_is_left_alone() {
    let mut art = Art::new(200, 160);
    for k in 0..10 {
        let x = 30.0 + k as f32 * 8.0;
        art.line((x, 40.0), (x + 25.0, 110.0), 2.5);
    }
    let m = art.weight(&LineWeightOptions::default());
    assert!(total(&m) < 3.0, "added {}", total(&m));
    let off = LineWeightOptions { skip_hatching: false, straight: 0.5, ..LineWeightOptions::default() };
    assert!(total(&art.weight(&off)) > 10.0, "with Leave Hatching off it grows");
}

#[test]
fn cross_hatching_is_left_alone() {
    let mut art = Art::new(200, 200);
    for k in 0..12 {
        let t = 40.0 + k as f32 * 7.0;
        art.line((t, 40.0), (t, 120.0), 2.0);
        art.line((40.0, t), (120.0, t), 2.0);
    }
    let m = art.weight(&LineWeightOptions::default());
    // A few webs at the patch's rim at most.
    assert!(total(&m) < 25.0, "added {}", total(&m));
}

#[test]
fn an_outline_that_hatching_runs_into_still_gets_weight() {
    // An outline with short hatching strokes hanging off it every few pixels: the outline's
    // pieces between the strokes are short and close to many joins, like a grid's, but it is
    // still a line.
    let mut art = Art::new(320, 120);
    art.line((20.0, 30.0), (300.0, 30.0), 4.0);
    for k in 0..30 {
        let x = 30.0 + k as f32 * 9.0;
        art.line((x, 30.0), (x + 6.0, 70.0), 1.8);
    }
    let o = LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() };
    let classes = line_weight_classes(&art.alpha(), art.w, art.h, &o).unwrap();
    let at = |x: usize, y: usize| classes[y * art.w + x];
    assert_eq!(at(160, 30), Class::Line.color(), "the outline");
    let m = art.weight(&o);
    assert!(added_near(&m, art.w, (160.0, 30.0), 12.0) > 5.0, "the outline gets weight");
}

/// A cuff's ridges: short curved strokes between two lines, close together. Their joins are T's,
/// not crossings, so they're lines and get weight, and the small white cells between them don't
/// make the patch solid black (user report: outertest's cuffs).
#[test]
fn a_ladder_of_ridges_between_two_lines_is_not_cross_hatching_or_solid() {
    let mut art = Art::new(300, 140);
    art.line((20.0, 40.0), (280.0, 40.0), 4.0);
    art.line((20.0, 66.0), (280.0, 66.0), 4.0);
    for k in 0..12 {
        let x = 60.0 + k as f32 * 15.0;
        art.poly(&[(x, 40.0), (x + 5.0, 53.0), (x, 66.0)], 3.0, false);
    }
    let o = LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() };
    let classes = line_weight_classes(&art.alpha(), art.w, art.h, &o).unwrap();
    let rung = classes[53 * art.w + 155 + 5];
    assert_ne!(rung, Class::CrossHatching.color(), "a ridge");
    assert_ne!(classes[40 * art.w + 150], Class::CrossHatching.color(), "the line the ridges hang off");
    let m = art.weight(&o);
    assert!(added_near(&m, art.w, (150.0, 37.0), 6.0) > 3.0, "the outer line gets weight: {}", added_near(&m, art.w, (150.0, 37.0), 6.0));
    let off = art.weight(&LineWeightOptions { skip_solid: false, ..o });
    assert!(total(&m) > total(&off) * 0.8, "Solid Black takes little: {} of {}", total(&m), total(&off));
}

#[test]
fn tone_dots_and_solid_black_are_left_alone() {
    let mut art = Art::new(220, 120);
    for y in 0..8 {
        for x in 0..8 {
            art.line((20.0 + x as f32 * 7.0, 20.0 + y as f32 * 7.0), (20.0 + x as f32 * 7.0, 20.0 + y as f32 * 7.0), 3.5);
        }
    }
    art.rect(120, 20, 200, 100);
    let m = art.weight(&LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() });
    assert!(total(&m) < 2.0, "added {}", total(&m));
}

#[test]
fn lines_thinner_than_the_least_width_are_left_alone() {
    let mut art = Art::new(300, 80);
    art.line((20.0, 40.0), (280.0, 40.0), 1.0);
    let o = LineWeightOptions { straight: 1.0, min_width: 2.0, ..LineWeightOptions::default() };
    assert!(total(&art.weight(&o)) < 1.0);
}

#[test]
fn grow_outward_thickens_the_outside_of_a_shape_and_inward_its_inside() {
    let mut art = Art::new(200, 200);
    art.poly(&[(50.0, 50.0), (150.0, 50.0), (150.0, 150.0), (50.0, 150.0)], 5.0, true);
    let o = LineWeightOptions { straight: 0.8, joins: 0.0, curves: 0.0, ..LineWeightOptions::default() };
    let side = |m: &[u8]| (added_near(m, 200, (100.0, 45.0), 3.0), added_near(m, 200, (100.0, 55.0), 3.0));
    let (out_o, in_o) = side(&art.weight(&LineWeightOptions { grow: Side::Outward, ..o }));
    let (out_i, in_i) = side(&art.weight(&LineWeightOptions { grow: Side::Inward, ..o }));
    assert!(out_o > in_o + 1.0, "outward: outside {out_o}, inside {in_o}");
    assert!(in_i > out_i + 1.0, "inward: outside {out_i}, inside {in_i}");
}

#[test]
fn the_detection_view_colours_lines_and_hatching_apart() {
    let mut art = Art::new(260, 200);
    art.line((20.0, 30.0), (240.0, 30.0), 5.0);
    for k in 0..8 {
        let x = 40.0 + k as f32 * 8.0;
        art.line((x, 90.0), (x + 20.0, 160.0), 2.5);
    }
    let c = line_weight_classes(&art.alpha(), 260, 200, &LineWeightOptions::default()).expect("classes");
    assert_eq!(c[30 * 260 + 130], Class::Line.color());
    let hatch = c[125 * 260 + 82];
    assert_eq!(hatch, Class::Hatching.color(), "a hatching stroke");
    assert_eq!(c[5], [0; 4], "paper");
}

/// Prints the analysis of a drawing (run with --ignored --nocapture while tuning).
fn dump(art: &Art, o: &LineWeightOptions) {
    let a = analyse(&art.alpha(), art.w, art.h, o).expect("analysis");
    for (k, b) in a.branches.iter().enumerate() {
        let nd = |n: Option<usize>| n.and_then(|n| a.nodes.get(n)).map_or("-".to_string(), |n| format!("{}({:.0},{:.0})", if n.junction { if n.dense { "J*" } else { "J" } } else { "E" }, n.x, n.y));
        let cs: Vec<String> = corners(b).iter().map(|c| format!("{:.0}@({:.0},{:.0})", c.angle, b.pos[c.at].0, b.pos[c.at].1)).collect();
        println!("#{k} {:?} len {:.0} width {:.1} closed {} {} -> {} corners {:?}", b.class, b.len(), b.width, b.closed, nd(b.start), nd(b.end), cs);
    }
}

#[test]
#[ignore]
fn dump_cases() {
    let o = LineWeightOptions::default();
    let mut art = Art::new(320, 80);
    art.line((20.0, 40.0), (300.0, 40.0), 5.0);
    println!("-- line"); dump(&art, &o);
    let mut art = Art::new(240, 240);
    let (pts, _, _) = star(120.0, 125.0, 90.0, 38.0);
    art.poly(&pts, 6.0, true);
    println!("-- star"); dump(&art, &o);
    let mut art = Art::new(200, 160);
    for k in 0..10 { let x = 30.0 + k as f32 * 8.0; art.line((x, 40.0), (x + 25.0, 110.0), 2.5); }
    println!("-- hatching"); dump(&art, &o);
}

/// A stroke leaving a line at 15° (hair strands meeting), with the user's heavy settings: the
/// weight into the narrow corner between them stays in it. It grew straight out from near the
/// corner's tip, over the other stroke, and stood out past it as a small spike (user report,
/// 2026-12-05: spikes along hair and a shoulder).
#[test]
fn weight_into_a_narrow_corner_does_not_stand_out_past_the_other_stroke() {
    let mut art = Art::new(200, 140);
    let a = 15f32.to_radians();
    art.line((10.0, 70.0), (190.0, 70.0), 5.0);
    art.line((100.0, 70.0), (100.0 + 90.0 * a.cos(), 70.0 - 90.0 * a.sin()), 5.0);
    let o = LineWeightOptions {
        strength: 2.06,
        max_add: 4.35,
        joins: 0.675,
        join_reach: 48.2,
        sharp_angle: 35.2,
        curves: 0.76,
        smoothing: 0.18,
        straight: 0.074,
        curve_side: Side::Inward,
        grow: Side::Outward,
        end_keep: 33.1,
        skip_hatching: false,
        hatching_sensitivity: 0.05,
        skip_cross_hatching: false,
        solid_width: 27.9,
        ..LineWeightOptions::default()
    };
    let m = art.weight(&o);
    for x in 110..=135usize {
        // The slanted stroke's outer edge here; above it by more than a pixel is past it.
        let edge = 70.0 - (x as f32 - 100.0) * a.tan() - 3.0;
        for y in (0..art.h).take_while(|&y| (y as f32) < edge - 1.0) {
            assert!(m[y * art.w + x] <= 100, "added past the stroke at ({x}, {y}): {}", m[y * art.w + x]);
        }
    }
}


/// A line that turns back before it reaches a join: the join's clip (which keeps the weight
/// from bulging past the join) faced back along the last stretch only, so it cut off the whole
/// rest of the line, which got no weight at all (user report, 2026-12-05: lines left alone on
/// a page of hands).
#[test]
fn a_line_that_turns_back_into_a_join_still_gets_weight_along_its_length() {
    let mut art = Art::new(240, 200);
    // Along the top, down, then back left into the join.
    art.poly(&[(20.0, 40.0), (190.0, 40.0), (190.0, 100.0), (150.0, 100.0)], 5.0, false);
    art.line((150.0, 100.0), (150.0, 190.0), 5.0);
    art.line((150.0, 100.0), (210.0, 170.0), 5.0);
    let m = art.weight(&LineWeightOptions { straight: 1.0, ..LineWeightOptions::default() });
    for x in [40.0, 80.0, 120.0] {
        let got = added_near(&m, art.w, (x, 40.0), 6.0);
        assert!(got > 1.0, "weight along the top at x {x}: {got}");
    }
}

/// The outer outline (user request: an outer outline from a selection of the flats): a box
/// whose inside is given gains weight on its outside only, and a line leaving it for the middle
/// starts heavy and fades inward. Without the inside, nothing.
#[test]
fn the_outer_outline_thickens_outward_and_lines_leaving_it_fade_inward() {
    let (w, h) = (200usize, 140usize);
    let mut art = Art::new(w, h);
    art.poly(&[(40.0, 30.0), (160.0, 30.0), (160.0, 110.0), (40.0, 110.0)], 3.0, true);
    art.line((100.0, 30.0), (100.0, 95.0), 3.0);
    let inside: Vec<f32> = (0..w * h).map(|i| if (40..=160).contains(&(i % w)) && (30..=110).contains(&(i / w)) { 1.0 } else { 0.0 }).collect();
    let o = LineWeightOptions {
        joins: 0.0,
        curves: 0.0,
        straight: 0.0,
        outline: 3.0,
        outline_inward: 0.6,
        outline_reach: 30.0,
        ..LineWeightOptions::default()
    };
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
    let boxed = |x: std::ops::Range<usize>, y: std::ops::Range<usize>| y.flat_map(|yy| x.clone().map(move |xx| (xx, yy))).map(|(xx, yy)| f32::from(m[yy * w + xx]) / 255.0).sum::<f32>();
    // The top runs along y 28.5..31.5: 3 px above it gain the outline, inside nothing.
    let (out, into) = (boxed(60..80, 26..28), boxed(60..80, 32..35));
    assert!(out > 36.0, "outside the top: {out}");
    assert!(into < 3.0, "inside the top: {into}");
    // Left of the box's left side and right of its right side too.
    let (left, right) = (boxed(36..38, 60..80), boxed(163..165, 60..80));
    assert!(left > 36.0 && right > 36.0, "the sides: {left} {right}");
    // The line in from the top (x 98.5..101.5): heavy by the outline, fading along it.
    let near = boxed(95..98, 34..44) + boxed(102..105, 34..44);
    let far = boxed(95..98, 70..80) + boxed(102..105, 70..80);
    assert!(near > 8.0, "the line leaving the outline, by it: {near}");
    assert!(far < near * 0.3, "and further in: {far} (by the outline {near})");
    // No inside, no outline.
    assert!(total(&line_weight_in(&art.alpha(), w, h, &o, None, None).expect("weight")) < 1.0);
}

/// The box of the outline tests, and its inside from `y0`..=`y1` (x 40..=160 grown alike).
fn outline_box() -> (Art, LineWeightOptions) {
    let mut art = Art::new(200, 140);
    art.poly(&[(40.0, 30.0), (160.0, 30.0), (160.0, 110.0), (40.0, 110.0)], 3.0, true);
    let o = LineWeightOptions { joins: 0.0, curves: 0.0, straight: 0.0, outline: 3.0, ..LineWeightOptions::default() };
    (art, o)
}

fn inside_rect(w: usize, h: usize, x: (usize, usize), y: (usize, usize)) -> Vec<f32> {
    (0..w * h).map(|i| if (x.0..=x.1).contains(&(i % w)) && (y.0..=y.1).contains(&(i / w)) { 1.0 } else { 0.0 }).collect()
}

fn box_sum(m: &[u8], w: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> f32 {
    y.flat_map(|yy| x.clone().map(move |xx| (xx, yy))).map(|(xx, yy)| f32::from(m[yy * w + xx]) / 255.0).sum()
}

/// Flats a few pixels short of the line, or running on past it, still give the outline (user
/// report: parts of the outline got none).
#[test]
fn the_outer_outline_holds_where_the_flats_miss_the_line_by_a_few_pixels() {
    let (art, o) = outline_box();
    let (w, h) = (art.w, art.h);
    for (name, inside) in [("short of it", inside_rect(w, h, (43, 157), (33, 107))), ("past it", inside_rect(w, h, (35, 165), (25, 115)))] {
        let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
        let (out, into) = (box_sum(&m, w, 60..80, 26..28), box_sum(&m, w, 60..80, 32..35));
        assert!(out > 36.0, "flats {name}: outside the top {out}");
        assert!(into < 3.0, "flats {name}: inside the top {into}");
        let (left, right) = (box_sum(&m, w, 36..38, 60..80), box_sum(&m, w, 163..165, 60..80));
        assert!(left > 36.0 && right > 36.0, "flats {name}: the sides {left} {right}");
    }
    // A gap in the flats just inside the line (a pocket the fill missed) is filled in.
    let mut gappy = inside_rect(w, h, (40, 160), (30, 110));
    for y in 31..40 {
        for x in 60..80 {
            gappy[y * w + x] = 0.0;
        }
    }
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&gappy)).expect("weight");
    assert!(box_sum(&m, w, 60..80, 26..28) > 36.0, "above a gap in the flats: {}", box_sum(&m, w, 60..80, 26..28));
    // A line out on the paper a few pixels from the flats is not on the outline.
    let mut art2 = Art::new(w, h);
    art2.line((40.0, 30.0), (160.0, 30.0), 3.0);
    let m = line_weight_in(&art2.alpha(), w, h, &o, None, Some(&inside_rect(w, h, (40, 160), (37, 110)))).expect("weight");
    assert!(total(&m) < 3.0, "a line beside the flats: {}", total(&m));
}

/// Along a gently slanting outline (stepping a pixel every ten or so) the outer outline is as
/// thick at each step as between them (user report, outertest 2: one-pixel slits cut into it
/// at each step; the line's own far edge was taken for another line's).
#[test]
fn the_outer_outline_has_no_slits_at_the_steps_of_a_slanting_line() {
    let (w, h) = (220usize, 140usize);
    // The bottom of a shape, slanting down to the right; the outside is below it.
    let low = |x: usize| 100 + (x - 40) * 11 / 100;
    // Drawn by hand: whole rows of ink stepping down, a faint pixel either side.
    for rows in [3usize, 4, 5] {
        let mut art = Art::new(w, h);
        art.poly(&[(40.0, low(40) as f32), (40.0, 20.0), (180.0, 20.0), (180.0, low(180) as f32)], 4.0, false);
        for x in 40..=180usize {
            let y0 = low(x);
            for y in y0 - 1..=y0 + rows {
                let v = if y < y0 || y == y0 + rows { 0.35 } else { 1.0 };
                art.a[y * w + x] = art.a[y * w + x].max(v);
            }
        }
        let inside: Vec<f32> = (0..w * h).map(|i| (i % w, i / w)).map(|(x, y)| if (40..=180).contains(&x) && y >= 20 && y <= low(x) + rows { 1.0 } else { 0.0 }).collect();
        let o = LineWeightOptions { joins: 0.0, curves: 0.0, straight: 0.0, outline: 4.0, outline_taper: 0.0, ..LineWeightOptions::default() };
        let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
        // The weight below the line, column by column, away from the corners.
        let cols: Vec<f32> = (70..150).map(|x| (low(x) + rows..h).map(|y| f32::from(m[y * w + x]) / 255.0).sum()).collect();
        let (least, most) = cols.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(least > most * 0.7, "{rows} rows: thinnest column {least}, thickest {most}: {cols:?}");
    }
}

/// Solid black inside, close by the outline (dense hatching inside a shape), doesn't take the
/// outline away (user report: a hatched hair tie got none).
#[test]
fn the_outer_outline_runs_on_past_solid_black_inside() {
    let (mut art, mut o) = outline_box();
    art.rect(60, 34, 140, 100);
    o.solid_width = 8.0;
    let (w, h) = (art.w, art.h);
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside_rect(w, h, (40, 160), (30, 110)))).expect("weight");
    let (by_solid, clear) = (box_sum(&m, w, 80..120, 26..28), box_sum(&m, w, 80..120, 104..106));
    assert!(by_solid > clear * 0.9, "above the solid {by_solid}, below the box {clear}");
}

/// The outline tapers into a sharp point rather than rounding it off, and into a line's free
/// end (user request: points get a proper point).
#[test]
fn the_outer_outline_tapers_into_points() {
    let (w, h) = (200usize, 160usize);
    let mut art = Art::new(w, h);
    let tip = (100.0, 20.0);
    art.poly(&[(70.0, 140.0), tip, (130.0, 140.0)], 3.0, true);
    // Inside the spike.
    let inside: Vec<f32> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let half = (y - tip.1) / (140.0 - tip.1) * 30.0;
            if (tip.1..=140.0).contains(&y) && (x - 100.0).abs() <= half { 1.0 } else { 0.0 }
        })
        .collect();
    let base = LineWeightOptions { joins: 0.0, curves: 0.0, straight: 0.0, outline: 3.0, ..LineWeightOptions::default() };
    let weight = |taper: f32| line_weight_in(&art.alpha(), w, h, &LineWeightOptions { outline_taper: taper, ..base }, None, Some(&inside)).expect("weight");
    let (sharp, round) = (weight(16.0), weight(0.0));
    // Over the spike's first 16 px: much less; the point itself (where the two sides run
    // together, the sliver between them included) next to nothing.
    let (near_s, near_r) = (box_sum(&sharp, w, 80..120, 18..36), box_sum(&round, w, 80..120, 18..36));
    assert!(near_s < near_r * 0.5, "by the point, tapered {near_s}, not {near_r}");
    let (tip_s, tip_r) = (box_sum(&sharp, w, 90..110, 18..31), box_sum(&round, w, 90..110, 18..31));
    assert!(tip_s < tip_r * 0.4, "at the point, tapered {tip_s}, not {tip_r}");
    // Well down the sides it is all there.
    let (side_s, side_r) = (box_sum(&sharp, w, 60..100, 90..100), box_sum(&round, w, 60..100, 90..100));
    assert!(side_s > side_r * 0.95, "the sides keep it: {side_s} {side_r}");
}

/// Where a line inside merges into the outline at a sharp angle (a Y), the outline runs on past
/// the join as thick as either side of it: only a point sticking out tapers (user report,
/// outertest 2: it thinned into the join and came back square on the line beyond).
#[test]
fn the_outer_outline_runs_straight_on_past_a_line_merging_into_it() {
    let (w, h) = (160usize, 160usize);
    let mut art = Art::new(w, h);
    art.line((60.0, 10.0), (60.0, 150.0), 3.0);
    art.line((60.0, 90.0), (100.0, 10.0), 3.0);
    let inside: Vec<f32> = (0..w * h).map(|i| if i % w >= 61 && (10..=150).contains(&(i / w)) { 1.0 } else { 0.0 }).collect();
    let o = LineWeightOptions { joins: 0.0, curves: 0.0, straight: 0.0, outline: 3.0, outline_taper: 30.0, ..LineWeightOptions::default() };
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
    // The weight left of the outline, row by row, away from its free ends (it tapers into them).
    let rows: Vec<f32> = (45..115).map(|y| box_sum(&m, w, 50..59, y..y + 1)).collect();
    let (least, most) = rows.iter().fold((f32::MAX, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!(least > most * 0.8, "thinnest row {least}, thickest {most}: {rows:?}");
}

/// The same with the outline's outside to the right and heavier, slanting lines, whose centre
/// line runs off their middle (user report, outertest 2: the outline pulled in toward the join,
/// as the look for paper beside the line started on the line's own ink).
#[test]
fn the_outer_outline_holds_up_to_a_merge_whichever_side_it_is_on() {
    let (w, h) = (160usize, 160usize);
    for width in [3.0f32, 4.0, 5.0, 6.0] {
        for slant in [0.0f32, 9.0] {
            let at = |y: f32| 100.0 + slant * (y - 10.0) / 140.0;
            let mut art = Art::new(w, h);
            art.line((at(10.0), 10.0), (at(150.0), 150.0), width);
            art.line((at(90.0), 90.0), (60.0, 10.0), width);
            let inside: Vec<f32> = (0..w * h).map(|i| if ((i % w) as f32) < at((i / w) as f32) && (10..=150).contains(&(i / w)) { 1.0 } else { 0.0 }).collect();
            let o = LineWeightOptions { joins: 0.0, curves: 0.0, straight: 0.0, outline: 3.0, outline_taper: 30.0, ..LineWeightOptions::default() };
            let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
            // What shows: over the line's soft edge the weight shows only where the ink leaves it.
            let a = art.alpha();
            let shown = |x: usize, y: usize| f32::from(m[y * w + x]) / 255.0 * (1.0 - f32::from(a[y * w + x]) / 255.0);
            let rows: Vec<f32> = (45..115).map(|y| { let x = at(y as f32) as usize; (x - 1..x + 14).map(|xx| shown(xx, y)).sum() }).collect();
            let mut sorted = rows.clone();
            sorted.sort_by(f32::total_cmp);
            let (least, typical, most) = (sorted[0], sorted[sorted.len() / 2], sorted[sorted.len() - 1]);
            // No dip toward the join; a little more right at it (the outline round the corner the
            // two lines make) is as it was.
            assert!(least > typical * 0.85 && most < typical * 1.4, "width {width}, slant {slant}: rows {least}..{most}, typically {typical}: {rows:?}");
        }
    }
}

/// Heavier on the side away from the light: lit from the top, the bottom's outline is heavier
/// than the top's.
#[test]
fn the_outer_outline_is_heavier_away_from_the_light() {
    let (art, o) = outline_box();
    let (w, h) = (art.w, art.h);
    let inside = inside_rect(w, h, (40, 160), (30, 110));
    let o = LineWeightOptions { outline_light: 90.0, outline_shade: 0.8, ..o };
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
    let (top, bottom) = (box_sum(&m, w, 60..140, 20..29), box_sum(&m, w, 60..140, 112..121));
    assert!(bottom > top * 2.5, "bottom {bottom}, top {top}");
    // And swelling along it changes it from place to place.
    let o = LineWeightOptions { outline_vary: 1.0, outline_vary_length: 30.0, ..outline_box().1 };
    let m = line_weight_in(&art.alpha(), w, h, &o, None, Some(&inside)).expect("weight");
    let parts: Vec<f32> = (0..4).map(|k| box_sum(&m, w, 45 + k * 28..70 + k * 28, 20..29)).collect();
    let (lo, hi) = parts.iter().fold((f32::MAX, 0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    assert!(hi > lo * 1.3, "along the top: {parts:?}");
}

