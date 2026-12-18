//! Registration marks on a print sheet that is one flat picture: they tell the cutter where the
//! sheet lies, so they must not grow by any bleed. As Bleed Maker tells them (its `marks.rs`):
//! rings with a cross in them and solid boxes, in the rich black of the user's sheet template,
//! standing on their own close to the edge of the sheet.

use std::collections::HashMap;

use photocraft_color::ColorMode;
use photocraft_geom::Rect;
use photocraft_raster::Surface;

/// How near the sheet's edge a mark lies and how large it is, in pixels at [`SHEET_DPI`].
const EDGE: f32 = 450.0;
const SMALLEST: f32 = 35.0;
const LARGEST: f32 = 150.0;
const SHEET_DPI: f32 = 300.0;

/// Side of the blocks the sheet is looked at in.
const BLOCK: i32 = 256;

const PAINTED: u8 = 1;
const BLACK: u8 = 2;
/// Part of a shape already looked at: a mark, or no mark.
const MARK: u8 = 4;
const OTHER: u8 = 8;

/// What each pixel near the sheet's edge is, by block. A block that isn't there is empty paper.
struct Sheet {
    blocks: HashMap<(i32, i32), Vec<u8>>,
}

impl Sheet {
    fn read(s: &Surface, sheet: Rect, within: &dyn Fn(Rect) -> bool) -> Self {
        let mut at: Vec<(i32, i32)> = Vec::new();
        for (coord, _) in s.tiles() {
            let r = coord.rect().intersect(&sheet);
            if r.is_empty() {
                continue;
            }
            for by in r.y0.div_euclid(BLOCK)..=(r.y1 - 1).div_euclid(BLOCK) {
                for bx in r.x0.div_euclid(BLOCK)..=(r.x1 - 1).div_euclid(BLOCK) {
                    if within(block(bx, by)) {
                        at.push((bx, by));
                    }
                }
            }
        }
        at.sort_unstable();
        at.dedup();
        let look = |(bx, by): (i32, i32)| {
            let px = s.read_region(block(bx, by));
            let flags: Vec<u8> = px.as_chunks::<5>().0.iter().map(|p| if p[4] <= 0.0 { 0 } else { PAINTED | if template_black(p) { BLACK } else { 0 } }).collect();
            ((bx, by), flags)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let blocks = {
            use rayon::prelude::*;
            at.into_par_iter().map(look).collect()
        };
        #[cfg(target_arch = "wasm32")]
        let blocks = at.into_iter().map(look).collect();
        Sheet { blocks }
    }

    fn flags(&mut self, x: i32, y: i32) -> Option<&mut u8> {
        let b = self.blocks.get_mut(&(x.div_euclid(BLOCK), y.div_euclid(BLOCK)))?;
        b.get_mut((y.rem_euclid(BLOCK) * BLOCK + x.rem_euclid(BLOCK)) as usize)
    }
}

fn block(bx: i32, by: i32) -> Rect {
    Rect::new(bx * BLOCK, by * BLOCK, (bx + 1) * BLOCK, (by + 1) * BLOCK)
}

fn template_black(p: &[f32]) -> bool {
    let level = |v: f32| (v * 255.0).round();
    level(p[4]) > 200.0 && level(p[3]) > 235.0 && p[..3].iter().all(|v| (120.0..=190.0).contains(&level(*v)))
}

/// The marks on `s`, each as its pixels, on a `sheet` of `dpi` pixels per inch. None on a layer
/// that isn't in CMYK with transparency.
pub(crate) fn find(s: &Surface, sheet: Rect, dpi: f32) -> Vec<Vec<(i32, i32)>> {
    let f = s.format();
    if f.mode != ColorMode::Cmyk || !f.alpha || s.channels() != 5 || s.default_pixel().last().is_none_or(|a| *a > 0.0) || sheet.is_empty() {
        return Vec::new();
    }
    let scale = if dpi.is_finite() && dpi > 0.0 { dpi / SHEET_DPI } else { 1.0 };
    let size = |v: f32| (v * scale).round().clamp(1.0, 20_000.0) as i32;
    let (edge, smallest, largest) = (size(EDGE), size(SMALLEST), size(LARGEST));
    let middle = |by: i32| Rect::new(sheet.x0 + by, sheet.y0 + by, (sheet.x1 - by).max(sheet.x0 + by), (sheet.y1 - by).max(sheet.y0 + by));
    let (inside, unread) = (middle(edge), middle(edge.saturating_add(largest)));
    let mut page = Sheet::read(s, sheet, &|b| !unread.contains_rect(&b));
    let mut blocks: Vec<(i32, i32)> = page.blocks.iter().filter(|(_, flags)| flags.iter().any(|f| f & BLACK != 0)).map(|(at, _)| *at).collect();
    blocks.sort_unstable_by_key(|&(x, y)| (y, x));
    let mut marks = Vec::new();
    for (bx, by) in blocks {
        let r = block(bx, by).intersect(&sheet);
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                let new = page.flags(x, y).is_some_and(|f| *f & BLACK != 0 && *f & (MARK | OTHER) == 0);
                if new && !inside.contains(x, y) {
                    marks.extend(shape_at(&mut page, (x, y), smallest, largest));
                }
            }
        }
    }
    marks
}

