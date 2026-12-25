#![forbid(unsafe_code)]

//! "Will this fit?" Compares the sliced paths with the model before anything is printed.
//!
//! It names openings that the commanded plastic narrows or closes, thin walls that get more
//! plastic than they have room for, details that are in the model but not in the paths, and brim
//! laid where another part has to go. It reads what the file commands. Nothing here was measured
//! on a printed part, and the report never says that a part fits.
//!
//! The model is cut at every layer and swept twice from the bottom up. The first sweep asks
//! whether the paths belong to this model at all and follows every opening to its full depth.
//! The second one shows each layer to the rules.

mod align;
mod brim;
mod colour;
mod corner;
mod group;
mod index;
mod lost;
mod model;
mod no_model;
mod outline;
mod paint;
mod paths;
mod section;
mod settings;
mod tight;
mod types;
mod walls;
mod words;

#[cfg(test)]
mod geometry_tests;
#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod rules_tests;
#[cfg(test)]
mod sweep_tests;
#[cfg(test)]
mod testkit;
#[cfg(test)]
mod testkit_tests;

pub use types::{
    FitCheckVerdict, FitCode, FitFinding, FitKind, FitMode, FitOptions, FitReport, NotChecked,
    Severity, Unit,
};

use crate::{
    mesh3mf::{holds_model, normalize_model_path, plate_count},
    sliced::select_plate,
    zip::{EntryReader, extract},
};
use index::LineIndex;
use section::Sweep;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::BufReader,
    ops::Range,
};
use types::{
    ItemState, Job, Layer, LayerView, LineKind, LineUp, Model, Out, PaintSample, Paths, Rule,
    Settings, SettingsSource, Slice, Window,
};

/// Heights the window must reach each way. A side-open slot up to 12 mm wide needs half its
/// width in depth to count as an opening.
const WINDOW_MM: f64 = 6.0;
/// The same in layers, so that very thin layers cannot fill the memory: 65 in all.
const WINDOW_LAYERS: usize = 32;
/// Outer wall with no model anywhere near it, in mm, before it is mentioned.
const STRAY_MM: f64 = 10.0;

/// Checks one plate. `sliced` is a `.gcode.3mf` or loose G-code.
///
/// The model comes from `options.project`, else from the sliced file itself. Without either, only
/// the rules that need none run. `Err` means the input could not be read, or that it does not say
/// which one of several plates is meant.
pub fn check_fit(sliced: &[u8], options: &FitOptions<'_>) -> Result<FitReport, String> {
    if sliced.starts_with(b"PK") {
        let plate = select_plate(sliced, options.plate)?;
        if options.plate.is_none() && plate.count > 1 {
            return Err(several_plates("This file", plate.count));
        }
        let [project, objects] = setting_texts(sliced)?;
        let source = SettingsSource {
            project: project.as_deref(),
            objects: objects.as_deref(),
            plate: Some(plate.index),
        };
        let open = || EntryReader::open(sliced, &plate.entry_name).map(BufReader::new);
        let settings = settings::read_settings(&source, &mut open()?)?;
        let mut paths = paths::read_paths(open()?, &settings)?;
        let model = match options.project {
            Some(project) => Some(project),
            None => holds_model(sliced)?.then_some(sliced),
        };
        return check(&settings, &mut paths, model, Some(plate.index));
    }

    let mut plate = options.plate;
    let mut objects = None;
    if let Some(project) = options.project {
        let plates = plate_count(project)?;
        if plate.is_none() && plates > 1 {
            return Err(several_plates("The project", plates));
        }
        plate = plate.or(Some(1));
        [_, objects] = setting_texts(project)?;
    }
    let source = SettingsSource {
        project: None,
        objects: objects.as_deref(),
        plate,
    };
    let settings = settings::read_settings(&source, &mut { sliced })?;
    let mut paths = paths::read_paths(sliced, &settings)?;
    check(&settings, &mut paths, options.project, plate)
}

