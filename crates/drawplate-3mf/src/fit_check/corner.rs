#![forbid(unsafe_code)]

//! Lane C. THIN_WALL_OVERFILLED: plastic piled up in the corners around an opening. Runs last among the shape
//! rules and skips an opening for which one of them found a problem.

use super::group::Place;
use super::group::{TOL, along, cell, median, narrow, span, wide};
use super::tight::BLIND;
use super::types::{
    FitCode, Found, Job, LayerView, LineKind, NotChecked, Out, Rule, STEP, Severity, Unit,
};
use super::walls::PROBLEM;
use super::words::{Say, finding_of};
use std::{collections::BTreeMap, f64::consts::PI};

/// Part of the rim that must hold too much plastic. Picked after seeing the numbers of the
/// slices at hand, so it is only good for a caution.
const SHARE: f64 = 0.15;
/// Side of the squares that the rim is sorted into.
const CELL: f64 = 0.4;

#[derive(Debug, Clone, Default)]
pub(crate) struct Cell {
    /// Layers it was seen on, with the highest ratio there.
    pub seen: Vec<(u32, f32)>,
    /// The spot on the rim with the highest ratio of all, and that ratio.
    pub at: [f32; 2],
    pub best: f32,
    pub unknown: bool,
}

/// The surroundings of one opening.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rim {
    pub item: u16,
    pub layers: Vec<u32>,
    pub cells: BTreeMap<[i32; 2], Cell>,
}

#[derive(Default)]
pub(crate) struct Corner {
    /// By track.
    pub(super) rims: BTreeMap<u32, Rim>,
}

impl Rule for Corner {
    fn layer(&mut self, at: &LayerView<'_>) {
        if at.index == 0 {
            return;
        }
        let lw = at.job.paths.lw;
        let every = (0.3 / STEP).round() as usize;
        for chain in &at.slice.chains {
            let Some(number) = chain.track.filter(|_| at.checks_shape(chain.item)) else {
                continue;
            };
            let Some(track) = at.job.tracks.get(number as usize) else {
                continue;
            };
            if track.size[0] > 12.0 + TOL || track.size[1] < 0.8 - TOL {
                continue;
            }
            let rim = self.rims.entry(number).or_default();
            rim.item = chain.item;
            if rim.layers.last() != Some(&(at.index as u32)) {
                rim.layers.push(at.index as u32);
            }
            for s in at.slice.samples[chain.samples.clone()]
                .iter()
                .step_by(every)
            {
                let c = along(s.p, s.n, -0.8 * lw);
                let room = at.slice.edges.disc_solid(c, lw);
                if room < 0.35 * PI * lw * lw {
                    continue;
                }
                let ratio = (at.lines.disc_fill(c, lw) / room) as f32;
                let key = c.map(|x| cell(x + CELL / 2.0, CELL));
                let cell = rim.cells.entry(key).or_default();
                match cell.seen.last_mut() {
                    Some((layer, seen)) if *layer == at.index as u32 => *seen = seen.max(ratio),
                    _ => cell.seen.push((at.index as u32, ratio)),
                }
                if ratio > cell.best {
                    (cell.best, cell.at) = (ratio, narrow(s.p));
                }
                cell.unknown |= at
                    .lines
                    .edge_gap(c, lw, |l| l.kind == LineKind::Unknown)
                    .is_some();
            }
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        let layers = &job.paths.layers;
        for (number, rim) in self.rims {
            // Brim in the opening says nothing about its walls.
            let told = out.findings.iter().any(|f| {
                f.track == Some(number)
                    && f.finding.severity == Severity::Problem
                    && f.finding.code != FitCode::BrimInOpening
            });
            let height: f64 = rim.layers.iter().map(|&k| layers[k as usize].h).sum();
            if told || rim.layers.len() < 5 || height < 1.0 - TOL {
                continue;
            }
            let steady: Vec<(&Cell, f64)> = rim
                .cells
                .values()
                .filter(|c| c.seen.len() as f64 >= 0.6 * rim.layers.len() as f64)
                .map(|c| (c, median(c.seen.iter().map(|&(_, r)| f64::from(r)))))
                .collect();
            let piled = steady.iter().filter(|(_, r)| *r >= PROBLEM - TOL);
            let share = piled.clone().count() as f64 / steady.len().max(1) as f64;
            let Some((worst, ratio)) = piled.clone().max_by(|a, b| a.1.total_cmp(&b.1)) else {
                continue;
            };
            if share < SHARE - TOL {
                continue;
            }
            let track = &job.tracks[number as usize];
            let (Some(&first), Some(&last)) = (rim.layers.first(), rim.layers.last()) else {
                continue;
            };
            let z = span(layers, first, last);
            let at = wide(worst.at);
            if piled.clone().any(|(c, _)| c.unknown) {
                let what = format!("Corners around the {}", track.name);
                out.not_checked
                    .push(NotChecked::new(what, BLIND).at(1, [at[0], at[1], z[0]]));
                continue;
            }
            let place = Place {
                at,
                z,
                places: 1,
                opening: Some(track.name.clone()),
                track: Some(number),
                item: rim.item,
                ..Place::default()
            };
            let say = Say::Corner {
                name: &track.name,
                ratio: *ratio,
            };
            out.findings.push(Found {
                track: place.track,
                item: place.item,
                finding: finding_of(&say, Severity::Caution, &place, share, SHARE, Unit::Share),
            });
        }
    }
}
