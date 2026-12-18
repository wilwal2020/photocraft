//! A Lighting group's settings (Layer › New Lighting, user request 2026-12-09): lights that shade
//! the flat-coloured drawing beneath, made from maps kept in the group (depth, round shapes, the
//! parts and the lines; optionally Nano Banana's depth and surface directions). The group holds
//! the layers the lights make (shadow, light, rim, highlight…), each an ordinary layer whose mask
//! is made again when the settings change; Make Layers removes the settings and keeps them.
//!
//! The group's own layers are told apart by a role in their XMP packet ([`role_xmp`]), which
//! PSD and `.pcraft` both keep, so no layer ids need relinking.

use photocraft_color::BlendMode;
use serde::{Deserialize, Serialize};

/// What a light is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightKind {
    /// Light from far away (the key light).
    #[default]
    Sun,
    /// A lamp with a position and a reach.
    Lamp,
    /// Light from behind, catching the edges.
    Rim,
    /// Sky above and ground below, in the shadows.
    Ambient,
}

impl LightKind {
    pub fn label(self) -> &'static str {
        match self {
            LightKind::Sun => "Sun",
            LightKind::Lamp => "Lamp",
            LightKind::Rim => "Rim",
            LightKind::Ambient => "Ambient",
        }
    }
}

/// One light. Angles in degrees; positions and lengths in document pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RigLight {
    /// Stable within the group: names the light's own layers.
    pub id: u32,
    pub name: String,
    pub kind: LightKind,
    pub on: bool,
    /// sRGB 0..=1.
    pub color: [f32; 3],
    /// How strong its light layer is (0..=2).
    pub strength: f32,
    /// Where it comes from round the picture: 0 = from the right, 90 = from above.
    pub angle: f32,
    /// How high: 90 = from the viewer, 0 = from the side, below 0 = from behind.
    pub height: f32,
    /// A lamp's position, its height in front of the picture and how far it lights.
    pub x: f32,
    pub y: f32,
    pub lamp_height: f32,
    pub reach: f32,
    /// How much a sun or lamp fades with distance (0..=2; 1 = as a lamp at its first reach): the
    /// far parts and what lies deeper in the picture darker (user request, 2026-12-11).
    pub depth: f32,
    /// A lamp's rays: 1 spreading out from it, 0 parallel, -1 closing in.
    pub spread: f32,
    /// The light's size: how soft its cast shadows are (0..=1).
    pub softness: f32,
    /// Things cast shadows in it.
    pub shadows: bool,
    /// It decides the shadow side (the Shadow layers); otherwise it only adds its light.
    pub shades: bool,
    /// It has a light layer of its own.
    pub light_layer: bool,
    /// A rim's width (0..=1).
    pub width: f32,
    /// Ambient: the sky's and the ground's colours (sRGB 0..=1).
    pub sky: [f32; 3],
    pub ground: [f32; 3],
}

impl Default for RigLight {
    fn default() -> Self {
        Self {
            id: 1,
            name: "Sun".into(),
            kind: LightKind::Sun,
            on: true,
            color: [1.0, 0.93, 0.8],
            strength: 0.6,
            angle: 135.0,
            height: 40.0,
            x: 0.0,
            y: 0.0,
            lamp_height: 200.0,
            reach: 800.0,
            depth: 1.0,
            spread: 1.0,
            softness: 0.15,
            shadows: true,
            shades: true,
            light_layer: true,
            width: 0.35,
            sky: [0.55, 0.62, 0.9],
            ground: [0.95, 0.7, 0.5],
        }
    }
}

impl RigLight {
    /// A new light of `kind` with that kind's starting settings.
    pub fn of(kind: LightKind, id: u32) -> Self {
        let base = RigLight { id, kind, name: kind.label().into(), ..Default::default() };
        match kind {
            LightKind::Sun => base,
            LightKind::Lamp => RigLight { color: [1.0, 0.75, 0.45], strength: 0.9, shades: false, softness: 0.3, ..base },
            LightKind::Rim => RigLight { color: [0.75, 0.9, 1.0], strength: 0.9, angle: 20.0, height: -30.0, shadows: false, shades: false, ..base },
            LightKind::Ambient => RigLight { strength: 0.35, shadows: false, shades: false, ..base },
        }
    }
}

/// Where a map comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MapSource {
    /// Made on this computer (free).
    #[default]
    Local,
    /// Google's Nano Banana 3 (online, paid).
    NanoBanana,
}

/// How a part takes light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Material {
    #[default]
    Matte,
    /// A soft shadow edge and a faint sheen (skin).
    Soft,
    /// Tight, strong highlights (hair, metal, leather).
    Shiny,
    /// Left as it is (eyes, things that glow).
    Ignore,
    /// Part of the backdrop: takes the figure's shadow but has no shape of its own (background
    /// shapes drawn as flats).
    Background,
}

/// One part of the drawing, as the flats divide it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RigPart {
    pub name: String,
    /// Its colour in the Parts map (sRGB bytes).
    pub key: [u8; 3],
    /// Its flat colour, to show it by (sRGB bytes).
    pub color: [u8; 3],
    pub material: Material,
}

