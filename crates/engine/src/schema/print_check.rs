//! Contracts and result types for `inspect.print_check` (`cmd/print_check.rs`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Check the visible bodies for 3D printing: overhangs that need support, walls thinner than the
/// printer can make, whether the part fits the build volume and is closed, and the flat-down
/// orientation with the least overhang.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PrintCheckParams {
    /// The build direction as [x, y, z] (default [0, 0, 1]: printed as modelled, Z up).
    #[serde(default)]
    pub up: Option<serde_json::Value>,
    /// Faces leaning further than this from vertical, facing down, need support (degrees,
    /// 10…80, default 45).
    #[serde(default)]
    pub overhang_angle: Option<f64>,
    /// Walls thinner than this are reported (mm, 0.05…20, default 0.8: two lines of a 0.4 mm
    /// nozzle).
    #[serde(default)]
    pub min_wall: Option<f64>,
    /// The printer's build volume [x, y, z] in mm (default [220, 220, 250]).
    #[serde(default)]
    pub build_volume: Option<serde_json::Value>,
    /// Only this body (default: every visible body).
    #[serde(default)]
    pub body: Option<String>,
}

/// One flat-down orientation tried.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PrintOrientation {
    /// The build direction.
    pub up: [f64; 3],
    /// Overhang needing support in this orientation (mm²).
    pub overhang_mm2: f64,
    /// The print's height (mm).
    pub height_mm: f64,
}

/// What `inspect.print_check` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PrintCheckResult {
    /// Bodies checked.
    pub bodies: Vec<String>,
    /// The build direction used.
    pub up: [f64; 3],
    /// The overhang angle used (degrees).
    pub overhang_angle: f64,
    /// The minimum wall used (mm).
    pub min_wall: f64,
    /// The part's size across, deep and high in the build direction (mm).
    pub size_mm: [f64; 3],
    /// The build volume checked against (mm).
    pub build_volume: [f64; 3],
    /// The part fits the build volume (either way round on the bed).
    pub fits: bool,
    /// Every body is closed (watertight): a slicer reads it as a solid.
    pub closed: bool,
    /// The bodies' volume (mm³).
    pub volume_mm3: f64,
    /// The area of downward faces that need support, not counting faces on the bed (mm²).
    pub overhang_mm2: f64,
    /// That area as a share of the whole surface (0…1).
    pub overhang_share: f64,
    /// Where the overhangs are (up to 24 points, the largest first).
    pub overhang_points: Vec<[f64; 3]>,
    /// The thinnest wall measured (mm), if any wall was measured.
    pub thinnest_mm: Option<f64>,
    /// Places thinner than `min_wall` (up to 24 points, the thinnest first).
    pub thin_points: Vec<[f64; 3]>,
    /// How many measured places are thinner than `min_wall`.
    pub thin_count: usize,
    /// The six flat-down orientations, least overhang first.
    pub orientations: Vec<PrintOrientation>,
    /// Short advice ids, in the order to act on them: too_big, open, thin_walls, rotate,
    /// supports, ready.
    pub advice: Vec<String>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}
