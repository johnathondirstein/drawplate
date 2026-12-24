//! A prime tower the file never labels, found by what it does to the part.
//!
//! When the settings turn the tower on and two filaments print, there is a tower. If no comment says
//! which lines are the tower, `TowerCheck` has nothing to compare. A tower inside a part still
//! leaves a trace: its lines run right across the outer wall, layer after layer. Lines of one
//! part do not. Among 288 sliced files with their tower comments taken out, only the ones with the
//! tower inside the part did this, on 54 of 74 layers.

use super::*;

/// A line has to go on this far past the wall on both sides. Infill that ends on a wall does not.
const PAST_WALL_UM: f64 = 300.0;
const MIN_LAYERS: usize = 3;

#[derive(Default)]
pub(in super::super) struct Unmarked {
    /// The slicer labels the current lines as an outer wall.
    outer_wall: bool,
    /// Counts labels, tool changes and layers. Lines of one run belong together: an unmarked tower
    /// goes on under the last label, so its own lines may cross each other.
    run: usize,
    paths: Vec<Path>,
    /// The first line that runs across a wall, that wall, and how many heights have one.
    found: Option<(Crossing, usize)>,
}

/// A path at the current height.
struct Path {
    at: Segment,
    outer_wall: bool,
    run: usize,
}

/// Where `line` runs right across `wall`, in mm.
fn runs_across(line: &Segment, wall: &Segment) -> Option<[f64; 3]> {
    let (u, v, gap) = (
        delta(line.a, line.b),
        delta(wall.a, wall.b),
        delta(line.a, wall.a),
    );
    let d = cross(u, v) as f64;
    let length = (u[0] as f64).hypot(u[1] as f64);
    if d == 0.0 || length < 2.0 * PAST_WALL_UM {
        return None;
    }
    let (along, on_wall) = (cross(gap, v) as f64 / d, cross(gap, u) as f64 / d);
    let margin = PAST_WALL_UM / length;
    ((margin..=1.0 - margin).contains(&along) && (0.0..=1.0).contains(&on_wall)).then(|| {
        let at = |k: usize| (f64::from(line.a[k]) + along * u[k] as f64) / 1000.0;
        [at(0), at(1), f64::from(line.a[2]) / 1000.0]
    })
}

impl Unmarked {
    /// A label, tool change or layer starts something new.
    pub(in super::super) fn start_run(&mut self, outer_wall: bool) {
        self.outer_wall = outer_wall;
        self.run += 1;
    }

    fn add(&mut self, at: Segment) {
        if self
            .paths
            .first()
            .is_some_and(|first| first.at.a[2] != at.a[2])
        {
            self.close_height();
        }
        if self.paths.len() < MAX_PATHS_PER_LAYER {
            self.paths.push(Path {
                at,
                outer_wall: self.outer_wall,
                run: self.run,
            });
        }
    }

    fn close_height(&mut self) {
        let paths = std::mem::take(&mut self.paths);
        let (walls, runs): (Vec<Segment>, Vec<usize>) = paths
            .iter()
            .filter(|p| p.outer_wall)
            .map(|p| (p.at, p.run))
            .unzip();
        if walls.is_empty() {
            return;
        }
        let grid = Grid::around(&walls);
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); grid.len()];
        for (i, wall) in walls.iter().enumerate() {
            for cell in grid.cells(wall) {
                cells[cell].push(i);
            }
        }
        let hit = paths
            .iter()
            .filter(|line| grid.may_touch(&line.at))
            .find_map(|line| {
                grid.cells(&line.at)
                    .flat_map(|cell| &cells[cell])
                    .filter(|&&i| runs[i] != line.run)
                    .find_map(|&i| {
                        runs_across(&line.at, &walls[i]).map(|at_mm| Crossing {
                            tower: line.at,
                            print: walls[i],
                            at_mm,
                        })
                    })
            });
        if let Some(hit) = hit {
            self.found.get_or_insert((hit, 0)).1 += 1;
        }
    }
}

impl Replay {
    /// The settings promise a tower, and nothing in the file has named one yet.
    fn tower_is_unmarked(&self) -> bool {
        self.declared.tower_means_two_filaments
            && self.declared.used.iter().filter(|used| **used).count() > 1
            && self.tower_blocks == 0
            && self.tower_check.tower_area.is_none()
    }

    pub(super) fn track_unmarked(&mut self, start: [f64; 3], end: [f64; 3], line: usize) {
        use FeatureKind::{BrimOrSkirt, PrimeTower, SupportBody, SupportInterface};
        if self.current_layer == 0
            || !self.tower_is_unmarked()
            || matches!(
                self.current_feature,
                BrimOrSkirt | PrimeTower | SupportBody | SupportInterface
            )
        {
            return;
        }
        let (Some(a), Some(b)) = (microns(start), microns(end)) else {
            return;
        };
        if a[2] == b[2] && a != b {
            let layer = self.current_layer as u32;
            let head = self.active_phys_tool as u8 + 1;
            self.tower_check.unmarked.add(Segment {
                a,
                b,
                line,
                layer,
                shown_layer: layer,
                head,
                support: false,
                sure: true,
                searched: false,
            });
        }
    }

    pub(super) fn finish_unmarked(&mut self) {
        self.tower_check.unmarked.close_height();
        let Some((
            Crossing {
                tower,
                print,
                at_mm: [x, y, z],
            },
            layers,
        )) = self
            .tower_check
            .unmarked
            .found
            .take()
            .filter(|(_, layers)| *layers >= MIN_LAYERS && self.tower_is_unmarked())
        else {
            return;
        };
        let last = if tower.line > print.line {
            tower
        } else {
            print
        };
        let detail = format!(
            "A line (line {}, Head {}) runs right across an outer wall of the part (line {}, Head {}) at X{x:.2} Y{y:.2} Z{z:.2}, and lines do so on {layers} layers. The file turns the prime tower on but does not mark where it is, so this is most likely the tower. In Snapmaker Orca, move the prime tower clear of every part and support, then slice and export again.",
            tower.line, tower.head, print.line, print.head
        );
        self.mark_crossing(&last, [x, y, z], &detail);
        push_repeated(
            &mut self.violations,
            last.line,
            "PRIME_TOWER_CROSSES_PART",
            detail,
            layers,
        );
        if let Some(finding) = self
            .violations
            .items
            .iter_mut()
            .find(|v| v.code == "PRIME_TOWER_CROSSES_PART")
        {
            finding.toolhead = Some(last.head.into());
        }
    }
}