fn several_plates(what: &str, count: usize) -> String {
    format!(
        "{what} holds {count} plates and this check answers about one. Nothing was checked. Name the plate."
    )
}

/// The project settings and the part settings of an archive.
fn setting_texts(bytes: &[u8]) -> Result<[Option<String>; 2], String> {
    const PATHS: [&str; 2] = [
        "metadata/project_settings.config",
        "metadata/model_settings.config",
    ];
    let mut out = [None, None];
    for (name, data) in extract(bytes, |name, _| {
        PATHS.contains(&normalize_model_path(name).as_str())
    })? {
        let slot = usize::from(normalize_model_path(&name) != PATHS[0]);
        out[slot] =
            Some(String::from_utf8(data).map_err(|_| format!("{name} is not UTF-8 text."))?);
    }
    Ok(out)
}

/// Everything after the files are open. `plate` is only missing for loose G-code on its own.
fn check(
    settings: &Settings,
    paths: &mut Paths,
    model: Option<&[u8]>,
    plate: Option<u32>,
) -> Result<FitReport, String> {
    let mut out = Out::default();
    let mode = if model.is_some() {
        FitMode::Model
    } else {
        FitMode::PathsOnly
    };
    if let Some(stop) = refusal(settings, paths) {
        out.not_checked.push(stop);
    } else {
        out.not_checked.extend(settings.notes.iter().cloned());
        out.not_checked.extend(paths.notes.iter().cloned());
        match model {
            Some(bytes) => {
                let model = model::plate_bodies(bytes, plate.unwrap_or(1))?;
                compare(settings, paths, &model, &mut out)?;
            }
            None => no_model::check(paths, settings, &mut out),
        }
    }
    Ok(report(settings, paths, mode, plate, out))
}

/// Why nothing on this plate can be checked, if so.
fn refusal(settings: &Settings, paths: &Paths) -> Option<NotChecked> {
    let whole = |why: &str| Some(NotChecked::new("Everything on this plate", why));
    if settings.spiral {
        return whole("it is sliced as a spiral vase, so it has no separate layers to compare.");
    }
    if settings.raft_layers > 0 {
        return whole("it stands on a raft, which this check cannot tell from the part.");
    }
    if let Some(stop) = &paths.stop {
        return Some(stop.clone());
    }
    if paths.layers.is_empty() {
        return whole("no part lines were found in this file.");
    }
    None
}

fn compare(
    settings: &Settings,
    paths: &mut Paths,
    model: &Model,
    out: &mut Out,
) -> Result<(), String> {
    out.not_checked.extend(model.notes.iter().cloned());
    cover_the_model(paths, model, out);
    let paths = &*paths;

    let mut sweep = Sweep::new(&model.bodies, &paths.layers);
    let line_ups = align::line_up(&mut sweep.by_ref().enumerate(), paths);
    // The tracks are only complete once every layer was cut.
    sweep.by_ref().for_each(drop);
    let tracks = sweep.into_tracks();

    let items = item_states(model, line_ups, &mut out.not_checked);
    if !items.iter().any(|i| i.checked) {
        return Ok(());
    }

    let (mut paint, patches, notes) =
        if one_colour(model, paths) || !items.iter().any(|i| i.checked && !i.cut) {
            Default::default()
        } else {
            paint::paint_samples(&model.bodies, &paths.layers, paths.lw)
        };
    out.not_checked.extend(notes);
    paint.sort_by_key(|s| s.layer);

    let job = Job {
        paths,
        settings,
        items: &items,
        tracks: &tracks,
        patches: &patches,
    };
    let mut rules: Vec<Box<dyn Rule>> = vec![
        Box::new(Torn::default()),
        Box::new(Stray::default()),
        Box::new(brim::Brim::default()),
    ];
    if settings.fuzzy_skin {
        out.not_checked.push(NotChecked::new(
            "Narrowed openings and overfilled walls",
            "fuzzy skin moves the walls on purpose.",
        ));
        rules.push(Box::new(lost::Lost::default()));
    } else {
        rules.push(Box::new(tight::Tight::default()));
        rules.push(Box::new(walls::Walls::default()));
        rules.push(Box::new(lost::Lost::default()));
        // Last of the shape rules: it stays quiet where one of them found a problem.
        rules.push(Box::new(corner::Corner::default()));
    }
    if !patches.is_empty() {
        rules.push(Box::new(colour::Colour::default()));
    }
    let mut slices = Sweep::new(&model.bodies, &paths.layers);
    run_rules(&mut slices, &job, &paint, &mut rules)?;
    for rule in rules {
        rule.finish(&job, out);
    }
    Ok(())
}

