//! Filter › Other › Bleed: carries the colour of the artwork's own edge straight outwards, so a
//! cut a little off the line doesn't show paper. A port of the user's Bleed Maker (2026-12-13),
//! which works on CMYK print sheets at 300 dpi, for layers in any colour mode:
//!
//! 1. Find the outermost ring of artwork pixels.
//! 2. Work out the edge colour at each of them by asking its neighbours *along* the edge. A thin
//!    outline agrees with its neighbours and wins, stray pixels don't. The ring itself is asked
//!    first, as an outline may be only one pixel wide. Where it keeps changing colour while a ring
//!    further in stays the same, it is leftovers from cutting the artwork out, and is skipped.
//! 3. Give every pixel in the bleed the colour of the nearest ring pixel.
//!
//! Registration marks are left out of it all ([`marks`]).
//!
//! What the edge colour is made from lies within [`EDGE_REACH`] of it, so the filter runs on the
//! shared tiles like any other neighbourhood filter, with the same result at any tiling.

pub(crate) mod marks;

use photocraft_color::ColorMode;
use photocraft_geom::Rect;

use crate::Ctx;
use crate::image::Image;

/// One level of the 8-bit scale the limits below are given in. Colours are held in 16-bit units,
/// which hold every 8- and 16-bit sample exactly.
const LEVEL: f32 = 257.0;
const FULL: f32 = 255.0 * LEVEL;

/// Opacity from which a pixel belongs to the artwork.
const SHAPE: f32 = 64.0 / 255.0;
/// Opacity from which a pixel outside the artwork still has a usable colour.
const FAINT: f32 = 40.0 / 255.0;
/// Specks with nothing this solid close by are dust, not artwork.
const SOLID: f32 = 200.0 / 255.0;
const DUST_REACH: i32 = 2;
/// Ring pixels weaker than this are repainted in the edge colour.
const WEAK: f32 = 200.0 / 255.0;
/// Opacity a pixel needs to be taken as the real colour under a white halo.
const REAL: f32 = 250.0 / 255.0;
/// How far along the edge to look for agreement, in pixels.
const ALONG: i32 = 8;
/// Colour difference (all inks added up) from which colours count as unrelated, and up to which
/// they are blended into one edge colour.
const UNRELATED: f32 = 100.0 * LEVEL;
const ALIKE: f32 = 60.0 * LEVEL;

/// The ring is skipped when, over a longer stretch of edge, less than this share of it keeps its
/// colour while a ring further in keeps it at least this much.
const DISAGREE: f32 = 0.5;
const AGREE: f32 = 0.7;
const STRETCH: i32 = 24;
/// How many rings further in to try.
const INWARDS: usize = 3;
/// How far around a ring pixel the artwork is looked at to find which way is in.
const INWARD_REACH: i32 = 3;

/// How far from a ring pixel what decides its colour can lie: settled twice, after a look along a
/// longer stretch of colours settled once, each from pixels a little inside their own.
const EDGE_REACH: i32 = 3 * ALONG + STRETCH + INWARD_REACH + DUST_REACH + 2;

/// How far from a pixel the filter reads for a bleed of `width` pixels.
pub(crate) fn reach(width: f32) -> i32 {
    (width.max(0.0).ceil().min(1.0e6) as i32).saturating_add(1 + EDGE_REACH)
}

/// A colour as ink on white paper, where a tint of it is the same numbers made smaller: CMYK's
/// inks as they are, RGB and gray turned around, Lab as the distance from white.
type Ink = [f32; 4];

/// How the samples of a colour mode become [`Ink`] and back.
struct Inks {
    mode: ColorMode,
    /// Colour channels per pixel.
    colors: usize,
}

impl Inks {
    fn read(&self, px: &[f32]) -> Ink {
        let mut ink = [0.0; 4];
        for (c, (ink, v)) in ink.iter_mut().zip(px.iter().take(self.colors)).enumerate() {
            *ink = (self.turn(c, *v) * FULL).round();
        }
        if self.colors == 1 {
            // Gray counts as much as the same gray in RGB.
            ink[1] = ink[0];
            ink[2] = ink[0];
        }
        ink
    }

