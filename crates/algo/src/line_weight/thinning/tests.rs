use super::*;

/// A page of anti-aliased round-capped strokes, coverage 0..=1.
struct Page {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

impl Page {
    fn new(w: usize, h: usize) -> Self {
        Page { w, h, a: vec![0.0; w * h] }
    }
    fn line(&mut self, p: (f32, f32), q: (f32, f32), width: f32) {
        let r = width * 0.5;
        for y in 0..self.h {
            for x in 0..self.w {
                let c = (r + 0.5 - seg_dist((x as f32, y as f32), p, q)).clamp(0.0, 1.0);
                let v = &mut self.a[y * self.w + x];
                *v = v.max(c);
            }
        }
    }
    fn alpha(&self) -> Vec<u8> {
        self.a.iter().map(|v| (v * 255.0).round() as u8).collect()
    }
    fn thin(&self, o: &LineThinOptions) -> Vec<u8> {
        line_thin(&self.alpha(), self.w, self.h, o, None).expect("thinning")
    }
    /// The line art left after `cut`: coverage 0..=1.
    fn left(&self, cut: &[u8]) -> Vec<f32> {
        self.alpha().iter().zip(cut).map(|(a, c)| f32::from(*a) / 255.0 * (1.0 - f32::from(*c) / 255.0)).collect()
    }
}

/// The ink summed down column `x` from `y0` to `y1`: a horizontal line's width there.
fn column(v: &[f32], w: usize, x: usize, y0: usize, y1: usize) -> f32 {
    (y0..y1).map(|y| v[y * w + x]).sum()
}

fn no_taper() -> LineThinOptions {
    LineThinOptions { end_taper: 0.0, keep_joins: 0.0, ..LineThinOptions::default() }
}

#[test]
fn a_wide_line_loses_the_amount_from_its_width() {
    let mut p = Page::new(160, 60);
    p.line((20.0, 30.0), (140.0, 30.0), 8.0);
    let o = LineThinOptions { amount: 4.0, full_width: 8.0, ..no_taper() };
    let left = p.left(&p.thin(&o));
    let before = column(&p.a, p.w, 80, 10, 50);
    let after = column(&left, p.w, 80, 10, 50);
    assert!((before - after - 4.0).abs() <= 1.0, "width {before} -> {after}");
    // Both sides alike: the line stays where it was.
    let centre = |v: &[f32]| (10..50).map(|y| v[y * p.w + 80] * y as f32).sum::<f32>() / column(v, p.w, 80, 10, 50);
    assert!((centre(&left) - 30.0).abs() < 0.5);
}

#[test]
fn nothing_to_take_leaves_the_line_art_as_it_is() {
    let mut p = Page::new(120, 60);
    p.line((10.0, 30.0), (110.0, 30.0), 6.0);
    p.line((60.0, 30.0), (60.0, 55.0), 6.0);
    let o = LineThinOptions { amount: 0.0, end_taper: 0.0, ..LineThinOptions::default() };
    assert!(p.thin(&o).iter().all(|v| *v == 0));
}

#[test]
fn lines_thinner_than_the_least_width_are_left_alone() {
    let mut p = Page::new(120, 40);
    p.line((10.0, 20.0), (110.0, 20.0), 1.0);
    let o = LineThinOptions { min_width: 1.5, ..LineThinOptions::default() };
    assert!(p.thin(&o).iter().all(|v| *v == 0));
}

#[test]
fn thick_lines_lose_more_than_thin_ones() {
    let mut p = Page::new(160, 80);
    p.line((20.0, 20.0), (140.0, 20.0), 9.0);
    p.line((20.0, 60.0), (140.0, 60.0), 4.0);
    let o = LineThinOptions { amount: 4.0, min_width: 2.0, full_width: 9.0, ..no_taper() };
    let left = p.left(&p.thin(&o));
    let lost = |y0, y1| column(&p.a, p.w, 80, y0, y1) - column(&left, p.w, 80, y0, y1);
    let (thick, thin) = (lost(5, 40), lost(45, 75));
    assert!(thick > thin + 1.5, "thick lost {thick}, thin {thin}");
    // A steeper curve spares the thin line more.
    let steep = p.left(&p.thin(&LineThinOptions { curve: 1.0, ..o }));
    let thin_steep = column(&p.a, p.w, 80, 45, 75) - column(&steep, p.w, 80, 45, 75);
    assert!(thin_steep < thin, "curve 1 took {thin_steep}, curve 0 {thin}");
}

#[test]
fn free_ends_taper_without_cutting_the_line_short() {
    let mut p = Page::new(200, 60);
    p.line((20.0, 30.0), (180.0, 30.0), 8.0);
    let o = LineThinOptions { amount: 0.0, end_taper: 30.0, end_thin: 1.0, ..LineThinOptions::default() };
    let left = p.left(&p.thin(&o));
    let width = |x| column(&left, p.w, x, 10, 50);
    assert!((width(100) - column(&p.a, p.w, 100, 10, 50)).abs() < 0.1, "the middle keeps its width");
    assert!(width(30) < width(45) && width(45) < width(100), "{} {} {}", width(30), width(45), width(100));
    assert!(width(170) < width(155) && width(155) < width(100));
    // Ink still reaches close to where the line ended.
    assert!(width(22) > 0.0 && width(178) > 0.0);
}

#[test]
fn joins_keep_their_weight() {
    let mut p = Page::new(200, 120);
    p.line((10.0, 20.0), (190.0, 20.0), 8.0);
    p.line((100.0, 20.0), (100.0, 110.0), 8.0);
    let o = LineThinOptions { amount: 4.0, keep_joins: 1.0, join_reach: 20.0, end_taper: 0.0, ..LineThinOptions::default() };
    let width_near = |o: &LineThinOptions| column(&p.left(&p.thin(o)), p.w, 94, 5, 35);
    let (kept, thinned) = (width_near(&o), width_near(&LineThinOptions { keep_joins: 0.0, ..o }));
    let far = column(&p.left(&p.thin(&o)), p.w, 40, 5, 35);
    assert!(kept > thinned + 1.0 && kept > far + 1.0, "near the join {kept} (not kept: {thinned}), far {far}");
}

#[test]
fn a_mask_of_none_takes_nothing() {
    let mut p = Page::new(120, 40);
    p.line((10.0, 20.0), (110.0, 20.0), 8.0);
    let zero = vec![0.0f32; p.w * p.h];
    let cut = line_thin(&p.alpha(), p.w, p.h, &LineThinOptions::default(), Some(&zero)).expect("thinning");
    assert!(cut.iter().all(|v| *v == 0));
}

#[test]
fn solid_black_is_left_alone() {
    let mut p = Page::new(120, 120);
    for y in 20..100 {
        for x in 20..100 {
            p.a[y * p.w + x] = 1.0;
        }
    }
    let cut = p.thin(&LineThinOptions { amount: 6.0, ..LineThinOptions::default() });
    assert!(cut.iter().all(|v| *v == 0));
}

/// The left edge of what is left on row `y`, px (the first pixel half covered or more).
fn left_edge(v: &[f32], w: usize, y: usize) -> Option<usize> {
    (0..w).find(|&x| v[y * w + x] >= 0.5)
}

#[test]
fn a_point_past_a_join_tapers_without_a_step() {
    // Two strokes meeting in a V whose point goes on past the join (user report 2026-12-12:
    // with a long taper the point was cut off with a notch where it met the strokes).
    let mut p = Page::new(120, 140);
    p.line((40.0, 10.0), (60.0, 90.0), 7.0);
    p.line((90.0, 10.0), (60.0, 90.0), 7.0);
    p.line((60.0, 90.0), (56.0, 120.0), 7.0);
    let o = LineThinOptions { amount: 2.0, end_taper: 60.0, end_thin: 0.75, keep_joins: 0.7, join_reach: 50.0, full_width: 20.0, ..LineThinOptions::default() };
    let left = p.left(&p.thin(&o));
    let edges: Vec<(usize, usize)> = (60..118).filter_map(|y| left_edge(&left, p.w, y).map(|x| (y, x))).collect();
    for pair in edges.windows(2) {
        let ((y0, x0), (y1, x1)) = (pair[0], pair[1]);
        assert!(x0.abs_diff(x1) <= 1, "the edge steps from x {x0} (row {y0}) to {x1} (row {y1}): {edges:?}");
    }
    // The point still narrows toward its tip.
    let width = |y: usize| (0..p.w).map(|x| left[y * p.w + x]).sum::<f32>();
    assert!(width(112) < width(96) * 0.6, "{} vs {}", width(112), width(96));
}