/// What a shadow output becomes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShadowAs {
    /// A Shading adjustment layer (colours shift as they should in shade).
    #[default]
    Shading,
    /// A Solid Color layer in a blend mode (Multiply).
    Solid,
}

/// What a light output becomes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightAs {
    /// A Lighting adjustment layer.
    Lighting,
    /// A Solid Color layer in the light's colour, in a blend mode (Color Dodge).
    #[default]
    Solid,
}

/// The layers the lights make.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RigOutputs {
    pub shadow_as: ShadowAs,
    pub shadow_blend: BlendMode,
    /// sRGB 0..=1: a Solid Color shadow's colour.
    pub shadow_color: [f32; 3],
    pub light_as: LightAs,
    pub light_blend: BlendMode,
    pub rim_blend: BlendMode,
    pub highlight_blend: BlendMode,
    pub ambient_blend: BlendMode,
}

impl Default for RigOutputs {
    fn default() -> Self {
        Self {
            shadow_as: ShadowAs::Shading,
            shadow_blend: BlendMode::Multiply,
            shadow_color: [0.62, 0.58, 0.78],
            light_as: LightAs::Solid,
            light_blend: BlendMode::ColorDodge,
            rim_blend: BlendMode::LinearDodge,
            highlight_blend: BlendMode::Screen,
            ambient_blend: BlendMode::SoftLight,
        }
    }
}

/// A Lighting group's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LightRig {
    pub lights: Vec<RigLight>,
    /// Hard (cel) shadow edges, or soft shading.
    pub hard: bool,
    /// 1: the Shadow mask is the shadow, white, and ambient occlusion its own layer (as before
    /// 2026-12-10, the default). 2: the Shadow mask in tones, the main shadow grey and the deep
    /// shadow and occlusion on toward white (`shadow_level`, `deep`).
    pub tones: u8,
    /// How far the shadow side reaches across a form, and how soft hard edges are (0..=1).
    pub shadow_size: f32,
    pub edge: f32,
    pub highlights: bool,
    /// Ambient occlusion's strength in the shadow (0..=1; user request, 2026-12-10, in place of
    /// the old Creases layer; the name is kept for saved files).
    pub creases: f32,
    /// The main shadow's grey in the Shadow mask (0..=1): the deep shadow and occlusion go on
    /// toward white (user request, 2026-12-10: shaded by hand, grey first, white for the darker
    /// shadows, which the user's Shading presets are made for).
    pub shadow_level: f32,
    /// How much of the deeper tone there is, past the main shadow toward white (0..=1).
    pub deep: f32,
    /// How deep the figure is, and how far behind it the backdrop is (share of the long side).
    /// (Roundness, domes for parts without surface directions, went 2026-12-10, user request.)
    pub depth_strength: f32,
    pub backdrop: f32,
    /// The backdrop takes the figure's shadow.
    pub backdrop_shadows: bool,
    /// Light on the line art itself (0..=1; 0 = the lines stay as drawn).
    pub light_on_lines: f32,
    /// With Nano Banana's surfaces: how much of the shading comes from its map at the page's
    /// size rather than the coarser work grid (0..=1), and how much fine relief its directions
    /// add to the depth for small shadows and creases (0..=3).
    pub detail: f32,
    pub relief: f32,
    /// Where the surface directions and the shadows' depth come from.
    pub shapes: MapSource,
    pub shadow_depth: MapSource,
    /// Where the ambient occlusion comes from: worked out from the depth, or Nano Banana's pass
    /// (user request, 2026-12-10).
    pub occlusion_from: MapSource,
    /// The ring the lights are aimed on: its centre and radius (document px; radius 0 = not yet
    /// placed, round the canvas).
    pub ring: [f32; 3],
    pub parts: Vec<RigPart>,
    pub outputs: RigOutputs,
    /// The layers the user chose for what is what (empty: found by themselves).
    pub layers: RigLayers,
}

/// Which layers of the drawing are what (user request, 2026-12-09): the line art, the
/// characters' flat colours, the background. Groups stand for every layer inside them; empty
/// lists leave it to the layers' look (Color Fills are flats, a Line Weight layer is line art).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RigLayers {
    pub line_art: Vec<u64>,
    pub flats: Vec<u64>,
    pub background: Vec<u64>,
}

impl RigLayers {
    pub fn is_empty(&self) -> bool {
        self.line_art.is_empty() && self.flats.is_empty() && self.background.is_empty()
    }
}

impl Default for LightRig {
    fn default() -> Self {
        Self {
            // One light, soft shading (user request, 2026-12-09).
            lights: vec![RigLight::of(LightKind::Sun, 1)],
            hard: false,
            tones: 1,
            shadow_size: 0.5,
            edge: 0.1,
            highlights: true,
            creases: 0.5,
            shadow_level: 0.5,
            deep: 1.0,
            depth_strength: 1.0,
            backdrop: 0.04,
            backdrop_shadows: true,
            light_on_lines: 0.0,
            detail: 1.0,
            relief: 1.0,
            shapes: MapSource::Local,
            shadow_depth: MapSource::Local,
            occlusion_from: MapSource::Local,
            ring: [0.0, 0.0, 0.0],
            parts: Vec::new(),
            outputs: RigOutputs::default(),
            layers: RigLayers::default(),
        }
    }
}

