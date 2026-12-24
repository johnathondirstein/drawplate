#![forbid(unsafe_code)]

//! The Swap Bill: what each head, material, part and height band costs in head changes.
//!
//! Counts come from replaying the file. Savings come from replaying the same sequence with some
//! work moved or removed, in the file's own order, so they are a floor. A slicer may do better.
//!
//! Time is different. A G-code file does not say how long a head change takes. Every answer
//! names its source: `caller` for a value you measured, `estimate` for the default.

use crate::surface_promise::{
    DUST_MM3, DepositKind, HeadMaterial, Json, MAX_HEADS, Replay, Visit, Work, head_materials,
    head_name, json_number, json_text, printed_visits, replay, swaps_after,
};
use std::collections::{BTreeMap, BTreeSet};

pub const SWAP_BILL_SCHEMA: &str = "drawplate.swap-bill/v1";

/// A planning number, not a measurement of the caller's machine or file.
pub const DEFAULT_SWAP_SECONDS_ESTIMATE: f64 = 11.3;

/// Head changes this many layers apart or closer belong to one height band.
const BAND_JOIN_LAYERS: u32 = 3;

#[derive(Debug, Clone)]
pub struct SwapBillOptions {
    /// Material loaded in each head, `T0` first. `None` falls back to the slicer's own list.
    pub materials: Vec<Option<String>>,
    /// Median seconds for one head change, if you measured it.
    pub swap_seconds: Option<f64>,
    /// A share of the printed plastic below this is tiny. Tower plastic is left out.
    pub tiny_share_pct: f64,
    /// Fewer saved changes than this is not worth a warning.
    pub min_swaps_to_flag: usize,
}

impl Default for SwapBillOptions {
    fn default() -> Self {
        Self {
            materials: Vec::new(),
            swap_seconds: None,
            tiny_share_pct: 1.0,
            min_swaps_to_flag: 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationSource {
    Caller,
    Estimate,
}

impl DurationSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Caller => "caller",
            Self::Estimate => "estimate",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillScope {
    Head,
    Material,
    Part,
    ZBand,
}

impl BillScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Material => "material",
            Self::Part => "part",
            Self::ZBand => "z-band",
        }
    }
}

/// What changes if this work goes away or moves to another head.
#[derive(Debug, Clone, PartialEq)]
pub struct Counterfactual {
    /// Zero-based head that takes the work. `None` means the work is dropped.
    pub to_head: Option<u8>,
    pub swaps_saved: usize,
    /// Zero means the file would need no prime tower for head changes.
    pub swaps_left: usize,
    /// Head-change time only. Tower printing time is extra and is not included.
    pub minutes_saved_est: f64,
    /// Share of the printed plastic, tower excluded, that would change head or disappear.
    pub max_pct_reassigned: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BillLine {
    pub scope: BillScope,
    pub name: String,
    /// Zero-based heads involved.
    pub heads: Vec<u8>,
    pub materials: Vec<String>,
    pub colors: Vec<String>,
    /// Changes onto this head, material or part, or inside this band. Head lines add up to the
    /// total. Part lines may not, because one visit can print several parts.
    pub swaps: usize,
    pub swap_minutes_est: f64,
    /// Everything laid down during the print, tower included.
    pub volume_mm3: f64,
    pub share_pct: f64,
    /// Part and support only.
    pub printed_mm3: f64,
    pub printed_share_pct: f64,
    /// Not known for a part, because the tower serves the whole plate.
    pub tower_mm3: Option<f64>,
    pub grams: Option<f64>,
    pub model_mm3: f64,
    pub support_body_mm3: f64,
    pub support_interface_mm3: f64,
    pub first_layer: u32,
    pub last_layer: u32,
    pub first_z_mm: f64,
    pub last_z_mm: f64,
    pub if_dropped: Option<Counterfactual>,
    /// The best head to hand the work to, judged by changes saved.
    pub if_reassigned: Option<Counterfactual>,
}

/// Very little plastic that causes many head changes.
#[derive(Debug, Clone, PartialEq)]
pub struct TinyShareSwapKiller {
    pub name: String,
    pub head_index: u8,
    /// Set when the work belongs to one part of a busier head.
    pub part: Option<String>,
    pub printed_mm3: f64,
    /// Share of the part and support plastic. This is what decides "tiny".
    pub printed_share_pct: f64,
    /// Share of everything laid down, with the tower plastic this work needs.
    pub share_of_all_plastic_pct: f64,
    pub swaps_saved: usize,
    pub share_of_swaps_pct: f64,
    pub minutes_saved_est: f64,
    /// True when all of it is support interface, which may be there on purpose.
    pub is_support_interface: bool,
    pub advice: String,
}

/// Our count next to the slicer's own, so a reader can trust or question the bill.
#[derive(Debug, Clone, PartialEq)]
pub struct FilamentCheck {
    pub head_index: u8,
    pub replayed_mm: f64,
    pub slicer_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SwapBill {
    pub schema: &'static str,
    pub swaps_total: usize,
    pub slicer_reported_swaps: Option<usize>,
    /// Heads picked up before the first layer. Not part of the bill.
    pub startup_picks: usize,
    /// Pickups in the middle of the print that lay plastic only on the tower, or none at all.
    pub empty_pickups: usize,
    pub empty_pickup_swaps_saved: usize,
    pub swap_seconds: f64,
    pub duration_source: DurationSource,
    pub swap_minutes_est: f64,
    /// Time the tower path takes at the commanded speeds. The real time is longer.
    pub tower_minutes_floor: f64,
    pub total_mm3: f64,
    pub printed_mm3: f64,
    pub tower_mm3: f64,
    /// Plastic laid before the first layer. Not in the totals.
    pub startup_mm3: f64,
    pub layers: u32,
    pub heads: Vec<BillLine>,
    pub materials: Vec<BillLine>,
    pub parts: Vec<BillLine>,
    pub z_bands: Vec<BillLine>,
    pub tiny_share_swap_killers: Vec<TinyShareSwapKiller>,
    pub filament_check: Vec<FilamentCheck>,
    pub summary: String,
    pub notes: Vec<String>,
}

/// The one rule for counting head changes, used by this bill and by the verifier: changes between
/// the first and the last time a head puts plastic down on a layer. A head picked up to warm up
/// before the print, or parked after it, is not a change of the print.
#[derive(Debug, Default)]
pub(crate) struct PrintHeadChanges {
    /// Every head the file picks up, in order, repeats folded.
    pub(crate) order: Vec<u8>,
    printing: bool,
    waiting: usize,
    count: usize,
}

impl PrintHeadChanges {
    fn note(&mut self, head: u8) {
        if self.order.last() != Some(&head) {
            self.order.push(head);
        }
    }

