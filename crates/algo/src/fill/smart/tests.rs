use super::*;
use crate::fill::{Scaling, stroke_mask_sized};

const PAPER: [u8; 4] = [255, 255, 255, 255];
const INK: [u8; 4] = [0, 0, 0, 255];

/// The user's Fill settings: tolerance 33, Close Gap 2, Area Scaling 1 to the darkest pixel.
fn user_fill() -> FillOptions {
    FillOptions { tolerance: 33.0, close_gap: 2.0, scale: 1.0, scaling: Scaling::Darkest, anti_alias: false, ..FillOptions::default() }
}

struct Page {
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
}

impl Page {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![PAPER; w * h] }
    }
    fn ink(&mut self, x0: usize, y0: usize, x1: usize, y1: usize) {
        for y in y0..=y1.min(self.h - 1) {
            for x in x0..=x1.min(self.w - 1) {
                self.px[y * self.w + x] = INK;
            }
        }
    }
    fn area(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32)
    }
    /// The Smart Fill brush along `points` with a brush `radius` px.
    fn paint(&self, points: &[(f32, f32)], radius: f32) -> Region {
        let points: Vec<(f32, f32, f32)> = points.iter().map(|&(x, y)| (x, y, radius)).collect();
        smart_region_blocked(&self.px, self.area(), &points, Target::Transparent, &user_fill(), None, false).expect("fills")
    }
}

fn filled(r: &Region, x: i32, y: i32) -> bool {
    r.at(x, y) > 0.5
}

/// A strap (closed off by its outline) painted over with a brush wider than it, past both of its
/// sides and its ends: the strap fills to its lines, nothing past them.
#[test]
fn a_strap_painted_past_its_lines_fills_to_them() {
    let mut p = Page::new(160, 100);
    p.ink(30, 20, 120, 21);
    p.ink(30, 39, 120, 40);
    p.ink(30, 20, 31, 40);
    p.ink(119, 20, 120, 40);
    let r = p.paint(&[(24.0, 30.0), (126.0, 30.0)], 14.0);
    for x in [33, 60, 100, 117] {
        for y in [23, 30, 37] {
            assert!(filled(&r, x, y), "the strap at ({x}, {y})");
        }
    }
    for (x, y) in [(60, 17), (60, 43), (26, 30), (124, 30), (100, 18)] {
        assert!(!filled(&r, x, y), "the spill past the strap's lines at ({x}, {y})");
    }
}

/// A stroke painted into an area that goes on past it (a face, the background) keeps its own edge
/// there, and its rim spilled across a line into the area beyond is dropped.
#[test]
fn a_stroke_into_an_open_area_keeps_its_edge_and_drops_the_spill() {
    let mut p = Page::new(240, 160);
    p.ink(0, 40, 239, 41);
    let r = p.paint(&[(60.0, 60.0), (180.0, 60.0)], 20.0);
    for (x, y) in [(60, 60), (120, 45), (120, 78), (180, 74)] {
        assert!(filled(&r, x, y), "the painted part at ({x}, {y})");
    }
    for (x, y) in [(120, 38), (120, 37), (60, 37)] {
        assert!(!filled(&r, x, y), "the rim spilled over the line at ({x}, {y})");
    }
    for (x, y) in [(120, 90), (20, 60), (220, 60)] {
        assert!(!filled(&r, x, y), "the area past the stroke at ({x}, {y})");
    }
}

/// A leaf split into strands by lines inside it, scribbled over roughly: the whole leaf fills, the
/// strands the stroke left uncovered at its end and the lines between them too.
#[test]
fn a_scribbled_leaf_fills_whole_with_the_lines_inside_it() {
    let mut p = Page::new(180, 110);
    p.ink(20, 20, 150, 21);
    p.ink(20, 79, 150, 80);
    p.ink(20, 20, 21, 80);
    p.ink(149, 20, 150, 80);
    // Strands: lines inside the leaf from its right end, stopping short of its left one.
    p.ink(40, 40, 148, 40);
    p.ink(40, 60, 148, 60);
    let scribble: Vec<(f32, f32)> = (0..8).flat_map(|i| [(35.0, 24.0 + i as f32 * 7.0), (140.0, 27.0 + i as f32 * 7.0)]).collect();
    let r = p.paint(&scribble, 9.0);
    for (x, y) in [(24, 50), (146, 30), (146, 50), (146, 76), (90, 30), (90, 70)] {
        assert!(filled(&r, x, y), "the leaf at ({x}, {y})");
    }
    assert!(filled(&r, 90, 40) && filled(&r, 90, 60), "the lines inside the leaf are filled under");
    for (x, y) in [(10, 50), (165, 50), (90, 10), (90, 95)] {
        assert!(!filled(&r, x, y), "past the leaf at ({x}, {y})");
    }
}