    fn write(&self, ink: Ink, px: &mut [f32]) {
        for (c, (v, ink)) in px.iter_mut().take(self.colors).zip(ink).enumerate() {
            *v = self.turn(c, ink / FULL);
        }
    }

    /// Its own inverse.
    fn turn(&self, channel: usize, v: f32) -> f32 {
        match self.mode {
            ColorMode::Cmyk | ColorMode::Multichannel => v,
            ColorMode::Lab if channel > 0 => 0.5 - v,
            _ => 1.0 - v,
        }
    }
}

struct RingPixel {
    x: i32,
    y: i32,
}

/// Ring pixels in reading order, with the start of each row.
struct Ring {
    pixels: Vec<RingPixel>,
    rows: Vec<usize>,
    /// The first row's y.
    top: i32,
}

impl Ring {
    fn row(&self, y: i32) -> std::ops::Range<usize> {
        let row = y - self.top;
        if row < 0 || row as usize + 1 >= self.rows.len() {
            return 0..0;
        }
        self.rows[row as usize]..self.rows[row as usize + 1]
    }

    /// Calls `found` with the number and squared distance of every ring pixel nearby.
    fn near(&self, me: &RingPixel, reach: i32, mut found: impl FnMut(usize, i32)) {
        for dy in -reach..=reach {
            let row = self.row(me.y + dy);
            let skip = self.pixels[row.clone()].partition_point(|p| p.x < me.x - reach);
            for i in row.start + skip..row.end {
                let dx = self.pixels[i].x - me.x;
                if dx > reach {
                    break;
                }
                let far = dx * dx + dy * dy;
                if far <= reach * reach {
                    found(i, far);
                }
            }
        }
    }

    /// Runs [`agree`] for the whole ring.
    fn settle(&self, inks: &[Ink]) -> Vec<Ink> {
        let mut near = Vec::with_capacity(64);
        self.pixels.iter().zip(inks).map(|(me, &mine)| agree(self, inks, me, mine, &mut near)).collect()
    }

    /// How much of the edge around a ring pixel has the same colour as it.
    fn share(&self, inks: &[Ink], me: usize) -> f32 {
        let (mut same, mut all) = (0, 0);
        self.near(&self.pixels[me], STRETCH, |i, _| {
            all += 1;
            same += usize::from(difference(inks[i], inks[me]) <= ALIKE);
        });
        same as f32 / all.max(1) as f32
    }
}

/// The artwork in the part of the layer a tile reads.
struct Artwork<'a> {
    src: &'a Image,
    inks: Inks,
    /// Which pixels of `src` belong to the artwork.
    shape: Vec<bool>,
}