    /// The file picks up `head`. `changed` is false for the first pickup of the file.
    pub(crate) fn picked(&mut self, head: u8, changed: bool) {
        self.note(head);
        self.waiting += usize::from(changed);
    }

    /// `head` puts plastic down on a layer.
    pub(crate) fn printed(&mut self, head: u8) {
        self.note(head);
        if self.printing {
            self.count += self.waiting;
        }
        self.printing = true;
        self.waiting = 0;
    }

    /// `None` when nothing was printed on a layer.
    pub(crate) fn count(&self) -> Option<usize> {
        self.printing.then_some(self.count)
    }
}

/// Work out the bill from the final G-code text.
pub fn build_swap_bill(gcode: &str, options: &SwapBillOptions) -> SwapBill {
    let r = replay(gcode);
    let heads = head_materials(&r, &options.materials);
    let measured = options.swap_seconds.filter(|s| s.is_finite() && *s >= 0.0);
    let visits = printed_visits(&r.visits);
    let b = Bill {
        r: &r,
        heads: &heads,
        visits,
        seconds: measured.unwrap_or(DEFAULT_SWAP_SECONDS_ESTIMATE),
        now: swaps_after(visits, |v, _| Some(v.head)),
        printed_mm3: r
            .by_layer
            .iter()
            .filter(|(k, _)| k.0 > 0 && !k.2.is_waste())
            .map(|(_, v)| v)
            .sum(),
        total_mm3: r
            .by_layer
            .iter()
            .filter(|(k, _)| k.0 > 0)
            .map(|(_, v)| v)
            .sum(),
    };
    let mut changes = PrintHeadChanges::default();
    for (i, v) in r.visits.iter().enumerate() {
        changes.picked(v.head, i > 0);
        if v.printed() {
            changes.printed(v.head);
        }
    }
    let swaps_total = changes.count().unwrap_or(0);
    let working: Vec<Visit> = visits
        .iter()
        .filter(|v| v.useful().next().is_some())
        .cloned()
        .collect();
    let head_lines = b.head_lines();
    let material_lines = b.material_lines();
    let part_lines = b.part_lines();
    let killers = b.killers(&head_lines, options, swaps_total);
    let slicer_reported_swaps = r
        .setting("total filament change")
        .and_then(|v| v.parse().ok());

    let mut notes: Vec<String> = r.gaps.iter().map(|g| (*g).to_string()).collect();
    if options.swap_seconds.is_some() && measured.is_none() {
        notes.push(
            "The swap time you gave is not a usable number, so the default estimate is used."
                .into(),
        );
    }
    if !r.has_labels {
        notes.push("The slicer's feature labels are missing, so tower and part plastic cannot be told apart.".into());
    }
    if slicer_reported_swaps.is_some_and(|n: usize| n != swaps_total) {
        notes.push("The slicer reports a different number of head changes. Check the file before relying on this bill.".into());
    }
    let empty = visits.len() - working.len();
    if empty > 0 {
        notes.push(format!(
            "{empty} head pickups lay plastic only on the prime tower."
        ));
    }
    if swaps_total > 0 {
        notes.push("Swap time leaves out the time spent printing the tower.".into());
    }
    let source = if measured.is_some() {
        DurationSource::Caller
    } else {
        DurationSource::Estimate
    };
    let summary = match killers.first() {
        _ if visits.is_empty() => "This file prints nothing, so there is no bill.".to_string(),
        _ if swaps_total == 0 => {
            "One head prints everything. There are no head changes to pay for.".to_string()
        }
        Some(k) => k.advice.clone(),
        None => format!(
            "{swaps_total} head change{}, about {:.1} minutes at {} s each ({}). No tiny share of plastic causes a large part of them.",
            if swaps_total == 1 { "" } else { "s" },
            b.minutes(swaps_total),
            b.seconds,
            if source == DurationSource::Caller {
                "your measurement"
            } else {
                "an estimate"
            },
        ),
    };
    let sum = |keep: &dyn Fn(u32, DepositKind) -> bool| -> f64 {
        r.by_layer
            .iter()
            .filter(|(k, _)| keep(k.0, k.2))
            .map(|(_, v)| v)
            .sum()
    };
    SwapBill {
        schema: SWAP_BILL_SCHEMA,
        swaps_total,
        slicer_reported_swaps,
        startup_picks: r.visits.iter().take_while(|v| !v.printed()).count(),
        empty_pickups: empty,
        empty_pickup_swaps_saved: b.now - b.now.min(swaps_after(&working, |v, _| Some(v.head))),
        swap_seconds: b.seconds,
        duration_source: source,
        swap_minutes_est: b.minutes(swaps_total),
        tower_minutes_floor: visits.iter().map(|v| v.tower_path_s).sum::<f64>() / 60.0,
        total_mm3: b.total_mm3,
        printed_mm3: b.printed_mm3,
        tower_mm3: sum(&|l, k| l > 0 && k == DepositKind::PrimeTower),
        startup_mm3: sum(&|l, _| l == 0),
        layers: r.layers,
        z_bands: b.band_lines(),
        heads: head_lines,
        materials: material_lines,
        parts: part_lines,
        tiny_share_swap_killers: killers,
        filament_check: b.filament_check(),
        summary,
        notes,
    }
}

struct Bill<'a> {
    r: &'a Replay,
    heads: &'a [HeadMaterial],
    visits: &'a [Visit],
    seconds: f64,
    now: usize,
    printed_mm3: f64,
    total_mm3: f64,
}

/// Plastic picked out for one line of the bill.
#[derive(Default)]
struct Tally {
    model: f64,
    body: f64,
    interface: f64,
    unlabelled: f64,
    tower: f64,
    other: f64,
    by_head: [f64; MAX_HEADS],
    layers: Option<(u32, u32)>,
}

impl Tally {
    fn add(&mut self, head: u8, kind: DepositKind, mm3: f64) {
        match kind {
            DepositKind::PrimeTower => self.tower += mm3,
            DepositKind::SupportBody => self.body += mm3,
            DepositKind::SupportInterface => self.interface += mm3,
            DepositKind::Unlabelled => self.unlabelled += mm3,
            k if k.is_waste() => self.other += mm3,
            _ => self.model += mm3,
        }
        self.by_head[usize::from(head)] += mm3;
    }