impl LightRig {
    /// Ranges kept: numbers within their limits, at most [`MAX_LIGHTS`] lights with distinct ids.
    pub fn sanitized(mut self) -> Self {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        self.lights.truncate(MAX_LIGHTS);
        let mut seen = std::collections::HashSet::new();
        let mut next = self.lights.iter().map(|l| l.id).max().unwrap_or(0);
        for l in &mut self.lights {
            if l.id == 0 || !seen.insert(l.id) {
                next += 1;
                l.id = next;
                seen.insert(next);
            }
            l.color = l.color.map(|v| c(v, 0.0, 1.0));
            l.sky = l.sky.map(|v| c(v, 0.0, 1.0));
            l.ground = l.ground.map(|v| c(v, 0.0, 1.0));
            l.strength = c(l.strength, 0.0, 2.0);
            l.angle = if l.angle.is_finite() { l.angle.rem_euclid(360.0) } else { 0.0 };
            l.height = c(l.height, -89.0, 90.0);
            l.lamp_height = c(l.lamp_height, 0.0, 1.0e6);
            l.reach = c(l.reach, 1.0, 1.0e6);
            l.depth = c(l.depth, 0.0, 2.0);
            l.spread = c(l.spread, -1.0, 1.0);
            l.x = c(l.x, -1.0e6, 1.0e6);
            l.y = c(l.y, -1.0e6, 1.0e6);
            l.softness = c(l.softness, 0.0, 1.0);
            l.width = c(l.width, 0.0, 1.0);
            l.name = l.name.chars().take(64).collect();
        }
        self.tones = self.tones.clamp(1, 2);
        self.shadow_size = c(self.shadow_size, 0.0, 1.0);
        self.edge = c(self.edge, 0.0, 1.0);
        self.creases = c(self.creases, 0.0, 1.0);
        self.shadow_level = c(self.shadow_level, 0.05, 1.0);
        self.deep = c(self.deep, 0.0, 1.0);
        self.depth_strength = c(self.depth_strength, 0.0, 3.0);
        self.backdrop = c(self.backdrop, 0.0, 0.5);
        self.light_on_lines = c(self.light_on_lines, 0.0, 1.0);
        self.detail = c(self.detail, 0.0, 1.0);
        self.relief = c(self.relief, 0.0, 3.0);
        self.ring = [c(self.ring[0], -1.0e6, 1.0e6), c(self.ring[1], -1.0e6, 1.0e6), c(self.ring[2], 0.0, 1.0e6)];
        self.parts.truncate(MAX_PARTS);
        self.outputs.shadow_color = self.outputs.shadow_color.map(|v| c(v, 0.0, 1.0));
        self
    }

    /// A free light id.
    pub fn next_id(&self) -> u32 {
        self.lights.iter().map(|l| l.id).max().unwrap_or(0) + 1
    }
}

/// The most lights a group has.
pub const MAX_LIGHTS: usize = 16;
/// The most parts listed.
pub const MAX_PARTS: usize = 250;

/// XMP namespace the roles are written in.
const NS: &str = "https://photocraft.app/ns/lighting/1.0/";

/// An XMP packet naming a layer's role in its Lighting group.
pub fn role_xmp(role: &str) -> String {
    let role: String = role.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')).collect();
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:pcLight=\"{NS}\" pcLight:role=\"{role}\"/></rdf:RDF></x:xmpmeta>"
    )
}

/// The role a layer's XMP packet names, if it is one of a Lighting group's.
pub fn role_of(xmp: Option<&str>) -> Option<&str> {
    let x = xmp?;
    if !x.contains(NS) {
        return None;
    }
    let at = x.find("pcLight:role=\"")? + "pcLight:role=\"".len();
    let end = x[at..].find('"')?;
    Some(&x[at..at + end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_round_trip_through_xmp() {
        assert_eq!(role_of(Some(&role_xmp("light:3"))), Some("light:3"));
        assert_eq!(role_of(Some("<x:xmpmeta/>")), None);
        assert_eq!(role_of(None), None);
    }

    #[test]
    fn settings_round_trip_and_are_kept_in_range() {
        let mut r = LightRig::default();
        r.lights.push(RigLight { id: 1, strength: 9.0, angle: -90.0, ..RigLight::of(LightKind::Rim, 1) });
        let r = r.sanitized();
        assert_eq!(r.lights[1].strength, 2.0);
        assert_eq!(r.lights[1].angle, 270.0);
        assert_ne!(r.lights[1].id, 1, "ids stay distinct");
        let json = serde_json::to_string(&r).unwrap();
        let back: LightRig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
        let partial: LightRig = serde_json::from_str(r#"{"hard":true}"#).unwrap();
        assert!(partial.hard && partial.lights.len() == 1);
    }
}