/// Adds layers without lines up to the top of the model. Without them the model is never cut above
/// the last printed layer, and a detail that stands there and was not printed goes unnoticed.
fn cover_the_model(paths: &mut Paths, model: &Model, out: &mut Out) {
    /// Taller than the printer at the thinnest layers it is sold with. Only a broken file has more.
    const MOST: u32 = 5_000;
    let Some(last) = paths.layers.last().cloned() else {
        return;
    };
    let step = last.h.max(0.05);
    let corners = model
        .bodies
        .iter()
        .filter(|b| !model.items.get(b.item).is_some_and(|i| i.cut))
        .flat_map(|b| &b.verts);
    let top = corners
        .map(|v| v[2])
        .filter(|z| z.is_finite())
        .fold(0.0, f64::max);
    for i in 1..=MOST {
        let layer = Layer {
            top: last.top + f64::from(i) * step,
            h: step,
            lines: paths.lines.len()..paths.lines.len(),
            support: paths.support.len()..paths.support.len(),
        };
        if layer.cut() >= top {
            return;
        }
        paths.layers.push(layer);
    }
    out.not_checked.push(NotChecked::new(
        format!(
            "The model from {:.1} mm up",
            last.top + f64::from(MOST) * step
        ),
        "it reaches far above the last printed layer.",
    ));
}

/// Decides which items may be judged, and says so for the others.
fn item_states(
    model: &Model,
    line_ups: Vec<LineUp>,
    notes: &mut Vec<NotChecked>,
) -> Vec<ItemState> {
    let mut items: Vec<ItemState> = model
        .items
        .iter()
        .map(|i| ItemState {
            name: i.name.clone(),
            cut: i.cut,
            ..ItemState::default()
        })
        .collect();
    for line_up in line_ups {
        if let Some(item) = items.get_mut(usize::from(line_up.item)) {
            item.line_up = Some(line_up);
        }
    }

    if items.is_empty() {
        notes.push(NotChecked::new(
            "Everything on this plate",
            "the model holds no printed parts.",
        ));
        return items;
    }
    let mut refused = Vec::new();
    let mut compared = 0;
    for item in &mut items {
        let name = format!("Everything on {}", item.name);
        let Some(line_up) = &item.line_up else {
            notes.push(NotChecked::new(
                name,
                "no layer above the first one cuts through it.",
            ));
            continue;
        };
        compared += 1;
        match line_up.agrees() {
            Ok(()) => item.checked = true,
            Err(why) => refused.push(NotChecked::new(name, why)),
        }
    }
    // A wrong project can hold a few outlines that happen to match.
    if refused.len() * 2 >= compared
        && let Some(first) = refused.first_mut()
    {
        for item in &mut items {
            item.checked = false;
        }
        first.what = "Everything on this plate".to_owned();
        notes.push(first.clone());
        return items;
    }
    notes.append(&mut refused);
    for item in &mut items {
        let own_layers = item.line_up.as_ref().and_then(|l| l.skipped);
        if let (true, Some([from, to])) = (item.checked, own_layers) {
            item.checked = false;
            notes.push(NotChecked::new(
                format!("Everything on {}", item.name),
                format!(
                    "it has no lines at some heights from {from:.1} to {to:.1} mm up, so its layers differ from the rest of the plate."
                ),
            ));
        }
    }
    items
}