/// Everything joined to a pixel, if that looks like a mark.
fn shape_at(page: &mut Sheet, start: (i32, i32), smallest: i32, largest: i32) -> Option<Vec<(i32, i32)>> {
    let mut found = vec![start];
    if let Some(f) = page.flags(start.0, start.1) {
        *f |= MARK;
    }
    let (mut left, mut right, mut top, mut bottom) = (start.0, start.0, start.1, start.1);
    let (mut black, mut next, mut too_large) = (0usize, 0, false);
    while let Some(&(x, y)) = found.get(next) {
        next += 1;
        (left, right) = (left.min(x), right.max(x));
        (top, bottom) = (top.min(y), bottom.max(y));
        // Joined to a shape found too large before, it is the rest of that.
        too_large |= right - left > largest || bottom - top > largest;
        if too_large {
            break;
        }
        black += usize::from(page.flags(x, y).is_some_and(|f| *f & BLACK != 0));
        for ny in y - 1..=y + 1 {
            for nx in x - 1..=x + 1 {
                let Some(f) = page.flags(nx, ny) else { continue };
                too_large |= *f & OTHER != 0;
                if *f & PAINTED != 0 && *f & (MARK | OTHER) == 0 {
                    *f |= MARK;
                    found.push((nx, ny));
                }
            }
        }
    }
    let (wide, high) = ((right - left + 1) as usize, (bottom - top + 1) as usize);
    let is_mark = !too_large && {
        let mut filled = vec![false; wide * high];
        for (x, y) in &found {
            filled[(y - top) as usize * wide + (x - left) as usize] = true;
        }
        // A ring with a cross looks the same in a mirror, both ways. The smoothed edge may differ
        // a little.
        let mirrored = (0..filled.len())
            .filter(|&i| {
                let (x, y) = (i % wide, i / wide);
                filled[i] && filled[y * wide + wide - 1 - x] && filled[(high - 1 - y) * wide + x]
            })
            .count();
        let even = mirrored * 100 > found.len() * 80;
        let cross = even && wide.abs_diff(high) <= 4 && found.len() * 5 < wide * high * 3 && black * 2 > found.len();
        let solid = black * 100 > wide * high * 93;
        wide.min(high) as i32 >= smallest && (cross || solid)
    };
    if !is_mark {
        for (x, y) in &found {
            if let Some(f) = page.flags(*x, *y) {
                *f = *f & !MARK | OTHER;
            }
        }
    }
    is_mark.then_some(found)
}