impl Artwork<'_> {
    fn opacity(&self, x: i32, y: i32) -> f32 {
        self.src.get(x, y, self.inks.colors)
    }

    fn at(&self, x: i32, y: i32) -> usize {
        (y - self.src.rect.y0) as usize * self.src.rect.width() as usize + (x - self.src.rect.x0) as usize
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        self.src.rect.contains(x, y) && self.shape[self.at(x, y)]
    }

    fn ink(&self, x: i32, y: i32) -> Ink {
        self.inks.read(self.src.px(x, y))
    }

    fn find_shape(&mut self) {
        let r = self.src.rect;
        let mut shape = Vec::with_capacity(self.shape.capacity());
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                let own = self.opacity(x, y);
                shape.push(
                    own >= SOLID
                        || own >= SHAPE && (-DUST_REACH..=DUST_REACH).any(|dy| (-DUST_REACH..=DUST_REACH).any(|dx| self.opacity(x + dx, y + dy) >= SOLID)),
                );
            }
        }
        self.shape = shape;
    }

    fn find_ring(&self) -> Ring {
        let r = self.src.rect;
        let (mut pixels, mut rows) = (Vec::new(), vec![0]);
        // Past the part that was read is not known to be outside the artwork.
        let outside = |x: i32, y: i32| r.contains(x, y) && !self.shape[self.at(x, y)];
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                if self.shape[self.at(x, y)] && (outside(x - 1, y) || outside(x + 1, y) || outside(x, y - 1) || outside(x, y + 1)) {
                    pixels.push(RingPixel { x, y });
                }
            }
            rows.push(pixels.len());
        }
        Ring { pixels, rows, top: r.y0 }
    }

    /// The colours at a ring pixel, and those 1, 2 and 3 pixels further in.
    fn layers(&self, &RingPixel { x, y }: &RingPixel) -> [Ink; INWARDS + 1] {
        // Where the edge cuts through a thin outline, its purest colour is in the faint pixel just
        // outside the ring.
        let outside = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .map(|(dx, dy)| (x + dx, y + dy))
            .filter(|&(x, y)| !self.inside(x, y) && self.opacity(x, y) >= FAINT)
            .max_by(|a, b| self.opacity(a.0, a.1).total_cmp(&self.opacity(b.0, b.1)));

        // Inwards is where most of the artwork around this pixel is.
        let (mut inward_x, mut inward_y) = (0, 0);
        for dy in -INWARD_REACH..=INWARD_REACH {
            for dx in -INWARD_REACH..=INWARD_REACH {
                if self.inside(x + dx, y + dy) {
                    inward_x += dx;
                    inward_y += dy;
                }
            }
        }
        let length = ((inward_x * inward_x + inward_y * inward_y) as f32).sqrt().max(1.0);
        std::array::from_fn(|depth| {
            if depth == 0 {
                let (x, y) = outside.unwrap_or((x, y));
                return self.ink(x, y);
            }
            let step = |d: i32| (d as f32 / length * depth as f32).round() as i32;
            let (in_x, in_y) = (x + step(inward_x), y + step(inward_y));
            if self.inside(in_x, in_y) { self.ink(in_x, in_y) } else { self.ink(x, y) }
        })
    }

    /// The colour the bleed takes at each ring pixel.
    fn edge_colors(&self, ring: &Ring) -> Vec<Ink> {
        let found: Vec<[Ink; INWARDS + 1]> = ring.pixels.iter().map(|me| self.layers(me)).collect();
        let layers: [Vec<Ink>; INWARDS + 1] = std::array::from_fn(|depth| ring.settle(&found.iter().map(|layers| layers[depth]).collect::<Vec<_>>()));
        let chosen: Vec<Ink> = (0..ring.pixels.len())
            .map(|i| {
                let outer = layers[0][i];
                if ring.share(&layers[0], i) >= DISAGREE {
                    return outer;
                }
                layers[1..].iter().find(|layer| ring.share(layer, i) >= AGREE).map_or(outer, |layer| layer[i])
            })
            .collect();
        let settled = ring.settle(&chosen);
        let strong: Vec<Ink> = ring.pixels.iter().zip(settled).map(|(p, ink)| self.strengthen(p, ink)).collect();
        ring.settle(&strong)
    }

    /// Artwork that was once cut out from a white background has edge pixels with white mixed in.
    /// If a solid pixel right beside this one has the same inks in the same proportions, only
    /// stronger, that is the real colour.
    fn strengthen(&self, me: &RingPixel, mine: Ink) -> Ink {
        if mine.iter().map(|v| v.abs()).sum::<f32>() < 30.0 * LEVEL {
            return mine; // a white outline is meant to be white
        }
        let (mut weakest, mut result) = (0.985, mine);
        for dy in -2..=2 {
            for dx in -2..=2 {
                let (x, y) = (me.x + dx, me.y + dy);
                if self.opacity(x, y) < REAL {
                    continue;
                }
                let other = self.ink(x, y);
                let dot = |a: Ink, b: Ink| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
                let share = dot(mine, other) / dot(other, other).max(1.0);
                let same_mix = mine.iter().zip(other).all(|(mine, other)| (mine - share * other).abs() < 8.0 * LEVEL);
                if same_mix && share > 0.6 && share < weakest {
                    (weakest, result) = (share, other);
                }
            }
        }
        result
    }
}