/// True when the model asks for one head and that same head prints everything, or the file never
/// says which head prints. Paint in pieces counts as a second head until it is unfolded.
fn one_colour(model: &Model, paths: &Paths) -> bool {
    let mut asked = BTreeSet::new();
    for body in &model.bodies {
        if !body.split.is_empty() {
            return false;
        }
        // Without a paint list the whole body has its own head.
        asked.extend(body.paint.is_empty().then_some(body.head));
        asked.extend(
            body.paint
                .iter()
                .map(|&p| if p == 0 { body.head } else { p }),
        );
    }
    let used: BTreeSet<u8> = paths.lines.iter().map(|l| l.head).collect();
    asked.len() <= 1 && (used == asked || used.iter().all(|&head| head == 0))
}

/// The layers that must be at hand to judge layer `at`.
fn window(layers: &[Layer], at: usize) -> Range<usize> {
    let top = layers[at].top;
    let low = at.saturating_sub(WINDOW_LAYERS);
    let high = (at + WINDOW_LAYERS + 1).min(layers.len());
    let below = layers[low..at]
        .iter()
        .take_while(|l| top - l.top > WINDOW_MM)
        .count();
    let above = layers[at..high]
        .iter()
        .take_while(|l| l.top - top <= WINDOW_MM)
        .count();
    low + below..at + above
}

/// Shows every layer to every rule, bottom up, once all the layers it may ask for are cut.
fn run_rules(
    slices: &mut dyn Iterator<Item = Slice>,
    job: &Job<'_>,
    paint: &[PaintSample],
    rules: &mut [Box<dyn Rule>],
) -> Result<(), String> {
    let layers = &job.paths.layers;
    let index = |at: usize| {
        let layer = layers.get(at)?;
        Some(LineIndex::new(&job.paths.lines[layer.lines.clone()]))
    };
    let mut near = Window::default();
    let mut below = None;
    let mut lines = index(0);
    for (at, layer) in layers.iter().enumerate() {
        let wanted = window(layers, at);
        while near.layers().end < wanted.end {
            let slice = slices
                .next()
                .ok_or("The model could not be cut at every layer.")?;
            near.slices.push_back(slice);
        }
        while near.first < wanted.start {
            near.slices.pop_front();
            near.first += 1;
        }
        let above = index(at + 1);
        let here = lines.take().ok_or("A layer has no lines.")?;
        let slice = near.get(at).ok_or("A layer was not cut.")?;
        let first = paint.partition_point(|s| (s.layer as usize) < at);
        let count = paint[first..].partition_point(|s| s.layer as usize == at);
        let view = LayerView {
            job,
            index: at,
            layer,
            slice,
            window: &near,
            lines: &here,
            below: below.as_ref(),
            support: &LineIndex::new(&job.paths.support[layer.support.clone()]),
            paint: &paint[first..first + count],
        };
        for rule in rules.iter_mut() {
            rule.layer(&view);
        }
        // Later layers only look down at the outlines.
        let done = at - near.first;
        near.slices[done].samples = Vec::new();
        near.slices[done].chains = Vec::new();
        below = Some(here);
        lines = above;
    }
    Ok(())
}

/// Says where an item's surface was torn, so that no layer is skipped in silence.
#[derive(Default)]
struct Torn {
    /// Layers, bottom of the first and top of the last, by item.
    items: BTreeMap<u16, (usize, f64, f64)>,
}

impl Rule for Torn {
    fn layer(&mut self, at: &LayerView<'_>) {
        let bottom = at.layer.top - at.layer.h;
        for &item in &at.slice.unsound {
            let seen = self.items.entry(item).or_insert((0, bottom, bottom));
            seen.0 += 1;
            seen.2 = at.layer.top;
        }
    }

    fn finish(self: Box<Self>, job: &Job<'_>, out: &mut Out) {
        for (item, (count, from, to)) in self.items {
            let Some(item) = job.items.get(usize::from(item)).filter(|i| i.checked) else {
                continue;
            };
            let mut note = NotChecked::new(
                format!("{} from {from:.1} to {to:.1} mm up", item.name),
                "the model has a hole in its surface there.",
            );
            note.count = count;
            note.z_mm = Some(from);
            out.not_checked.push(note);
        }
    }
}