/// A stroke stopping just short of a line still fills to it.
#[test]
fn a_stroke_stopping_short_of_a_line_fills_to_it() {
    let mut p = Page::new(240, 120);
    p.ink(140, 0, 141, 119);
    let r = p.paint(&[(40.0, 60.0), (126.0, 60.0)], 10.0);
    assert!(filled(&r, 100, 60), "the stroke");
    for x in 137..=139 {
        assert!(filled(&r, x, 60), "the gap to the line at x {x}");
    }
    assert!(!filled(&r, 139, 30), "not along the line, away from the stroke");
    assert!(!filled(&r, 160, 60), "nor past it");
}

/// The rules on their own: a closed-off area mostly painted fills whole, a spill doesn't.
#[test]
fn the_pick_fills_closed_areas_mostly_painted_and_not_a_spill() {
    // Two areas, 1 on the left (10 × 10) and 2 on the right (10 × 10), a line (0) between.
    let (w, h) = (21, 10);
    let labels: Vec<u32> = (0..w * h).map(|i| if i % w < 10 { 1 } else if i % w == 10 { 0 } else { 2 }).collect();
    let open: Vec<bool> = labels.iter().map(|l| *l != 0).collect();
    // Painted: area 1 but its first column, and one column of area 2 beside the line.
    let painted: Vec<bool> = (0..w * h).map(|i| (1..=11).contains(&(i % w))).collect();
    let centre: Vec<usize> = (0..h).map(|y| y * w + 5).collect();
    let fill = smart_pick(&labels, &open, &painted, &centre, w, h, 5.0, [true; 4], false).unwrap();
    assert!((0..h).all(|y| fill[y * w] && fill[y * w + 9]), "area 1 whole");
    assert!((0..h).all(|y| !fill[y * w + 11] && !fill[y * w + 20]), "none of area 2");
}

/// `[` / `]` while painting: each point keeps the brush size it was painted with.
#[test]
fn a_stroke_resized_while_painted_covers_each_part_at_its_size() {
    let area = Rect::new(0, 0, 100, 40);
    let m = stroke_mask_sized(&[(10.0, 20.0, 4.0), (50.0, 20.0, 4.0), (50.0, 20.0, 12.0), (90.0, 20.0, 12.0)], area);
    let tall = |x: usize| (0..40).filter(|y| m[y * 100 + x]).count();
    assert!((7..=9).contains(&tall(30)), "the first part {} px", tall(30));
    assert!((23..=25).contains(&tall(70)), "the second part {} px", tall(70));
}

/// A loop drawn round (`cx`, `cy`) at `around` px with a brush `radius` px, ending a little short of its start.
fn ring(cx: f32, cy: f32, around: f32, radius: f32) -> Vec<(f32, f32, f32)> {
    (0..=34).map(|i| i as f32 / 36.0 * std::f32::consts::TAU).map(|a| (cx + around * a.cos(), cy + around * a.sin(), radius)).collect()
}

/// Fill Loops: a loose loop round a closed shape fills the shape whole, and none of the paper
/// round it inside the loop (user request: as the Remove tool fills a loop). Off, the loop's
/// stroke over the paper is kept, as a stroke painted into it.
#[test]
fn fill_loops_fills_the_shape_circled_and_not_the_paper_round_it() {
    let mut p = Page::new(240, 240);
    p.ink(90, 90, 150, 91);
    p.ink(90, 149, 150, 150);
    p.ink(90, 90, 91, 150);
    p.ink(149, 90, 150, 150);
    let stroke = ring(120.0, 120.0, 75.0, 12.0);
    let r = smart_region_blocked(&p.px, p.area(), &stroke, Target::Transparent, &user_fill(), None, true).expect("fills");
    for (x, y) in [(120, 120), (93, 93), (147, 147)] {
        assert!(filled(&r, x, y), "the shape at ({x}, {y})");
    }
    for (x, y) in [(120, 70), (195, 120), (120, 45), (75, 75)] {
        assert!(!filled(&r, x, y), "the paper round it at ({x}, {y})");
    }
    let off = smart_region_blocked(&p.px, p.area(), &stroke, Target::Transparent, &user_fill(), None, false).expect("fills");
    assert!(filled(&off, 195, 120), "off, the stroke over the paper stays");
}

