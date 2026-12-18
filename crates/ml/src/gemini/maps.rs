//! Depth and surface-direction maps of a drawing by Nano Banana 3, for Layer › New Lighting
//! (user request, 2026-12-09). Tried on the user's own flat-coloured drawing: both came back
//! lined up with the line art; the normal map sculpts the face, folds and pleats far beyond what
//! the local depth model and the flats' rounded shapes give, while its depth map gave a jagged
//! outline (so shadows from the local depth were cleaner).

use photocraft_raster::Interrupt;

use super::flats::{Flats, drawn_via};
use super::{availability, key, post};
use crate::MlError;

const DEPTH: &str = "Turn this coloured line drawing into a depth map for 3D relighting: one smooth greyscale height image, as a depth sensor would see the scene if it were a real 3D sculpture. Near is white, far is black. The plain background is one flat wall, pure black. The character is sculpted in full 3D: the face, neck, arms, legs, clothes and hair are rounded volumes with smooth gradients, brightest where they come closest to the viewer. Things in front are brighter than what they cover: an arm or hand in front of the body is brighter than the body, the chin is in front of the neck, the bangs are slightly in front of the forehead, and hair that hangs beside the face or over the shoulders is at the depth where it really hangs, mostly behind the face. No lines, outlines, text, colours, shading from light or texture. Exactly the same framing, positions and silhouettes as the drawing.";

const NORMALS: &str = "Turn this coloured line drawing into a tangent-space normal map for 3D relighting, as used in game engines, of the character sculpted as a real 3D figure. Red is how much a surface faces right, green how much it faces up, blue how much it faces the viewer: a surface facing the viewer is the light lavender blue RGB(128,128,255), surfaces turning right are pinker, turning left more cyan-green, facing up greener-yellow, facing down more purple. The plain background is one flat wall of RGB(128,128,255). The face, neck, arms, legs, clothes and hair are rounded volumes whose colours change smoothly toward their edges, with crisp changes only where one thing passes in front of another. Clothing folds and pleats show as gentle grooves. No lines, outlines, text, real colours, lighting or shadows. Exactly the same framing, positions and silhouettes as the drawing.";

const OCCLUSION: &str = "Turn this coloured line drawing into an ambient occlusion pass for 3D rendering, of the character sculpted as a real 3D figure under an even, overcast sky: one smooth greyscale image, white where a surface is open to the sky, darker where it is shut in. Dark in crevices and creases, in clothing folds and pleats, where an arm meets the body, under the chin and the jaw, under the hair and the bangs, between the fingers, inside the ears, in the eye sockets and where one thing lies close behind another; soft gradients, no hard edges. Open, rounded surfaces and the plain background are pure white. No lines, outlines, text, colours, light from a direction or cast shadows. Exactly the same framing, positions and silhouettes as the drawing.";

/// Which map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    /// Grey: white near, black far.
    Depth,
    /// Red right, green up, blue toward the viewer.
    Normals,
    /// Grey ambient occlusion: white open, dark shut in (user request, 2026-12-10).
    Occlusion,
}

fn words(map: Map) -> &'static str {
    match map {
        Map::Depth => DEPTH,
        Map::Normals => NORMALS,
        Map::Occlusion => OCCLUSION,
    }
}

/// Ask for `map` of `page` (interleaved sRGB, `size` large). Billed: one 2K picture.
pub fn map(page: Vec<f32>, size: (u32, u32), map: Map, ctl: &Interrupt) -> Result<Flats, MlError> {
    let Some(key) = key() else {
        return Err(availability().err().unwrap_or(MlError::Unsupported));
    };
    let what = match map {
        Map::Depth => "depth map",
        Map::Normals => "normal map",
        Map::Occlusion => "ambient occlusion",
    };
    drawn_via(page, size, words(map), what, ctl, &mut |body, ctl| post(&key, body, ctl))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_map_has_its_own_words() {
        assert!(words(Map::Depth).contains("Near is white") && words(Map::Normals).contains("RGB(128,128,255)"));
        assert!(words(Map::Occlusion).contains("ambient occlusion"));
    }
}