    fn reach(&mut self, first: u32, last: u32) {
        self.layers = Some(
            self.layers
                .map_or((first, last), |(a, b)| (a.min(first), b.max(last))),
        );
    }

    fn printed(&self) -> f64 {
        self.model + self.body + self.interface + self.unlabelled
    }

    fn total(&self) -> f64 {
        self.printed() + self.tower + self.other
    }

    fn heads(&self) -> Vec<u8> {
        (0..MAX_HEADS as u8)
            .filter(|h| self.by_head[usize::from(*h)] > 0.0)
            .collect()
    }

    fn main_head(&self) -> Option<u8> {
        self.heads().into_iter().max_by(|a, b| {
            self.by_head[usize::from(*a)]
                .total_cmp(&self.by_head[usize::from(*b)])
                .then(b.cmp(a))
        })
    }
}

fn percent(part: f64, whole: f64) -> f64 {
    if whole > 0.0 {
        part * 100.0 / whole
    } else {
        0.0
    }
}

impl Bill<'_> {
    fn minutes(&self, swaps: usize) -> f64 {
        swaps as f64 * self.seconds / 60.0
    }

    /// Only layers count. The start-up block is not part of the print.
    fn tally(&self, keep: impl Fn(u32, u8, u16) -> bool) -> Tally {
        let mut t = Tally::default();
        for (&(layer, head, kind, object), &mm3) in &self.r.by_layer {
            if layer > 0 && keep(layer, head, object) {
                t.add(head, kind, mm3);
                if !kind.is_waste() {
                    t.reach(layer, layer);
                }
            }
        }
        t
    }

    fn what_if(
        &self,
        moved_mm3: f64,
        to_head: Option<u8>,
        place: impl Fn(&Visit, &Work) -> Option<u8>,
    ) -> Counterfactual {
        let left = swaps_after(self.visits, place).min(self.now);
        let saved = self.now - left;
        Counterfactual {
            to_head,
            swaps_saved: saved,
            swaps_left: left,
            minutes_saved_est: self.minutes(saved),
            max_pct_reassigned: percent(moved_mm3, self.printed_mm3),
        }
    }

    fn line(&self, scope: BillScope, name: String, swaps: usize, t: &Tally) -> BillLine {
        let heads = t.heads();
        let colors: Vec<&str> = self
            .r
            .setting("filament_colour")
            .map(|v| v.split(';').collect())
            .unwrap_or_default();
        let density: Vec<Option<f64>> = self
            .r
            .setting("filament_density")
            .map(|v| v.split(',').map(|d| d.trim().parse().ok()).collect())
            .unwrap_or_default();
        let unique = |mut list: Vec<String>| {
            let mut seen = BTreeSet::new();
            list.retain(|v| !v.is_empty() && seen.insert(v.clone()));
            list
        };
        let (first, last) = t.layers.unwrap_or((0, 0));
        let z = |layer: u32| {
            self.r
                .layer_z_mm
                .get(layer as usize)
                .copied()
                .unwrap_or(0.0)
        };
        BillLine {
            scope,
            name,
            materials: unique(heads.iter().filter_map(|h| self.material(*h)).collect()),
            colors: unique(
                heads
                    .iter()
                    .filter_map(|h| colors.get(usize::from(*h)))
                    .map(|c| c.trim().to_string())
                    .collect(),
            ),
            swaps,
            swap_minutes_est: self.minutes(swaps),
            volume_mm3: t.total(),
            share_pct: percent(t.total(), self.total_mm3),
            printed_mm3: t.printed(),
            printed_share_pct: percent(t.printed(), self.printed_mm3),
            tower_mm3: (scope != BillScope::Part).then_some(t.tower),
            grams: heads
                .iter()
                .map(|h| {
                    let d: f64 = density.get(usize::from(*h)).copied()??;
                    (d.is_finite() && d > 0.0).then_some(t.by_head[usize::from(*h)] * d / 1000.0)
                })
                .sum(),
            heads,
            model_mm3: t.model,
            support_body_mm3: t.body,
            support_interface_mm3: t.interface,
            first_layer: first,
            last_layer: last,
            first_z_mm: z(first),
            last_z_mm: z(last),
            if_dropped: None,
            if_reassigned: None,
        }
    }

    fn material(&self, head: u8) -> Option<String> {
        self.heads
            .get(usize::from(head))
            .and_then(|h| h.material.clone())
    }

    fn label(&self, head: u8) -> String {
        self.material(head)
            .map_or_else(|| head_name(head), |m| format!("{} ({m})", head_name(head)))
    }

    fn arrivals(&self, keep: impl Fn(&Visit) -> bool) -> usize {
        self.visits.iter().skip(1).filter(|v| keep(v)).count()
    }