/// Fill Loops in an open area with nothing closed off inside the loop: what it encloses fills.
#[test]
fn fill_loops_in_an_open_area_fills_the_loop() {
    let mut p = Page::new(240, 240);
    p.ink(0, 20, 239, 21);
    let r = smart_region_blocked(&p.px, p.area(), &ring(120.0, 130.0, 60.0, 8.0), Target::Transparent, &user_fill(), None, true).expect("fills");
    assert!(filled(&r, 120, 130) && filled(&r, 150, 150), "inside the loop");
    assert!(!filled(&r, 120, 210) && !filled(&r, 20, 130), "past it");
}

/// Ink painted over with the thing fills under (user report: a strap's solid black shadow side,
/// a horseshoe's nail holes stayed unfilled); black the rim of the brush only spilled onto, past
/// the outline, doesn't.
#[test]
fn black_painted_over_with_the_thing_fills_and_black_beyond_its_outline_does_not() {
    let mut p = Page::new(240, 120);
    // A strap: outlines at y 30 and 70, closed at its ends; a black shadow band inside it along
    // its lower side and a nail hole's black rim in its middle.
    p.ink(20, 30, 220, 31);
    p.ink(20, 69, 220, 70);
    p.ink(20, 30, 21, 70);
    p.ink(219, 30, 220, 70);
    p.ink(22, 58, 218, 68);
    p.ink(110, 40, 130, 41);
    p.ink(110, 48, 130, 49);
    p.ink(110, 40, 111, 49);
    p.ink(129, 40, 130, 49);
    // A black mass past the strap's upper outline, beside it.
    p.ink(60, 6, 180, 28);
    let r = p.paint(&[(30.0, 50.0), (210.0, 50.0)], 20.0);
    for (x, y) in [(60, 63), (150, 66), (120, 40), (120, 45), (40, 31)] {
        assert!(filled(&r, x, y), "the black inside the strap at ({x}, {y})");
    }
    for (x, y) in [(120, 12), (120, 18)] {
        assert!(!filled(&r, x, y), "the black mass beyond the outline at ({x}, {y})");
    }
}

/// Another flat's colour beside the thing (a coloured area of the reference, not line art) is
/// not ink: the brush's centre going over it doesn't take it, though it is not paper either.
#[test]
fn another_flats_colour_painted_over_is_not_taken() {
    let mut p = Page::new(240, 120);
    p.ink(20, 30, 220, 31);
    p.ink(20, 69, 220, 70);
    p.ink(20, 30, 21, 70);
    p.ink(219, 30, 220, 70);
    // A light coloured flat beyond the upper outline, where the stroke's centre went over it.
    for y in 6..30 {
        for x in 60..180 {
            p.px[y * p.w + x] = [250, 200, 170, 255];
        }
    }
    let r = p.paint(&[(30.0, 45.0), (120.0, 28.0), (210.0, 45.0)], 20.0);
    assert!(filled(&r, 120, 50) && filled(&r, 120, 31), "the strap and its outline");
    for (x, y) in [(120, 20), (120, 25), (90, 26)] {
        assert!(!filled(&r, x, y), "the other flat at ({x}, {y})");
    }
}

