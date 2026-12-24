#![forbid(unsafe_code)]

//! U1 plate heights in mm, with footprint relief reported in micrometers.
use serde::{Deserialize, Serialize};

const STEP: f64 = 2.0;
const SAFE_MIN: [f64; 2] = [22.5, 24.5];
const SAFE_MAX: f64 = 247.5;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BedMeshInput {
    #[serde(alias = "profile_name")]
    pub profile_name: String,
    #[serde(alias = "mesh_min")]
    pub mesh_min: [f64; 2],
    #[serde(alias = "mesh_max")]
    pub mesh_max: [f64; 2],
    pub points: Vec<Vec<f64>>,
    #[serde(alias = "active_profile_name")]
    pub active_profile_name: Option<String>,
    #[serde(alias = "active_min")]
    pub active_min: Option<[f64; 2]>,
    #[serde(alias = "active_max")]
    pub active_max: Option<[f64; 2]>,
    #[serde(alias = "active_points")]
    pub active_points: Option<Vec<Vec<f64>>>,
    #[serde(alias = "fade_end")]
    pub fade_end: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FootprintInput {
    #[serde(alias = "min_x")]
    pub min_x: f64,
    #[serde(alias = "max_x")]
    pub max_x: f64,
    #[serde(alias = "min_y")]
    pub min_y: f64,
    #[serde(alias = "max_y")]
    pub max_y: f64,
    pub label: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BedTopographyReport {
    pub bed_span_um: f64,
    pub fade_end_mm: f64,
    pub fade_disabled: bool,
    pub current_warp_um: f64,
    pub current_max_gradient_mm_per_m: f64,
    pub gradient_warning: bool,
    pub optimal_placement: Option<OptimalPlacement>,
    pub adaptive_feasibility: Option<AdaptiveFeasibility>,
    pub heatmap_grid: HeatmapGrid,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimalPlacement {
    pub opt_min_x: f64,
    pub opt_min_y: f64,
    pub dx_mm: f64,
    pub dy_mm: f64,
    pub optimal_warp_um: f64,
    pub warp_reduction_factor: f64,
    pub max_gradient_mm_per_m: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdaptiveFeasibility {
    pub dx_range: [f64; 2],
    pub dy_range: [f64; 2],
    pub fits_current: bool,
    pub translation_feasible: bool,
    pub excess_width_mm: f64,
    pub excess_height_mm: f64,
    pub max_clamped_squish_error_um: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapGrid {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
    pub z_um: [[f64; 25]; 25],
}

fn bounds(min: [f64; 2], max: [f64; 2]) -> Result<(), String> {
    if (0..2).all(|i| min[i] < max[i] && (max[i] - min[i]).is_finite()) {
        Ok(())
    } else {
        Err("Expected increasing X and Y bounds in mm.".into())
    }
}

struct Surface<'a> {
    points: &'a [Vec<f64>],
    min: [f64; 2],
    scale: [f64; 2],
}

// Cubic Hermite basis with endpoint tangents from neighboring probe heights.
// Repeating the outer sample gives a one-sided tangent on each boundary.
fn axis(u: f64, n: usize) -> ([usize; 4], [f64; 4]) {
    let u = u.clamp(0.0, (n - 1) as f64);
    let i = (u as usize).min(n - 2);
    let t = u - i as f64;
    let blend = t * t * (3.0 - 2.0 * t);
    let a = 0.2 * t * (1.0 - t) * (1.0 - t);
    let b = 0.2 * t * t * (1.0 - t);
    (
        [i.saturating_sub(1), i, i + 1, (i + 2).min(n - 1)],
        [-a, 1.0 - blend + b, blend + a, -b],
    )
}

impl<'a> Surface<'a> {
    fn new(points: &'a [Vec<f64>], min: [f64; 2], max: [f64; 2]) -> Result<Self, String> {
        bounds(min, max)?;
        let w = points.first().map_or(0, Vec::len);
        if w < 2
            || points.len() < 2
            || points
                .iter()
                .any(|row| row.len() != w || row.iter().any(|z| !z.is_finite()))
        {
            return Err("Provide a rectangular mesh with at least two rows and columns.".into());
        }
        let scale = [
            (w - 1) as f64 / (max[0] - min[0]),
            (points.len() - 1) as f64 / (max[1] - min[1]),
        ];
        Ok(Self { points, min, scale })
    }

    fn z(&self, x: f64, y: f64) -> f64 {
        let (cols, wx) = axis((x - self.min[0]) * self.scale[0], self.points[0].len());
        let (rows, wy) = axis((y - self.min[1]) * self.scale[1], self.points.len());
        let mut z = 0.0;
        for j in 0..4 {
            let row = &self.points[rows[j]];
            let mut zx = 0.0;
            for i in 0..4 {
                zx += wx[i] * row[cols[i]];
            }
            z += wy[j] * zx;
        }
        z
    }

    fn gradient(&self, x: f64, y: f64) -> f64 {
        const H: f64 = 0.001;
        let dx = self.z(x + H, y) - self.z(x - H, y);
        let dy = self.z(x, y + H) - self.z(x, y - H);
        dx.hypot(dy) * 1000.0 / (2.0 * H)
    }
}

fn span(values: impl Iterator<Item = f64>) -> f64 {
    let (lo, hi) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), z| {
        (lo.min(z), hi.max(z))
    });
    (hi - lo) * 1000.0
}

// Always include the far edge, even for fractional footprint dimensions.
fn offsets(length: f64) -> impl Iterator<Item = f64> + Clone {
    (0..(length / STEP).ceil() as usize)
        .map(|i| i as f64 * STEP)
        .chain([length])
}

fn samples(x: f64, y: f64, w: f64, h: f64) -> impl Iterator<Item = (f64, f64)> + Clone {
    offsets(h).flat_map(move |v| offsets(w).map(move |u| (x + u, y + v)))
}

fn search(surface: &Surface, f: &FootprintInput, current: f64) -> Option<OptimalPlacement> {
    let (w, h) = (f.max_x - f.min_x, f.max_y - f.min_y);
    let [x0, y0] = SAFE_MIN;
    if w > SAFE_MAX - x0 || h > SAFE_MAX - y0 {
        return None;
    }
    // Share interior samples across all translations. Fractional edges are
    // evaluated separately. Stop a candidate when its span already loses.
    let grid: Vec<Vec<_>> = offsets(SAFE_MAX - y0)
        .map(|v| {
            offsets(SAFE_MAX - x0)
                .map(|u| surface.z(x0 + u, y0 + v))
                .collect()
        })
        .collect();
    let mut best = f64::INFINITY;
    let mut origin = (x0, y0);
    for j in 0..=((SAFE_MAX - y0 - h) / STEP) as usize {
        let y = y0 + j as f64 * STEP;
        'candidate: for i in 0..=((SAFE_MAX - x0 - w) / STEP) as usize {
            let x = x0 + i as f64 * STEP;
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for (r, v) in offsets(h).enumerate() {
                for (c, u) in offsets(w).enumerate() {
                    let z = if u == c as f64 * STEP && v == r as f64 * STEP {
                        grid[j + r][i + c]
                    } else {
                        surface.z(x + u, y + v)
                    };
                    lo = lo.min(z);
                    hi = hi.max(z);
                    if hi - lo >= best {
                        continue 'candidate;
                    }
                }
            }
            best = hi - lo;
            origin = (x, y);
        }
    }
    let (x, y) = origin;
    let optimal_warp_um = best * 1000.0;
    Some(OptimalPlacement {
        opt_min_x: x,
        opt_min_y: y,
        dx_mm: x - f.min_x,
        dy_mm: y - f.min_y,
        optimal_warp_um,
        warp_reduction_factor: current / optimal_warp_um.max(0.1),
        max_gradient_mm_per_m: samples(x, y, w, h)
            .map(|(x, y)| surface.gradient(x, y))
            .fold(0.0, f64::max),
    })
}

pub fn analyze_bed_topography(
    mesh: &BedMeshInput,
    f: &FootprintInput,
) -> Result<BedTopographyReport, String> {
    let surface = Surface::new(&mesh.points, mesh.mesh_min, mesh.mesh_max)?;
    bounds([f.min_x, f.min_y], [f.max_x, f.max_y])?;
    let (w, h) = (f.max_x - f.min_x, f.max_y - f.min_y);
    if w > 270.0 || h > 270.0 {
        return Err("The footprint exceeds the U1 plate dimensions.".into());
    }
    let samples = samples(f.min_x, f.min_y, w, h);
    let current_warp_um = span(samples.clone().map(|(x, y)| surface.z(x, y)));
    let gradient = samples
        .clone()
        .map(|(x, y)| surface.gradient(x, y))
        .fold(0.0, f64::max);
    let adaptive_feasibility = if mesh
        .active_profile_name
        .as_deref()
        .is_some_and(|s| s.starts_with("adaptive-"))
    {
        let (Some(min), Some(max)) = (mesh.active_min, mesh.active_max) else {
            return Err("Provide both corners of the active adaptive mesh.".into());
        };
        bounds(min, max)?;
        let active = mesh
            .active_points
            .as_ref()
            .map(|p| Surface::new(p, min, max))
            .transpose()?;
        let dx = [min[0] - f.min_x, max[0] - f.max_x];
        let dy = [min[1] - f.min_y, max[1] - f.max_y];
        Some(AdaptiveFeasibility {
            dx_range: dx,
            dy_range: dy,
            fits_current: [dx, dy].iter().all(|d| d[0] <= 0.0 && d[1] >= 0.0),
            translation_feasible: dx[0] <= dx[1] && dy[0] <= dy[1],
            excess_width_mm: (dx[0] - dx[1]).max(0.0),
            excess_height_mm: (dy[0] - dy[1]).max(0.0),
            max_clamped_squish_error_um: active.map(|a| {
                samples
                    .map(|(x, y)| (a.z(x, y) - surface.z(x, y)).abs() * 1000.0)
                    .fold(0.0, f64::max)
            }),
        })
    } else {
        None
    };
    let [min_x, min_y] = mesh.mesh_min;
    let [max_x, max_y] = mesh.mesh_max;
    let fade_end_mm = mesh.fade_end.unwrap_or_default();
    Ok(BedTopographyReport {
        bed_span_um: span(mesh.points.iter().flatten().copied()),
        fade_end_mm,
        fade_disabled: fade_end_mm == 0.0,
        current_warp_um,
        current_max_gradient_mm_per_m: gradient,
        gradient_warning: gradient > 5.0,
        optimal_placement: search(&surface, f, current_warp_um),
        adaptive_feasibility,
        heatmap_grid: HeatmapGrid {
            min_x,
            max_x,
            min_y,
            max_y,
            z_um: std::array::from_fn(|j| {
                std::array::from_fn(|i| {
                    surface.z(
                        min_x + (max_x - min_x) * i as f64 / 24.0,
                        min_y + (max_y - min_y) * j as f64 / 24.0,
                    ) * 1000.0
                })
            }),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    fn mesh() -> BedMeshInput {
        let status = crate::tests::u1_status();
        let active = &status["bed_mesh"];
        let full = &active["profiles"]["default"];
        let p = &full["mesh_params"];
        from_value(json!({
            "profileName":"default", "points":full["points"],
            "meshMin":[p["min_x"],p["min_y"]], "meshMax":[p["max_x"],p["max_y"]],
            "activeProfileName":active["profile_name"], "activeMin":active["mesh_min"],
            "activeMax":active["mesh_max"], "activePoints":active["probed_matrix"]
        }))
        .unwrap()
    }

    fn centered(w: f64, h: f64) -> FootprintInput {
        FootprintInput {
            min_x: 135.0 - w / 2.0,
            max_x: 135.0 + w / 2.0,
            min_y: 135.0 - h / 2.0,
            max_y: 135.0 + h / 2.0,
            label: None,
        }
    }

    #[test]
    fn bicubic_reproduces_recorded_adaptive_matrix() {
        let m = mesh();
        let (min, max) = (m.active_min.unwrap(), m.active_max.unwrap());
        let s = Surface::new(m.active_points.as_ref().unwrap(), min, max).unwrap();
        let recorded: Vec<Vec<f64>> =
            from_value(crate::tests::u1_status()["bed_mesh"]["mesh_matrix"].clone()).unwrap();
        for (j, row) in recorded.iter().enumerate() {
            for (i, z) in row.iter().enumerate() {
                let x = min[0] + (max[0] - min[0]) * i as f64 / (row.len() - 1) as f64;
                let y = min[1] + (max[1] - min[1]) * j as f64 / (recorded.len() - 1) as f64;
                assert!(
                    (s.z(x, y) - z).abs() < 0.000002,
                    "{i} {j} {} vs {z}",
                    s.z(x, y)
                );
            }
        }
        assert_eq!(s.z(0.0, 0.0), recorded[0][0]);
    }

    #[test]
    fn bridge_bracket_moves_to_flatter_safe_zone() {
        let m = mesh();
        let r = analyze_bed_topography(&m, &centered(68.0, 30.0)).unwrap();
        let opt = r.optimal_placement.unwrap();
        assert!(r.fade_disabled && !r.gradient_warning);
        assert!((r.bed_span_um - 438.7).abs() < 0.1);
        assert!((r.current_warp_um - 161.677).abs() < 0.001);
        assert!((opt.optimal_warp_um - 24.100).abs() < 0.001, "{opt:?}");
        assert!(opt.warp_reduction_factor > 4.0);
        assert!((22.0..=180.0).contains(&opt.opt_min_x));
        assert!((24.0..=218.0).contains(&opt.opt_min_y));
        assert_eq!(r.heatmap_grid.z_um[12][12], m.points[6][6] * 1000.0);
        assert!(r.adaptive_feasibility.unwrap().fits_current);
    }

    #[test]
    fn largest_recommendation_stays_strictly_inside_pei() {
        let opt = analyze_bed_topography(&mesh(), &centered(225.0, 223.0))
            .unwrap()
            .optimal_placement
            .unwrap();
        assert!(opt.opt_min_x > 22.0 && opt.opt_min_x + 225.0 < 248.0);
        assert!(opt.opt_min_y > 24.0 && opt.opt_min_y + 223.0 < 248.0);
    }

    #[test]
    fn adaptive_excess_and_fractional_placement() {
        let m = mesh();
        let mut f = centered(153.10, 123.10);
        let r = analyze_bed_topography(&m, &f).unwrap();
        let a = r.adaptive_feasibility.unwrap();
        assert!(!a.fits_current && !a.translation_feasible);
        assert!((a.excess_width_mm - 59.32).abs() < 1e-9);
        assert!((a.excess_height_mm - 11.70).abs() < 1e-9);
        assert!(a.max_clamped_squish_error_um.unwrap() > 0.0);
        let opt = r.optimal_placement.unwrap();
        f.min_x += opt.dx_mm;
        f.max_x += opt.dx_mm;
        f.min_y += opt.dy_mm;
        f.max_y += opt.dy_mm;
        let moved = analyze_bed_topography(&m, &f).unwrap();
        assert!((moved.current_warp_um - opt.optimal_warp_um).abs() < 1e-8);
    }

    #[test]
    fn no_false_placement_when_oversize_or_mesh_incomplete() {
        let mut m = mesh();
        let f = centered(227.0, 30.0);
        m.active_points = None;
        let r = analyze_bed_topography(&m, &f).unwrap();
        assert!(r.optimal_placement.is_none());
        assert!(
            analyze_bed_topography(&m, &centered(264.0, 264.0))
                .unwrap()
                .gradient_warning
        );
        assert!(
            r.adaptive_feasibility
                .unwrap()
                .max_clamped_squish_error_um
                .is_none()
        );
        m.points[0].pop();
        assert!(analyze_bed_topography(&m, &f).is_err());
    }
}