fn difference(a: Ink, b: Ink) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum()
}

/// The colour most of the neighbouring edge agrees on. `near` is scratch space.
fn agree(ring: &Ring, inks: &[Ink], me: &RingPixel, mine: Ink, near: &mut Vec<(Ink, f32)>) -> Ink {
    near.clear();
    ring.near(me, ALONG, |i, far| near.push((inks[i], (-(far as f32) / 30.0).exp())));
    if near.iter().all(|&(ink, _)| ink == mine) {
        return mine;
    }

    // The colour closest to all the others. Unrelated colours all count the same, so a few wild
    // ones can't drag the result towards them.
    let cost = |ink: Ink| -> f32 { near.iter().map(|&(other, weight)| weight * difference(ink, other).min(UNRELATED)).sum() };
    let mut best = (cost(mine), mine);
    for &(ink, _) in near.iter() {
        if ink == best.1 {
            continue;
        }
        let cost = cost(ink);
        if cost < best.0 {
            best = (cost, ink);
        }
    }
    let best = best.1;

    // Averaging only the colours like it keeps gradients along the edge smooth without ever mixing
    // two different colours.
    let (mut sum, mut total) = ([0.0_f32; 4], 0.0);
    for &(ink, weight) in near.iter() {
        if difference(ink, best) <= ALIKE {
            total += weight;
            for (s, i) in sum.iter_mut().zip(ink) {
                *s += weight * i;
            }
        }
    }
    if total == 0.0 { best } else { sum.map(|s| (s / total).round()) }
}