    /// The best other head to take over a group of heads.
    fn hand_over(&self, group: &[u8], moved_mm3: f64) -> Option<Counterfactual> {
        let mut best: Option<(usize, f64, Counterfactual)> = None;
        for to in (0..MAX_HEADS as u8).filter(|h| !group.contains(h)) {
            let own = self.tally(|_, h, _| h == to).printed();
            if own <= 0.0 {
                continue;
            }
            let c = self.what_if(moved_mm3, Some(to), |v, _| {
                Some(if group.contains(&v.head) { to } else { v.head })
            });
            if best
                .as_ref()
                .is_none_or(|b| (c.swaps_saved, own) > (b.0, b.1))
            {
                best = Some((c.swaps_saved, own, c));
            }
        }
        best.map(|b| b.2)
    }

    fn group_line(&self, scope: BillScope, name: String, group: &[u8]) -> BillLine {
        let t = self.tally(|_, h, _| group.contains(&h));
        let mut line = self.line(scope, name, self.arrivals(|v| group.contains(&v.head)), &t);
        line.if_dropped = Some(self.what_if(t.printed(), None, |v, _| {
            (!group.contains(&v.head)).then_some(v.head)
        }));
        line.if_reassigned = self.hand_over(group, t.printed());
        line
    }

    fn used_heads(&self) -> BTreeSet<u8> {
        self.visits.iter().map(|v| v.head).collect()
    }

    fn head_lines(&self) -> Vec<BillLine> {
        self.used_heads()
            .into_iter()
            .map(|h| self.group_line(BillScope::Head, self.label(h), &[h]))
            .collect()
    }

    fn material_lines(&self) -> Vec<BillLine> {
        let mut groups: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for h in self.used_heads() {
            let name = self
                .material(h)
                .unwrap_or_else(|| format!("Unnamed material in {}", head_name(h)));
            groups.entry(name).or_default().push(h);
        }
        groups
            .into_iter()
            .map(|(name, group)| self.group_line(BillScope::Material, name, &group))
            .collect()
    }

    /// Tower, brim and dust never belong to a part.
    fn part_tally(&self, object: u16) -> Tally {
        let mut t = Tally::default();
        for (&(layer, head, kind, part), &mm3) in &self.r.by_layer {
            if layer > 0 && part == object && !kind.is_waste() {
                t.add(head, kind, mm3);
                t.reach(layer, layer);
            }
        }
        for mm3 in t.by_head.iter_mut().filter(|v| **v < DUST_MM3) {
            *mm3 = 0.0;
        }
        t
    }

    fn part_lines(&self) -> Vec<BillLine> {
        let mut lines = Vec::new();
        for (id, name) in self.r.objects.iter().enumerate() {
            let id = id as u16;
            let t = self.part_tally(id);
            let Some(main) = t.main_head() else { continue };
            let here = |w: &Work| w.object == id;
            let name = if id == 0 {
                "Not named in the file".to_string()
            } else {
                name.clone()
            };
            let mut line = self.line(
                BillScope::Part,
                name,
                self.arrivals(|v| v.useful().any(here)),
                &t,
            );
            line.if_dropped =
                Some(self.what_if(t.printed(), None, |v, w| (!here(w)).then_some(v.head)));
            if t.heads().len() > 1 {
                let moved = t.printed() - t.by_head[usize::from(main)];
                line.if_reassigned = Some(self.what_if(moved, Some(main), |v, w| {
                    Some(if here(w) { main } else { v.head })
                }));
            }
            lines.push(line);
        }
        lines
    }

    fn band_lines(&self) -> Vec<BillLine> {
        let mut bands: Vec<(u32, u32, usize)> = Vec::new();
        for v in self.visits.iter().skip(1) {
            match bands.last_mut() {
                Some(b) if v.layer <= b.1 + BAND_JOIN_LAYERS && v.layer >= b.0 => {
                    b.1 = b.1.max(v.layer);
                    b.2 += 1;
                }
                _ => bands.push((v.layer, v.layer, 1)),
            }
        }
        bands
            .into_iter()
            .map(|(first, last, swaps)| {
                let t = self.tally(|l, _, _| (first..=last).contains(&l));
                let z = |l: u32| self.r.layer_z_mm.get(l as usize).copied().unwrap_or(0.0);
                let name = format!(
                    "Layers {first} to {last}, {:.2} to {:.2} mm",
                    z(first),
                    z(last)
                );
                let mut line = self.line(BillScope::ZBand, name, swaps, &t);
                // Only visits that start and finish inside the band can move without touching the rest.
                let inside = |v: &Visit| v.layer >= first && v.last_layer <= last;
                line.if_reassigned = t
                    .heads()
                    .into_iter()
                    .map(|to| {
                        let moved: f64 = self
                            .visits
                            .iter()
                            .filter(|v| inside(v) && v.head != to)
                            .map(|v| v.volume(|k| !k.is_waste()))
                            .sum();
                        self.what_if(moved, Some(to), |v, _| {
                            Some(if inside(v) { to } else { v.head })
                        })
                    })
                    // Save the most changes while moving the least plastic.
                    .max_by(|a, b| {
                        a.swaps_saved
                            .cmp(&b.swaps_saved)
                            .then(b.max_pct_reassigned.total_cmp(&a.max_pct_reassigned))
                    });
                line
            })
            .collect()
    }