/// Sets each of `mark`'s pixels in `to` to what it is in `from`, or with `None` to nothing.
pub(crate) fn write(to: &mut Surface, from: Option<&Surface>, mark: &[(i32, i32)]) {
    let Some(&(x, y)) = mark.first() else { return };
    let r = mark.iter().fold(Rect::new(x, y, x + 1, y + 1), |r, &(x, y)| Rect::new(r.x0.min(x), r.y0.min(y), r.x1.max(x + 1), r.y1.max(y + 1)));
    let n = to.channels();
    let mut px = to.read_region(r);
    let own = from.map(|s| s.read_region(r));
    for &(x, y) in mark {
        let at = ((y - r.y0) as usize * r.width() as usize + (x - r.x0) as usize) * n;
        let Some(p) = px.get_mut(at..at + n) else { continue };
        match own.as_ref().and_then(|o| o.get(at..at + n)) {
            Some(o) => p.copy_from_slice(o),
            None => p.fill(0.0),
        }
    }
    to.write_region(r, &px);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FilterParams;
    use photocraft_color::{PixelFormat, SampleType};

    const SIDE: i32 = 1500;
    const BLACK: [f32; 5] = [0.6, 0.6, 0.6, 1.0, 1.0];

    /// A 1500 px sheet with two marks (a ring with a cross at 60, 100 and a box at 300, 100),
    /// artwork of another shape at 500, 100, and the first mark's shape in the middle, at 700, 700.
    fn sheet() -> Surface {
        let mut px = vec![0.0f32; (SIDE * SIDE * 5) as usize];
        let mut dot = |x: i32, y: i32| px[((y * SIDE + x) * 5) as usize..][..5].copy_from_slice(&BLACK);
        for y in 0..62i32 {
            for x in 0..62i32 {
                let far = (x as f32 - 30.5).hypot(y as f32 - 30.5);
                if (27.0..31.0).contains(&far) || (far < 31.0 && ((x - 30).abs() < 2 || (y - 30).abs() < 2)) {
                    dot(60 + x, 100 + y);
                    dot(700 + x, 700 + y);
                }
                dot(300 + x, 100 + y);
                if x <= y {
                    dot(500 + x, 100 + y);
                }
            }
        }
        // Black artwork that runs along the edge, too large for a mark.
        for y in 1380..1440 {
            for x in 100..900 {
                dot(x, y);
            }
        }
        let mut s = Surface::new(PixelFormat::new(ColorMode::Cmyk, SampleType::U8, true));
        s.write_region(Rect::new(0, 0, SIDE, SIDE), &px);
        s.prune();
        s
    }

    #[test]
    fn marks_are_told_apart_from_artwork() {
        let page = Rect::new(0, 0, SIDE, SIDE);
        let marks = find(&sheet(), page, 300.0);
        assert_eq!(marks.len(), 2);
        assert!(marks[0].contains(&(60 + 30, 100 + 10)) && marks[1].contains(&(330, 130)) && marks[1].len() == 62 * 62);
        assert!(find(&sheet(), page, 1200.0).is_empty(), "too small for marks on a sheet of 1200 dpi");
    }

    #[test]
    fn marks_get_no_bleed_and_artwork_does() {
        let (s, page) = (sheet(), Rect::new(0, 0, SIDE, SIDE));
        let out = crate::apply_in(&s, &FilterParams::Bleed { width: 7.0, dpi: 300.0 }, page, page, None, page);
        for r in [Rect::new(50, 90, 140, 170), Rect::new(290, 90, 372, 172)] {
            assert_eq!(out.read_region(r), s.read_region(r), "{r:?}");
        }
        let alpha = |x: i32, y: i32| out.read_region(Rect::new(x, y, x + 1, y + 1))[4];
        assert!(alpha(496, 140) > 0.99 && alpha(696, 731) > 0.99 && alpha(400, 1376) > 0.99);
    }
}
