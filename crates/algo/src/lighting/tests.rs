use super::*;

/// A `w` × `h` grid with part 1 in the disc of radius `r` round (cx, cy), the rest backdrop.
fn disc(w: usize, h: usize, (cx, cy): (f32, f32), r: f32) -> Vec<u16> {
    (0..w * h).map(|k| u16::from(((k % w) as f32 - cx).hypot((k / w) as f32 - cy) < r)).collect()
}

fn never() -> bool {
    false
}

#[test]
fn a_disc_puffs_up_into_a_dome() {
    let (w, h) = (300, 300);
    let part = disc(w, h, (150.0, 150.0), 12.0);
    let r = roundness(&part, (w, h), 300, &never).unwrap();
    let at = |x: usize, y: usize| r[y * w + x];
    assert!(at(150, 150) > at(156, 150) && at(156, 150) > at(160, 150), "highest in the middle, falling to the edge");
    assert!(at(5, 5) == 0.0, "nothing outside the part");
    assert!((at(144, 150) - at(156, 150)).abs() < 0.05 * at(150, 150), "even all round");
}

fn lit_disc(dir: [f32; 3]) -> (Scene, Fields) {
    let (w, h) = (300, 300);
    let part = disc(w, h, (150.0, 150.0), 12.0);
    let round = roundness(&part, (w, h), 300, &never).unwrap();
    let depth: Vec<f32> = part.iter().map(|p| f32::from(*p) * 0.5).collect();
    let s = scene(&SceneInput {
        w,
        h,
        depth: &depth,
        shadow_depth: None,
        roundness: &round,
        normals: None,
        part: &part,
        depth_strength: 1.0,
        round_strength: 1.0,
        backdrop: 0.05,
        relief: None,
        relief_strength: 0.0,
    });
    let f = fields(&s, &[Light::Sun { dir, softness: 0.1, shadows: true, fade: Fade::NONE }], &[Material::MATTE, Material::MATTE], &never).unwrap();
    (s, f)
}

#[test]
fn a_light_from_the_left_lights_the_left_of_a_dome() {
    let (s, f) = lit_disc([-1.0, 0.0, 0.6]);
    let form = |x: usize| f.lights[0].form[150 * s.w + x];
    assert!(form(141) > form(150) && form(150) > form(159), "{} {} {}", form(141), form(150), form(159));
    let style = Style { hard: true, shadow_size: 0.5, edge: 0.0 };
    assert!(style.lit(form(141), 1.0, Material::MATTE) > 0.9);
    assert!(style.lit(form(160), 1.0, Material::MATTE) < 0.1);
}

#[test]
fn the_dome_shades_the_backdrop_on_the_far_side_of_the_light() {
    let (s, f) = lit_disc([-1.0, 0.0, 0.5]);
    let cast = |x: usize| f.lights[0].cast[150 * s.w + x];
    assert!(cast(166) < 0.2, "just past the dome on the side away from the light: {}", cast(166));
    assert!(cast(120) > 0.9, "on the light's side: {}", cast(120));
}

/// A light from behind (below the horizon) still casts, as one from the side does (user request,
/// 2026-12-10: past the ring the shadows went).
#[test]
fn a_light_from_behind_still_casts_a_shadow() {
    let (s, f) = lit_disc([-1.0, 0.0, -0.3]);
    let cast = |x: usize| f.lights[0].cast[150 * s.w + x];
    assert!(cast(166) < 0.2, "past the dome on the side away from the light: {}", cast(166));
    assert!(cast(120) > 0.9, "on the light's side: {}", cast(120));
}

#[test]
fn an_arm_in_front_casts_a_shadow_on_the_body() {
    let (w, h) = (160, 160);
    // The body fills the middle; an arm (part 2) crosses in front of it.
    let mut part: Vec<u16> = (0..w * h).map(|k| u16::from((30..130).contains(&(k % w)) && (20..150).contains(&(k / w)))).collect();
    for y in 60..72 {
        for x in 20..140 {
            part[y * w + x] = 2;
        }
    }
    let depth: Vec<f32> = part.iter().map(|p| match p {
        0 => 0.0,
        1 => 0.5,
        _ => 0.9,
    }).collect();
    let flat = vec![0.0; w * h];
    let s = scene(&SceneInput { w, h, depth: &depth, shadow_depth: None, roundness: &flat, normals: None, part: &part, depth_strength: 1.0, round_strength: 0.0, backdrop: 0.1, relief: None, relief_strength: 0.0 });
    // Light from above.
    let f = fields(&s, &[Light::Sun { dir: [0.0, -1.0, 0.6], softness: 0.0, shadows: true, fade: Fade::NONE }], &[Material::MATTE; 3], &never).unwrap();
    let cast = |x: usize, y: usize| f.lights[0].cast[y * w + x];
    assert!(cast(80, 78) < 0.2, "just under the arm: {}", cast(80, 78));
    assert!(cast(80, 40) > 0.9, "above the arm: {}", cast(80, 40));
    assert!(cast(80, 140) > 0.9, "far below the arm: {}", cast(80, 140));
}

#[test]
fn a_hole_in_the_flats_joins_its_part_but_the_outside_stays_backdrop() {
    let (w, h) = (60, 60);
    let mut part = disc(w, h, (30.0, 30.0), 20.0);
    for y in 26..34 {
        for x in 26..34 {
            part[y * w + x] = 0;
        }
    }
    close_parts(&mut part, &vec![0.0; w * h], (w, h));
    assert_eq!(part[30 * w + 30], 1, "the hole is the disc's");
    assert_eq!(part[2 * w + 2], 0, "the corner is backdrop");
}