/// Paint Unfilled Area fills as the Smart Fill brush does (user request): an area the stroke
/// covers fills under its outline and takes the black painted over inside it.
#[test]
fn paint_unfilled_area_fills_under_the_outline_and_the_black_painted_over() {
    let mut p = Page::new(120, 80);
    p.ink(20, 20, 100, 22);
    p.ink(20, 58, 100, 60);
    p.ink(20, 20, 22, 60);
    p.ink(98, 20, 100, 60);
    p.ink(23, 50, 97, 57); // a shadow band along the lower side
    let stroke = [(10.0, 40.0, 40.0), (110.0, 40.0, 40.0)];
    let inside = stroke_mask_sized(&stroke, p.area());
    let o = user_fill();
    let r = crate::fill::enclosed_region_painted(&p.px, p.area(), &inside, &stroke, Target::Transparent, &o, None).expect("fills");
    for (x, y) in [(60, 40), (60, 53), (60, 56), (60, 21), (21, 40)] {
        assert!(filled(&r, x, y), "({x}, {y})");
    }
    for (x, y) in [(60, 10), (10, 40), (110, 40)] {
        assert!(!filled(&r, x, y), "the paper outside at ({x}, {y})");
    }
    // The old fill stopped at the band and the outline.
    let lasso = crate::fill::lasso_mask(&[(5.0, 5.0), (115.0, 5.0), (115.0, 75.0), (5.0, 75.0)], p.area());
    let e = crate::fill::enclosed_region(&p.px, p.area(), &lasso, Target::Transparent, &o).expect("fills");
    assert!(filled(&e, 60, 40) && filled(&e, 60, 21) && !filled(&e, 60, 10), "Enclose and Fill: under the outline, not past it");
}


/// A strand of ink 14 px wide inside the area the stroke fills whole, painted round but not over:
/// it fills under, as a thin hatching stroke does (user report: the old colour showed through a
/// thick hair strand inside the new one).
#[test]
fn a_thick_strand_inside_the_fill_fills_under() {
    let mut p = Page::new(140, 120);
    p.ink(20, 20, 120, 22);
    p.ink(20, 98, 120, 100);
    p.ink(20, 20, 22, 100);
    p.ink(118, 20, 120, 100);
    p.ink(64, 20, 77, 85); // the strand, from the top outline down
    let r = p.paint(&[(35.0, 30.0), (35.0, 90.0), (105.0, 90.0), (105.0, 30.0)], 12.0);
    for (x, y) in [(40, 50), (100, 50), (70, 92)] {
        assert!(filled(&r, x, y), "the area at ({x}, {y})");
    }
    for (x, y) in [(70, 40), (70, 60), (65, 50), (76, 50)] {
        assert!(filled(&r, x, y), "under the strand at ({x}, {y})");
    }
    assert!(!filled(&r, 70, 10), "the paper outside");
}

/// A strand between this stroke's fill and the layer's paint already of its colour (an earlier
/// stroke's fill) fills under: it is inside the colour (user report). Without that paint, or at an
/// outline with the colour on one side only, it stays as it was.
#[test]
fn a_strand_between_the_fill_and_the_layers_paint_of_its_colour_fills_under() {
    let mut p = Page::new(240, 200);
    p.ink(20, 20, 220, 22);
    p.ink(20, 178, 220, 180);
    p.ink(20, 20, 22, 180);
    p.ink(218, 20, 220, 180);
    p.ink(110, 20, 123, 180); // the strand, splitting the box in two
    let mut same = vec![false; p.w * p.h];
    for y in 23..178 {
        for x in 124..218 {
            same[y * p.w + x] = true;
        }
    }
    let points: Vec<(f32, f32, f32)> = (0..=10).map(|i| (66.0, 40.0 + 12.0 * i as f32, 30.0)).collect();
    let o = user_fill();
    let with = crate::fill::smart_region_beside(&p.px, p.area(), &points, Target::Transparent, &o, None, false, Some(&same)).expect("fills");
    let without = crate::fill::smart_region_beside(&p.px, p.area(), &points, Target::Transparent, &o, None, false, None).expect("fills");
    for r in [&with, &without] {
        assert!(filled(r, 66, 100) && filled(r, 100, 60), "the left part");
        assert!(!filled(r, 160, 100), "not the paint already there");
        assert!(!filled(r, 10, 100) && !filled(r, 21, 100), "not the outline or past it");
    }
    for y in [40, 100, 160] {
        assert!(filled(&with, 117, y), "under the strand at y {y}, beside the paint of its colour");
        assert!(!filled(&without, 117, y), "the strand at y {y}, with no paint beside it");
    }
    assert!(!filled(&with, 219, 100), "the outline beside the paint only");
}