    fn killers(
        &self,
        lines: &[BillLine],
        o: &SwapBillOptions,
        total: usize,
    ) -> Vec<TinyShareSwapKiller> {
        // Many means a quarter or more of every change in the file.
        let many = |saved: usize| saved >= o.min_swaps_to_flag.max(1) && saved * 4 >= total;
        let mut out = Vec::new();
        for line in lines {
            let (Some(&head), Some(best)) = (
                line.heads.first(),
                line.if_reassigned.as_ref().or(line.if_dropped.as_ref()),
            ) else {
                continue;
            };
            if line.printed_mm3 <= 0.0
                || line.printed_share_pct >= o.tiny_share_pct
                || !many(best.swaps_saved)
            {
                continue;
            }
            let only_interface = line.support_interface_mm3 >= line.printed_mm3 * 0.999;
            out.push(self.killer(
                head,
                None,
                line.printed_mm3,
                line.volume_mm3,
                best,
                only_interface,
            ));
        }
        // A stray patch on one part can hide behind a head that is busy elsewhere.
        for id in 0..self.r.objects.len() as u16 {
            let t = self.part_tally(id);
            let Some(main) = t.main_head() else { continue };
            for head in t.heads().into_iter().filter(|h| *h != main) {
                let mm3 = t.by_head[usize::from(head)];
                let flagged = out
                    .iter()
                    .any(|k: &TinyShareSwapKiller| k.head_index == head && k.part.is_none());
                if flagged || percent(mm3, self.printed_mm3) >= o.tiny_share_pct {
                    continue;
                }
                let here = |v: &Visit, w: &Work| v.head == head && w.object == id;
                let best = self.what_if(mm3, Some(main), |v, w| {
                    Some(if here(v, w) { main } else { v.head })
                });
                if many(best.swaps_saved) {
                    let interface: f64 = self
                        .visits
                        .iter()
                        .flat_map(|v| {
                            v.useful()
                                .filter(|w| here(v, w) && w.kind == DepositKind::SupportInterface)
                        })
                        .map(|w| w.volume_mm3)
                        .sum();
                    let part = self.r.objects[usize::from(id)].clone();
                    let tower: f64 = self
                        .visits
                        .iter()
                        .filter(|v| {
                            v.head == head
                                && v.useful().next().is_some()
                                && v.useful().all(|w| w.object == id)
                        })
                        .map(|v| v.volume(|k| k == DepositKind::PrimeTower))
                        .sum();
                    out.push(self.killer(
                        head,
                        Some(part),
                        mm3,
                        mm3 + tower,
                        &best,
                        interface >= mm3 * 0.999,
                    ));
                }
            }
        }
        out.sort_by(|a, b| {
            b.swaps_saved
                .cmp(&a.swaps_saved)
                .then(a.printed_share_pct.total_cmp(&b.printed_share_pct))
        });
        out
    }

    fn killer(
        &self,
        head: u8,
        part: Option<String>,
        mm3: f64,
        with_tower: f64,
        best: &Counterfactual,
        interface: bool,
    ) -> TinyShareSwapKiller {
        let share = percent(mm3, self.printed_mm3);
        let total = self.now;
        let name = self.label(head);
        let place = part
            .as_deref()
            .filter(|p| !p.is_empty())
            .map(|p| format!(" on {p}"))
            .unwrap_or_default();
        let target = best.to_head.map(|h| self.label(h));
        let next = match (interface, target) {
            (true, _) => "It is all support interface, so keep it if you need the clean underside."
                .to_string(),
            (false, Some(t)) => format!("Give that work to {t} if the look or strength allows it."),
            (false, None) => "Leave it out if the part allows it.".to_string(),
        };
        let tower = if best.swaps_left == 0 {
            " With no head changes left, the prime tower is not needed for them."
        } else {
            ""
        };
        TinyShareSwapKiller {
            advice: format!(
                "{name}{place} prints {share:.2}% of the part and support plastic and causes {} of {total} head changes. {next}{tower}",
                best.swaps_saved
            ),
            share_of_all_plastic_pct: percent(with_tower, self.total_mm3),
            name,
            head_index: head,
            part,
            printed_mm3: mm3,
            printed_share_pct: share,
            swaps_saved: best.swaps_saved,
            share_of_swaps_pct: percent(best.swaps_saved as f64, total as f64),
            minutes_saved_est: best.minutes_saved_est,
            is_support_interface: interface,
        }
    }

    fn filament_check(&self) -> Vec<FilamentCheck> {
        let slicer: Vec<Option<f64>> = self
            .r
            .setting("filament used [mm]")
            .map(|v| v.split(',').map(|n| n.trim().parse().ok()).collect())
            .unwrap_or_default();
        self.used_heads()
            .into_iter()
            .map(|h| FilamentCheck {
                head_index: h,
                replayed_mm: self.tally(|_, k, _| k == h).total()
                    / self.r.filament_mm2[usize::from(h)],
                slicer_mm: slicer.get(usize::from(h)).copied().flatten(),
            })
            .collect()
    }
}

impl Counterfactual {
    pub fn to_json(&self) -> String {
        Json::object()
            .number("toHead", self.to_head.map(f64::from))
            .number("swapsSaved", self.swaps_saved as f64)
            .number("swapsLeft", self.swaps_left as f64)
            .number("minutesSavedEst", self.minutes_saved_est)
            .number("maxPctReassigned", self.max_pct_reassigned)
            .end()
    }
}

impl BillLine {
    pub fn to_json(&self) -> String {
        let what_if = |c: &Option<Counterfactual>| {
            c.as_ref()
                .map_or_else(|| "null".into(), Counterfactual::to_json)
        };
        Json::object()
            .text("scope", self.scope.as_str())
            .text("name", &self.name)
            .list(
                "heads",
                self.heads.iter().map(|h| json_number(Some(f64::from(*h)))),
            )
            .list("materials", self.materials.iter().map(|m| json_text(m)))
            .list("colors", self.colors.iter().map(|c| json_text(c)))
            .number("swaps", self.swaps as f64)
            .number("swapMinutesEst", self.swap_minutes_est)
            .number("volumeMm3", self.volume_mm3)
            .number("sharePct", self.share_pct)
            .number("printedMm3", self.printed_mm3)
            .number("printedSharePct", self.printed_share_pct)
            .number("towerMm3", self.tower_mm3)
            .number("grams", self.grams)
            .number("modelMm3", self.model_mm3)
            .number("supportBodyMm3", self.support_body_mm3)
            .number("supportInterfaceMm3", self.support_interface_mm3)
            .number("firstLayer", f64::from(self.first_layer))
            .number("lastLayer", f64::from(self.last_layer))
            .number("firstZMm", self.first_z_mm)
            .number("lastZMm", self.last_z_mm)
            .raw("ifDropped", &what_if(&self.if_dropped))
            .raw("ifReassigned", &what_if(&self.if_reassigned))
            .end()
    }
}