#[test]
fn a_rim_light_from_the_right_catches_the_right_edge() {
    let (w, h) = (300, 300);
    let part = disc(w, h, (150.0, 150.0), 12.0);
    let round = roundness(&part, (w, h), 300, &never).unwrap();
    let depth: Vec<f32> = part.iter().map(|p| f32::from(*p) * 0.5).collect();
    let s = scene(&SceneInput { w, h, depth: &depth, shadow_depth: None, roundness: &round, normals: None, part: &part, depth_strength: 1.0, round_strength: 1.0, backdrop: 0.05, relief: None, relief_strength: 0.0 });
    let f = fields(&s, &[Light::Rim { angle: 0.0 }], &[Material::MATTE; 2], &never).unwrap();
    let style = Style { hard: true, shadow_size: 0.5, edge: 0.0 };
    // The band reaches 3 % of the long side (9 px) at full width: 0.3 of it is about 3 px.
    let rim = |x: usize| style.rim(f.lights[0].form[150 * w + x], 0.3);
    assert!(rim(160) > 0.9, "the right edge: {}", rim(160));
    assert!(rim(155) < 0.1, "inside the band's width: {}", rim(155));
    assert!(rim(150) < 0.1 && rim(139) < 0.1, "not the middle nor the left edge");
}

#[test]
fn enlarging_and_shrinking_keep_flat_values() {
    let v = vec![0.25f32; 10 * 8];
    let small = shrink(&v, (10, 8), (5, 4));
    assert!(small.iter().all(|x| (x - 0.25).abs() < 1e-6));
    let mut row = Vec::new();
    enlarged_row(&small, (5, 4), (10, 8), 3, &mut row);
    assert_eq!(row.len(), 10);
    assert!(row.iter().all(|x| (x - 0.25).abs() < 1e-6));
}



#[test]
fn relief_from_directions_finds_a_bump_and_not_the_step_between_parts() {
    // Two parts side by side; a round bump (height 6 px, radius 10) in the left one.
    let (w, h) = (400usize, 250usize);
    let part: Vec<u16> = (0..w * h).map(|k| if k % w < 200 { 1 } else { 2 }).collect();
    let bump = |x: f32, y: f32| { let d2 = (x - 100.0).powi(2) + (y - 125.0).powi(2); 6.0 * (-d2 / 50.0).exp() };
    let n: Vec<[f32; 3]> = (0..w * h).map(|k| {
        let (x, y) = ((k % w) as f32, (k / w) as f32);
        let (gx, gy) = ((bump(x + 0.5, y) - bump(x - 0.5, y)), (bump(x, y + 0.5) - bump(x, y - 0.5)));
        let l = (gx * gx + gy * gy + 1.0).sqrt();
        [-gx / l, -gy / l, 1.0 / l]
    }).collect();
    let r = super::relief(&n, &part, w, h);
    let at = |x: usize, y: usize| r[y * w + x];
    assert!(at(100, 125) - at(60, 125) > 4.5, "bump {} beside {}", at(100, 125), at(60, 125));
    assert!(at(300, 125).abs() < 0.3 && (at(201, 125) - at(199, 60)).abs() < 0.5, "{} {} {}", at(300, 125), at(201, 125), at(199, 60));
}

/// Depth and reach apart (user request, 2026-12-11): a longer reach lights further but the fade
/// across the figure stays; the fade is 1 a little nearer than the figure's middle and darker past it.
#[test]
fn a_longer_reach_keeps_the_fade() {
    let fade = Fade { depth: 1.0, near: 100.0, aim: [0.0; 3] };
    let from = [0.0, 0.0, 100.0];
    let (near, far) = ([0.0, 0.0, 30.0], [150.0, 0.0, 0.0]);
    let ratio = |reach: f32| {
        let at = |p: [f32; 3]| reach_window(super::distance(from, p), reach) * fade.at(from, p);
        at(far) / at(near)
    };
    assert!((ratio(500.0) - ratio(5000.0)).abs() < 0.02, "{} vs {}", ratio(500.0), ratio(5000.0));
    assert!(ratio(5000.0) < 0.5);
    assert!(reach_window(250.0, 500.0) > 0.99 && reach_window(500.0, 500.0) == 0.0);
    assert_eq!(Fade { depth: 0.0, ..fade }.at(from, far), 1.0);
    // The sun fades from where a lamp would stand toward it.
    assert_eq!(fade.sun_at([0.0, 0.0, 1.0]), [0.0, 0.0, 100.0]);
}

/// A lamp's spread: its rays spread out from it, run parallel or close in.
#[test]
fn a_lamps_rays_spread_run_parallel_or_close_in() {
    let (pos, aim) = ([0.0, 0.0, 100.0], [0.0; 3]);
    let (a, b) = ([-50.0, 0.0, 0.0], [50.0, 0.0, 0.0]);
    let out = (lamp_dir(pos, 1.0, aim, a), lamp_dir(pos, 1.0, aim, b));
    assert!(out.0[0] > 0.3 && out.1[0] < -0.3, "{out:?}");
    let par = (lamp_dir(pos, 0.0, aim, a), lamp_dir(pos, 0.0, aim, b));
    assert!(par.0.iter().zip(par.1).all(|(p, q)| (p - q).abs() < 1e-5) && (par.0[2] - 1.0).abs() < 1e-5);
    let close = (lamp_dir(pos, -1.0, aim, a), lamp_dir(pos, -1.0, aim, b));
    assert!(close.0[0] < -0.3 && close.1[0] > 0.3, "{close:?}");
}
