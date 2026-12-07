//! Line Weight: a Solid Color fill layer whose mask is made from a line art layer, adding weight
//! where its lines meet, at the corners of its shapes and on its curves (`photocraft-algo`'s
//! `line_weight`). The mask is made again when the line art or these settings change; unlinked
//! (settings removed) it is an ordinary fill layer with a mask, to paint on by hand.

use crate::LayerId;
use serde::{Deserialize, Serialize};

/// Which side of a line the weight goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WeightSide {
    #[default]
    Both,
    /// Away from the line's smaller enclosed side (a shape's outside), or a curve's outside.
    Outward,
    /// Into a shape, or a curve's inside.
    Inward,
}

/// A Line Weight layer's settings. Lengths are in document pixels, angles in degrees, amounts
/// 0..=1 of `max_add` unless said otherwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LineWeight {
    /// The line art layer the weight is made from.
    pub source: LayerId,
    /// Everything at once, 0..=4.
    pub strength: f32,
    /// The most a line grows by, px (and never more than three quarters of its own width).
    pub max_add: f32,
    pub joins: f32,
    /// How far along the lines a join's weight reaches, px.
    pub join_reach: f32,
    /// Corners sharper than this keep their points (a star's tips).
    pub sharp_angle: f32,
    /// Weight on round bends (a corner is no bend).
    pub curves: f32,
    /// 0..=1: how much small wobbles and pixel steps are smoothed away, and how large a bend has
    /// to be to count as a curve.
    pub smoothing: f32,
    pub straight: f32,
    pub curve_side: WeightSide,
    pub grow: WeightSide,
    /// Line ends keep their shape over this length, px.
    pub end_keep: f32,
    pub skip_hatching: bool,
    /// 0..=1: higher takes longer strokes for hatching.
    pub hatching_sensitivity: f32,
    pub skip_cross_hatching: bool,
    /// Screentone dots and specks.
    pub skip_tone: bool,
    pub skip_solid: bool,
    /// Ink wider than this is solid black, px.
    pub solid_width: f32,
    /// Lines thinner than this are left alone, px.
    pub min_width: f32,
    /// Weight on the outer outline, px (0: none): lines along the edge of `outline_area` gain it
    /// on their outer side.
    pub outline: f32,
    /// 0..=1: how much of it lines leaving the outline for the inside start with, fading along
    /// them over `outline_reach` px.
    pub outline_inward: f32,
    pub outline_reach: f32,
    /// The alpha channel (by name) holding what the outer outline goes round: a selection of the
    /// flats. `None`: no outer outline.
    pub outline_area: Option<String>,
    /// The outer outline is drawn (off: kept, with its area, but not drawn).
    pub outline_enabled: bool,
    /// The outline tapers to nothing over this at free ends and points, px.
    pub outline_taper: f32,
    /// Where the light comes from, degrees (Photoshop's light angles: 0 from the right, 90 from
    /// the top).
    pub outline_light: f32,
    /// 0..=1: how much heavier the outline is away from the light (and lighter toward it).
    pub outline_shade: f32,
    /// 0..=1: how much the outline swells and thins along its length.
    pub outline_vary: f32,
    /// How long those swells are, px.
    pub outline_vary_length: f32,
    /// Weight fades to nothing over this before a sharp point, px (0: only at the point).
    pub point_taper: f32,
    /// The weight takes the line art's colours (user request): each added pixel the colour of the
    /// nearest line, with the layers clipped to the line art laid over it as over the line art.
    /// The layer then holds those colours as pixels; off, it is a Solid Color fill. Off in files
    /// made before it, on for new layers.
    pub color_from_line_art: bool,
}

impl Default for LineWeight {
    fn default() -> Self {
        LineWeight {
            source: LayerId(0),
            strength: 1.0,
            max_add: 3.0,
            joins: 0.8,
            join_reach: 24.0,
            sharp_angle: 60.0,
            curves: 0.5,
            smoothing: 0.5,
            straight: 0.1,
            curve_side: WeightSide::Inward,
            grow: WeightSide::Both,
            end_keep: 10.0,
            skip_hatching: true,
            hatching_sensitivity: 0.5,
            skip_cross_hatching: true,
            skip_tone: true,
            skip_solid: true,
            solid_width: 18.0,
            min_width: 0.0,
            outline: 0.0,
            outline_inward: 0.5,
            outline_reach: 30.0,
            outline_area: None,
            outline_enabled: true,
            outline_taper: 12.0,
            outline_light: 120.0,
            outline_shade: 0.0,
            outline_vary: 0.0,
            outline_vary_length: 80.0,
            point_taper: 0.0,
            color_from_line_art: false,
        }
    }
}

/// A Line Thinning layer's settings: Line Weight's opposite. The layer is a Solid Color fill
/// clipped to the line art layer it names, whose mask (made from the line art, as Line Weight's
/// is) says how much of each pixel's ink to take away: the compositor erases that much of the
/// line art instead of painting the fill (`photocraft-compose`), and Line Weight layers on the
/// same line art work from what is left. Lengths in document pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LineThin {
    /// The line art layer it thins.
    pub source: LayerId,
    /// How much thinner lines get at most, px of width.
    pub amount: f32,
    /// 0..=1: the most of a line's width that goes.
    pub most: f32,
    /// Lines this thin or thinner are left as they are, px.
    pub min_width: f32,
    /// Lines this wide or wider get all of `amount`, px.
    pub full_width: f32,
    /// -1..=1: how the thinning eases off between the two widths (above 0: mostly the thickest).
    pub curve: f32,
    /// Free line ends taper over this length, px (0: none).
    pub end_taper: f32,
    /// 0..=1: how thin a tip gets (1: to a point).
    pub end_thin: f32,
    /// 0..=1: how much of the thinning is kept off joins.
    pub keep_joins: f32,
    pub join_reach: f32,
    pub smoothing: f32,
    pub skip_hatching: bool,
    pub hatching_sensitivity: f32,
    pub skip_cross_hatching: bool,
    pub skip_tone: bool,
    pub skip_solid: bool,
    pub solid_width: f32,
}

impl Default for LineThin {
    fn default() -> Self {
        LineThin {
            source: LayerId(0),
            amount: 2.0,
            most: 0.6,
            min_width: 1.5,
            full_width: 8.0,
            curve: 0.0,
            end_taper: 16.0,
            end_thin: 0.8,
            keep_joins: 0.5,
            join_reach: 12.0,
            smoothing: 0.5,
            skip_hatching: false,
            hatching_sensitivity: 0.5,
            skip_cross_hatching: false,
            skip_tone: true,
            skip_solid: true,
            solid_width: 18.0,
        }
    }
}