impl TinyShareSwapKiller {
    pub fn to_json(&self) -> String {
        Json::object()
            .text("name", &self.name)
            .number("headIndex", f64::from(self.head_index))
            .maybe_text("part", self.part.as_deref())
            .number("printedMm3", self.printed_mm3)
            .number("printedSharePct", self.printed_share_pct)
            .number("shareOfAllPlasticPct", self.share_of_all_plastic_pct)
            .number("swapsSaved", self.swaps_saved as f64)
            .number("shareOfSwapsPct", self.share_of_swaps_pct)
            .number("minutesSavedEst", self.minutes_saved_est)
            .raw(
                "isSupportInterface",
                if self.is_support_interface {
                    "true"
                } else {
                    "false"
                },
            )
            .text("advice", &self.advice)
            .end()
    }
}

impl SwapBill {
    pub fn to_json(&self) -> String {
        let lines = |l: &[BillLine]| {
            l.iter()
                .map(BillLine::to_json)
                .collect::<Vec<_>>()
                .into_iter()
        };
        Json::object()
            .text("schema", self.schema)
            .number("swapsTotal", self.swaps_total as f64)
            .number(
                "slicerReportedSwaps",
                self.slicer_reported_swaps.map(|n| n as f64),
            )
            .number("startupPicks", self.startup_picks as f64)
            .number("emptyPickups", self.empty_pickups as f64)
            .number(
                "emptyPickupSwapsSaved",
                self.empty_pickup_swaps_saved as f64,
            )
            .number("swapSeconds", self.swap_seconds)
            .text("durationSource", self.duration_source.as_str())
            .number("swapMinutesEst", self.swap_minutes_est)
            .number("towerMinutesFloor", self.tower_minutes_floor)
            .number("totalMm3", self.total_mm3)
            .number("printedMm3", self.printed_mm3)
            .number("towerMm3", self.tower_mm3)
            .number("startupMm3", self.startup_mm3)
            .number("layers", f64::from(self.layers))
            .list("heads", lines(&self.heads))
            .list("materials", lines(&self.materials))
            .list("parts", lines(&self.parts))
            .list("zBands", lines(&self.z_bands))
            .list(
                "tinyShareSwapKillers",
                self.tiny_share_swap_killers
                    .iter()
                    .map(TinyShareSwapKiller::to_json),
            )
            .list(
                "filamentCheck",
                self.filament_check.iter().map(|c| {
                    Json::object()
                        .number("headIndex", f64::from(c.head_index))
                        .number("replayedMm", c.replayed_mm)
                        .number("slicerMm", c.slicer_mm)
                        .end()
                }),
            )
            .text("summary", &self.summary)
            .list("notes", self.notes.iter().map(|n| json_text(n)))
            .end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOOTER: &str = "; filament_type = PLA;PETG;PLA;TPU\n; filament_colour = #111111;#FF8800;#FFFFFF;#222222\n; filament_density = 1.24,1.27,1.24,1.21\n; filament_diameter = 1.75,1.75,1.75,1.75\n";

    /// One 10 mm line that feeds `e` millimetres of filament.
    fn line(label: &str, e: f64) -> String {
        format!(";TYPE:{label}\n;WIDTH:0.5\nG1 X10 Y10 F6000\nG1 X20 E{e} F1200\n")
    }

    /// Each entry is one layer: the head changes and prints written as `head label amount`.
    fn print(layers: &[&[(u8, &str, f64)]]) -> String {
        let mut text = String::from("G28\nG90\nM83\nT0\nG1 X1 Y1 Z0.2 F6000\n");
        for (i, layer) in layers.iter().enumerate() {
            let z = 0.2 * (i + 1) as f64;
            text += &format!(";LAYER_CHANGE\n;Z:{z:.1}\n;HEIGHT:0.2\nG1 Z{z:.1} F600\n");
            for (head, label, e) in *layer {
                text += &format!("T{head}\n{}", line(label, *e));
            }
        }
        text + FOOTER
    }

    fn bill(text: &str) -> SwapBill {
        build_swap_bill(text, &SwapBillOptions::default())
    }

    const MM2: f64 = std::f64::consts::PI * 1.75 * 1.75 / 4.0;

    #[test]
    fn there_and_back_costs_two_and_a_middle_stop_costs_one() {
        let b = bill(&print(&[
            &[(0, "Outer wall", 10.0)],
            &[(1, "Outer wall", 2.0), (0, "Outer wall", 10.0)],
        ]));
        assert_eq!(
            (b.swaps_total, b.heads[0].swaps, b.heads[1].swaps),
            (2, 1, 1)
        );
        let gone = b.heads[1].if_dropped.as_ref().unwrap();
        assert_eq!((gone.swaps_saved, gone.swaps_left), (2, 0));
        // A to B to C. Without B the file still changes once.
        let b = bill(&print(&[&[
            (0, "Outer wall", 9.0),
            (1, "Outer wall", 2.0),
            (2, "Outer wall", 9.0),
        ]]));
        assert_eq!(b.swaps_total, 2);
        assert_eq!(b.heads[1].if_dropped.as_ref().unwrap().swaps_saved, 1);
        assert_eq!(
            b.heads.iter().map(|h| h.swaps).sum::<usize>(),
            b.swaps_total
        );
        // Heads 1 and 3 both hold PLA, so giving one the other's work also saves changes.
        assert_eq!(
            b.materials
                .iter()
                .map(|m| (m.name.as_str(), m.heads.len()))
                .collect::<Vec<_>>(),
            [("PETG", 1), ("PLA", 2)]
        );
    }

    #[test]
    fn plastic_shares_and_layers_are_exact() {
        let b = bill(&print(&[
            &[(0, "Outer wall", 30.0)],
            &[
                (0, "Outer wall", 30.0),
                (1, "Support interface", 2.0),
                (1, "Prime tower", 8.0),
            ],
            &[(0, "Sparse infill", 30.0)],
        ]));
        let (pla, petg) = (&b.heads[0], &b.heads[1]);
        assert!(
            (b.total_mm3 - 100.0 * MM2).abs() < 1e-9 && (b.printed_mm3 - 92.0 * MM2).abs() < 1e-9
        );
        assert!((pla.share_pct - 90.0).abs() < 1e-9 && (petg.share_pct - 10.0).abs() < 1e-9);
        assert!((petg.printed_share_pct - 200.0 / 92.0).abs() < 1e-9);
        assert!(
            (petg.tower_mm3.unwrap() - 8.0 * MM2).abs() < 1e-9
                && (petg.support_interface_mm3 - 2.0 * MM2).abs() < 1e-9
        );
        assert_eq!(
            (
                pla.first_layer,
                pla.last_layer,
                petg.first_layer,
                petg.last_layer
            ),
            (1, 3, 2, 2)
        );
        assert!(
            (petg.first_z_mm - 0.4).abs() < 1e-9
                && (petg.grams.unwrap() - 10.0 * MM2 * 1.27 / 1000.0).abs() < 1e-9
        );
        assert_eq!(
            (petg.materials[0].as_str(), petg.colors[0].as_str()),
            ("PETG", "#FF8800")
        );
        let moved = petg.if_reassigned.as_ref().unwrap();
        assert_eq!((moved.to_head, moved.swaps_saved), (Some(0), 2));
        assert!((moved.max_pct_reassigned - petg.printed_share_pct).abs() < 1e-9);
    }

    #[test]
    fn heater_commands_startup_picks_and_parking_are_not_swaps() {
        let text = print(&[&[(0, "Outer wall", 10.0)], &[(1, "Outer wall", 10.0)]])
            .replacen(
                "T0\n",
                "T1\nT2\nT0\nT0\nM104 S200 T3\nTIMELAPSE_START\nTEST\nT255\n",
                1,
            )
            .replace(FOOTER, "M104 T1 S0\nT0\n")
            + FOOTER;
        let b = bill(&text);
        assert_eq!((b.swaps_total, b.startup_picks), (1, 3));
        assert_eq!(b.heads.len(), 2);
    }

    #[test]
    fn plastic_pulled_back_and_returned_is_not_counted() {
        let text = print(&[
            &[(0, "Outer wall", 10.0)],
            &[(1, "Outer wall", 5.0)],
            &[(0, "Outer wall", 10.0)],
        ])
        .replace("T1\n", "G1 E-10 F1800\nT1\nG1 E-2 F1800\nG1 E2 F1800\n")
        .replacen(";Z:0.6\n", ";Z:0.6\nT0\nG1 E10 F1800\n", 1);
        let b = bill(&text);
        assert!(
            (b.heads[0].volume_mm3 - 20.0 * MM2).abs() < 1e-9
                && (b.heads[1].volume_mm3 - 5.0 * MM2).abs() < 1e-9
        );
        assert!((b.filament_check[0].replayed_mm - 20.0).abs() < 1e-9);
    }

    #[test]
    fn the_slicers_own_count_is_compared() {
        let text = print(&[&[(0, "Outer wall", 10.0)], &[(1, "Outer wall", 5.0)]]);
        let good = bill(
            &(text.clone()
                + "; total filament change = 1\n; filament used [mm] = 10.00, 5.00, 0.00, 0.00\n"),
        );
        assert_eq!(
            (good.slicer_reported_swaps, good.filament_check[1].slicer_mm),
            (Some(1), Some(5.0))
        );
        assert!(!good.notes.iter().any(|n| n.contains("different number")));
        let bad = bill(&(text + "; total filament change = 9\n"));
        assert!(bad.notes.iter().any(|n| n.contains("different number")));
    }

    /// Ten layers with a speck of the second head on each of five.
    fn specks(label: &str, amount: f64) -> String {
        let quiet: &[(u8, &str, f64)] = &[(0, "Outer wall", 100.0)];
        let busy = [
            (0, "Outer wall", 50.0),
            (1, label, amount),
            (0, "Outer wall", 50.0),
        ];
        let layers: Vec<&[(u8, &str, f64)]> = (0..10)
            .map(|i| if i % 2 == 0 { quiet } else { &busy[..] })
            .collect();
        print(&layers)
    }

    #[test]
    fn a_tiny_share_with_many_swaps_is_flagged() {
        let b = bill(&specks("Outer wall", 1.0));
        assert_eq!((b.swaps_total, b.tiny_share_swap_killers.len()), (10, 1));
        let k = &b.tiny_share_swap_killers[0];
        assert_eq!(
            (k.head_index, k.swaps_saved, k.is_support_interface),
            (1, 10, false)
        );
        assert!(
            (k.printed_share_pct - 500.0 / 1005.0).abs() < 1e-9
                && (k.share_of_swaps_pct - 100.0).abs() < 1e-9
        );
        assert!((k.minutes_saved_est - 10.0 * DEFAULT_SWAP_SECONDS_ESTIMATE / 60.0).abs() < 1e-9);
        assert!(
            k.advice.contains("10 of 10") && b.summary == k.advice,
            "{}",
            k.advice
        );
        // Interface may be there on purpose, and the advice says so.
        let k = bill(&specks("Support interface", 1.0))
            .tiny_share_swap_killers
            .remove(0);
        assert!(k.is_support_interface && k.advice.contains("keep it if you need"));
        // A real share of the plastic is not tiny, however often it swaps.
        assert!(
            bill(&specks("Outer wall", 5.0))
                .tiny_share_swap_killers
                .is_empty()
        );
        // Two swaps are not worth a warning.
        let few = print(&[
            &[(0, "Outer wall", 500.0)],
            &[(1, "Outer wall", 1.0), (0, "Outer wall", 500.0)],
        ]);
        assert!(bill(&few).tiny_share_swap_killers.is_empty());
    }

    #[test]
    fn a_stray_patch_on_one_part_is_found_behind_a_busy_head() {
        // Head 2 prints all of "b" on layer 1, then only specks on "a".
        let mut text =
            String::from("G28\nM83\nT0\nG1 X1 Y1 Z0.2 F6000\n;LAYER_CHANGE\n;Z:0.2\n;HEIGHT:0.2\n");
        let part = |name: &str, body: &str| {
            format!("EXCLUDE_OBJECT_START NAME={name}\n{body}EXCLUDE_OBJECT_END NAME={name}\n")
        };
        text += &(part("a", &line("Outer wall", 50.0))
            + "T1\n"
            + &part("b", &line("Outer wall", 500.0))
            + "T0\n");
        for i in 2..8 {
            text += &format!(";LAYER_CHANGE\n;Z:{:.1}\n;HEIGHT:0.2\n", 0.2 * f64::from(i));
            text += &(part("a", &line("Outer wall", 50.0))
                + "T1\n"
                + &part("a", &line("Outer wall", 0.5))
                + "T0\n");
        }
        let b = bill(&(text + &line("Brim", 1.0) + FOOTER));
        assert_eq!(b.swaps_total, 14);
        let k = &b.tiny_share_swap_killers[0];
        assert_eq!(
            (k.part.as_deref(), k.head_index, k.swaps_saved),
            (Some("a"), 1, 12)
        );
        assert_eq!(
            b.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        let a = &b.parts[0];
        assert_eq!((a.first_layer, a.last_layer, a.tower_mm3), (1, 7, None));
        assert_eq!(
            a.if_reassigned.as_ref().map(|c| (c.to_head, c.swaps_saved)),
            Some((Some(0), 12))
        );
    }

    #[test]
    fn the_time_source_is_always_named() {
        let text = specks("Outer wall", 1.0);
        let ask = |s| {
            build_swap_bill(
                &text,
                &SwapBillOptions {
                    swap_seconds: s,
                    ..SwapBillOptions::default()
                },
            )
        };
        let mine = ask(Some(30.0));
        assert_eq!(
            (mine.duration_source.as_str(), mine.swap_minutes_est),
            ("caller", 5.0)
        );
        for unusable in [None, Some(f64::NAN), Some(-1.0), Some(f64::INFINITY)] {
            let b = ask(unusable);
            assert_eq!(
                (b.duration_source.as_str(), b.swap_seconds),
                ("estimate", DEFAULT_SWAP_SECONDS_ESTIMATE)
            );
            assert_eq!(
                b.notes.iter().any(|n| n.contains("not a usable number")),
                unusable.is_some()
            );
            assert!(b.to_json().contains("\"durationSource\":\"estimate\""));
        }
    }

    #[test]
    fn a_pickup_that_prints_only_tower_is_counted() {
        let b = bill(&print(&[
            &[(0, "Outer wall", 50.0)],
            &[(1, "Prime tower", 5.0), (0, "Outer wall", 50.0)],
            &[(1, "Support interface", 5.0), (0, "Outer wall", 50.0)],
        ]));
        assert_eq!(
            (b.swaps_total, b.empty_pickups, b.empty_pickup_swaps_saved),
            (4, 1, 2)
        );
        // With the interface gone, nothing needs that head, so its tower visit goes too.
        assert_eq!(b.heads[1].if_dropped.as_ref().unwrap().swaps_left, 0);
    }

    #[test]
    fn swaps_far_apart_land_in_separate_bands() {
        let quiet: &[(u8, &str, f64)] = &[(0, "Outer wall", 10.0)];
        let busy: &[(u8, &str, f64)] = &[(1, "Outer wall", 1.0), (0, "Outer wall", 10.0)];
        let b = bill(&print(&[
            quiet, busy, busy, quiet, quiet, quiet, quiet, quiet, busy, quiet,
        ]));
        let bands: Vec<(u32, u32, usize)> = b
            .z_bands
            .iter()
            .map(|z| (z.first_layer, z.last_layer, z.swaps))
            .collect();
        assert_eq!(bands, [(2, 3, 4), (9, 9, 2)]);
        assert_eq!(
            b.z_bands[0]
                .if_reassigned
                .as_ref()
                .map(|c| (c.to_head, c.swaps_saved)),
            Some((Some(0), 4))
        );
        assert_eq!(
            b.z_bands.iter().map(|z| z.swaps).sum::<usize>(),
            b.swaps_total
        );
    }

    #[test]
    fn a_colour_change_partway_up_cannot_be_moved_for_free() {
        let b = bill(&print(&[
            &[(0, "Outer wall", 9.0)],
            &[(0, "Outer wall", 9.0)],
            &[(1, "Outer wall", 9.0)],
            &[(1, "Outer wall", 9.0)],
        ]));
        assert_eq!((b.swaps_total, b.z_bands.len()), (1, 1));
        assert_eq!(b.z_bands[0].if_reassigned.as_ref().unwrap().swaps_saved, 0);
    }

    #[test]
    fn missing_labels_still_give_a_swap_count_and_a_warning() {
        let bare: String = specks("Outer wall", 1.0)
            .lines()
            .filter(|l| !l.starts_with(";TYPE"))
            .fold(String::new(), |t, l| t + l + "\n");
        let b = bill(&bare);
        assert_eq!(b.swaps_total, 10);
        assert!(b.notes.iter().any(|n| n.contains("labels are missing")));
    }

    #[test]
    fn empty_and_single_head_files_have_no_bill() {
        for text in ["", "T1\nT0\n", ";LAYER_CHANGE\n"] {
            let b = bill(text);
            assert_eq!((b.swaps_total, b.heads.len()), (0, 0));
            assert!(b.summary.contains("prints nothing") && !b.to_json().contains("NaN"));
        }
        let b = bill(&print(&[&[(0, "Outer wall", 5.0)]]));
        assert_eq!(
            (
                b.swaps_total,
                b.heads.len(),
                b.heads[0].if_reassigned.is_none()
            ),
            (0, 1, true)
        );
        assert!(b.summary.contains("no head changes"));
    }
}