/// Notices printed walls that belong to nothing in the model. The line-up only asks whether the
/// paths follow each part of the model, so a part missing from the project would go unmentioned.
#[derive(Default)]
struct Stray {
    length: f64,
    spots: usize,
    longest: f64,
    at: [f64; 3],
}

impl Rule for Stray {
    fn layer(&mut self, at: &LayerView<'_>) {
        // The first layer is squashed and widened, and a torn layer cannot tell solid from air.
        if at.index == 0 || !at.slice.unsound.is_empty() {
            return;
        }
        for line in at.lines.lines.iter().filter(|l| l.kind == LineKind::Outer) {
            let [a, b] = [line.a.map(f64::from), line.b.map(f64::from)];
            let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
            let edges = &at.slice.edges;
            if edges.solid(middle) || edges.distance(middle, None, at.job.paths.lw).is_some() {
                continue;
            }
            let length = (b[0] - a[0]).hypot(b[1] - a[1]);
            self.length += length;
            self.spots += 1;
            if length > self.longest {
                self.longest = length;
                self.at = [middle[0], middle[1], at.layer.top];
            }
        }
    }

    fn finish(self: Box<Self>, _job: &Job<'_>, out: &mut Out) {
        if self.length >= STRAY_MM {
            out.not_checked.push(
                NotChecked::new(
                    "Printed walls that belong to no part of the model",
                    "the model may miss a part or be from a different version.",
                )
                .at(self.spots, self.at),
            );
        }
    }
}

fn report(
    settings: &Settings,
    paths: &Paths,
    mode: FitMode,
    plate: Option<u32>,
    out: Out,
) -> FitReport {
    let mut findings: Vec<FitFinding> = out.findings.into_iter().map(|f| f.finding).collect();
    findings.sort_by(|a, b| {
        (a.severity, a.code)
            .cmp(&(b.severity, b.code))
            .then(excess(b).total_cmp(&excess(a)))
            .then(b.places.cmp(&a.places))
            .then(a.z_from_mm.total_cmp(&b.z_from_mm))
            .then(a.y_mm.total_cmp(&b.y_mm))
            .then(a.x_mm.total_cmp(&b.x_mm))
    });
    let not_checked = merge_notes(out.not_checked);
    let has = |severity| findings.iter().any(|f| f.severity == severity);
    let verdict = if has(Severity::Problem) {
        FitCheckVerdict::Problem
    } else if !not_checked.is_empty() {
        FitCheckVerdict::NotChecked
    } else if has(Severity::Caution) {
        FitCheckVerdict::Caution
    } else {
        FitCheckVerdict::Clear
    };
    FitReport {
        schema: "drawplate.fit-check/v1",
        plate,
        mode,
        verdict,
        line_width_mm: paths.lw,
        flow_ratio: settings.flow_ratio.clone(),
        findings,
        not_checked,
        skipped_small: merge_notes(out.skipped_small),
        scope: words::SCOPE.to_vec(),
    }
}

/// How far a finding is past its limit, as a factor.
fn excess(f: &FitFinding) -> f64 {
    let past = f.measured / f.limit;
    let past = match f.kind {
        // Here the piece is too thin, so less is worse.
        FitKind::Shape | FitKind::Skin | FitKind::OpeningWall => past.recip(),
        _ => past,
    };
    if past.is_nan() { 0.0 } else { past }
}

/// Joins entries with the same words. The first one keeps its place.
fn merge_notes(notes: Vec<NotChecked>) -> Vec<NotChecked> {
    let mut out: Vec<NotChecked> = Vec::new();
    for note in notes {
        match out
            .iter_mut()
            .find(|n| n.what == note.what && n.why == note.why)
        {
            Some(same) => same.count += note.count,
            None => out.push(note),
        }
    }
    out
}