/// The filter: `width` is the bleed in pixels. A layer that can't be transparent has no edge to
/// carry outwards and stays as it is.
pub(crate) fn bleed(src: &Image, out: Rect, ctx: &Ctx, width: f32) -> Vec<f32> {
    let n = src.ch;
    let mut data = photocraft_raster::scratch::take(out.width() as usize * out.height() as usize * n, 0.0f32);
    let row_len = out.width() as usize * n;
    let colors = n.saturating_sub(1);
    if !ctx.alpha || colors == 0 || colors > 4 || row_len == 0 {
        for (y, row) in (out.y0..out.y1).zip(data.chunks_exact_mut(row_len.max(1))) {
            row.copy_from_slice(src.row(Rect::new(out.x0, y, out.x1, y + 1)));
        }
        return data;
    }
    // Most tiles of a print sheet are empty paper.
    if src.data.chunks_exact(n).all(|px| px[colors] < SHAPE) {
        return data;
    }
    let mut artwork = Artwork { src, inks: Inks { mode: ctx.mode, colors }, shape: Vec::new() };
    artwork.find_shape();
    let ring = artwork.find_ring();
    let inks = artwork.edge_colors(&ring);

    // Squared distance to the nearest ring pixel so far, and which it is.
    let reach = width.ceil() as i32 + 1;
    let mut nearest = vec![(i32::MAX, 0u32); out.width() as usize * out.height() as usize];
    for y in (out.y0 - reach).max(src.rect.y0)..(out.y1 + reach).min(src.rect.y1) {
        for i in ring.row(y) {
            let x = ring.pixels[i].x;
            for row in (y - reach).max(out.y0)..(y + reach + 1).min(out.y1) {
                let dy = row - y;
                let at = (row - out.y0) as usize * out.width() as usize;
                let (left, right) = ((x - reach).max(out.x0), (x + reach + 1).min(out.x1));
                if left >= right {
                    continue;
                }
                let slots = &mut nearest[at + (left - out.x0) as usize..at + (right - out.x0) as usize];
                for (dx, slot) in (left - x..).zip(slots) {
                    let far = dx * dx + dy * dy;
                    if far < slot.0 {
                        *slot = (far, i as u32);
                    }
                }
            }
        }
    }
    for (i, (px, (far, ring_pixel))) in data.chunks_exact_mut(n).zip(nearest).enumerate() {
        let (x, y) = (out.x0 + (i % out.width() as usize) as i32, out.y0 + (i / out.width() as usize) as i32);
        if artwork.inside(x, y) {
            let own = src.px(x, y);
            if far == 0 && own[colors] < WEAK {
                artwork.inks.write(inks[ring_pixel as usize], px);
            } else {
                px.copy_from_slice(own);
            }
            px[colors] = 1.0;
        } else if far != i32::MAX {
            // One more than the bleed, as distances count from the middle of the ring pixel. The
            // fraction gives a smooth outer edge.
            let cover = (width + 1.0 - (far as f32).sqrt()).clamp(0.0, 1.0);
            if cover > 0.0 {
                artwork.inks.write(inks[ring_pixel as usize], px);
                px[colors] = cover;
            }
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use photocraft_color::{ColorMode, PixelFormat, SampleType};
    use photocraft_geom::Rect;
    use photocraft_raster::Surface;

    use crate::FilterParams;

    type Pixel = [u8; 5];
    const PINK: [u8; 4] = [0, 77, 0, 0];
    const PURPLE: [u8; 4] = [130, 230, 137, 148];
    const SIDE: i32 = 80;
    const SHEET: Rect = Rect { x0: 0, y0: 0, x1: SIDE, y1: SIDE };

    fn solid([c, m, y, k]: [u8; 4]) -> Pixel {
        [c, m, y, k, 255]
    }

    fn sheet(draw: impl Fn(i32, i32) -> Pixel) -> Surface {
        let mut s = Surface::new(PixelFormat::new(ColorMode::Cmyk, SampleType::U8, true));
        let data: Vec<f32> = (0..SIDE * SIDE).flat_map(|i| draw(i % SIDE, i / SIDE)).map(|v| f32::from(v) / 255.0).collect();
        s.write_region(SHEET, &data);
        s
    }

    /// Distance into the 40 x 40 square in the middle, from 0 at its edge.
    fn depth(x: i32, y: i32) -> i32 {
        (x - 20).min(59 - x).min(y - 20).min(59 - y)
    }

    fn at(s: &Surface, x: i32, y: i32) -> Pixel {
        let px = s.read_region(Rect::new(x, y, x + 1, y + 1));
        std::array::from_fn(|c| (px[c] * 255.0).round() as u8)
    }

    fn bleed(s: &Surface, width: f32) -> Surface {
        let params = FilterParams::Bleed { width, dpi: 300.0 };
        crate::apply_in(s, &params, crate::output_area(&params, s.content_bounds(), SHEET, None), SHEET, None, SHEET)
    }

    #[test]
    fn a_one_pixel_outline_decides_the_bleed() {
        let s = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            0 => [0, 77, 0, 0, 241],
            _ => solid(PURPLE),
        });
        let s = bleed(&s, 7.0);
        for x in 13..20 {
            assert_eq!(at(&s, x, 40), solid(PINK));
        }
        assert_eq!(at(&s, 12, 40)[4], 0);
        assert_eq!(at(&s, 21, 40), solid(PURPLE), "the artwork itself is untouched");
    }

    #[test]
    fn stray_pixels_on_the_edge_do_not_spread() {
        let s = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            0 if y % 12 == 0 => [0, 0, 0, 255, 255],
            _ => solid(PINK),
        });
        let s = bleed(&s, 7.0);
        assert!((25..55).all(|y| at(&s, 15, y) == solid(PINK)));
    }

    #[test]
    fn a_rim_that_keeps_changing_around_a_steady_outline_is_skipped() {
        // Like neon lettering: red leftovers here and there on a pink line.
        let rim = [[13, 170, 40, 0, 230], [4, 249, 235, 0, 230], [20, 120, 0, 0, 230], [0, 221, 120, 0, 230]];
        let s = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            0 => rim[((x + y) / 9 % 4) as usize],
            1..=2 => [21, 95, 0, 0, 255],
            _ => solid(PURPLE),
        });
        let s = bleed(&s, 7.0);
        for y in 24..56 {
            let off: i32 = at(&s, 16, y).iter().zip([21, 95, 0, 0]).map(|(a, b)| (i32::from(*a) - b).abs()).sum();
            assert!(off < 12, "{y}: {:?}", at(&s, 16, y));
        }
    }

    #[test]
    fn two_colours_meet_without_mixing() {
        let s = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            _ if y < 40 => solid(PINK),
            _ => solid(PURPLE),
        });
        let s = bleed(&s, 7.0);
        assert!((20..60).all(|y| at(&s, 16, y) == solid(if y < 40 { PINK } else { PURPLE })));
    }

    #[test]
    fn white_halo_is_replaced_but_a_white_outline_stays() {
        let red = [0, 200, 180, 20, 255];
        let halo = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            0 => [0, 170, 153, 17, 150],
            _ => red,
        });
        assert_eq!(at(&bleed(&halo, 7.0), 16, 40), red);
        let white = sheet(|x, y| match depth(x, y) {
            ..0 => [0; 5],
            0 => [0, 0, 0, 0, 240],
            _ => red,
        });
        assert_eq!(at(&bleed(&white, 7.0), 16, 40), [0, 0, 0, 0, 255]);
    }

    #[test]
    fn faint_dust_gets_no_bleed() {
        let s = sheet(|x, y| if (x, y) == (40, 40) { [0, 0, 0, 255, 90] } else { [0; 5] });
        assert!(bleed(&s, 7.0).content_bounds().is_empty());
    }

    /// The edge of the canvas is not the edge of the artwork, and neither is a tile's.
    #[test]
    fn the_tiling_does_not_show() {
        let s = sheet(|x, y| {
            let far = (x as f32 - 30.0).hypot(y as f32 - 50.0);
            match far as i32 {
                ..25 => solid(PURPLE),
                25..27 => [(x * 3) as u8, 77, (y * 2) as u8, 0, 255],
                27 => [0, 77, 0, 0, 120],
                _ => [0; 5],
            }
        });
        let params = FilterParams::Bleed { width: 9.4, dpi: 300.0 };
        let area = crate::output_area(&params, s.content_bounds(), SHEET, None);
        let run = |tile| crate::apply_tiled(&s, &params, area, SHEET, None, tile, Some(SHEET)).read_region(SHEET);
        let whole = run(256);
        assert_eq!(run(13), whole);
        assert_eq!(run(40), whole);
        assert_eq!(whole[(50 * SIDE as usize) * 5 + 4], 1.0, "the artwork runs off the canvas on the left");
    }

    /// RGB, gray and Lab layers bleed as CMYK ones do, at every depth.
    #[test]
    fn every_colour_mode_gets_its_own_edge_colour() {
        for (mode, outline, fill) in [
            (ColorMode::Rgb, vec![1.0, 0.6, 0.8], vec![0.2, 0.0, 0.4]),
            (ColorMode::Grayscale, vec![0.8], vec![0.2]),
            (ColorMode::Lab, vec![0.8, 0.6, 0.4], vec![0.2, 0.7, 0.2]),
        ] {
            for depth_type in [SampleType::U8, SampleType::U16, SampleType::F32] {
                let mut s = Surface::new(PixelFormat::new(mode, depth_type, true));
                let paint = |s: &mut Surface, inset: i32, color: &[f32]| {
                    let px: Vec<f32> = color.iter().copied().chain([1.0]).collect();
                    s.fill_rect(Rect::new(20 + inset, 20 + inset, 60 - inset, 60 - inset), &px);
                };
                paint(&mut s, 0, &outline);
                paint(&mut s, 2, &fill);
                let edge = s.read_region(Rect::new(20, 40, 21, 41));
                let s = bleed(&s, 5.0);
                let out = s.read_region(Rect::new(16, 40, 17, 41));
                for (a, b) in out.iter().zip(&edge) {
                    assert!((a - b).abs() < 2e-5, "{mode:?} {depth_type:?}: {out:?} {edge:?}");
                }
                assert_eq!(s.read_region(Rect::new(14, 40, 15, 41)).last(), Some(&0.0));
            }
        }
    }
}
