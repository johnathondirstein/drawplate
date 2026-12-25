//! A print history that says what it does not know.
//!
//! Printer readings arrive with holes in them. This tracker keeps every print
//! history that fits the readings and reports a fact only when all of them
//! agree. A hole is never filled in with a guess.
//!
//! Histories are tracked as the set of places the print could be, each with the
//! fewest and most head swaps that lead there. Both ends of that range are
//! always reachable, so the reported range is exact for the stated rules.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintState {
    Standby,
    Printing,
    Paused,
    Complete,
    Cancelled,
    Error,
}

/// One reading. `None` means the reading did not include that field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation {
    pub t_s: f64,
    pub layer: Option<u32>,
    pub active_head: Option<u8>,
    pub print_state: PrintState,
    /// Updates known to be lost just before this one.
    pub seq_gap: u32,
}

/// One stretch of the sliced file: this head, on this layer, in file order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedStretch {
    pub layer: u32,
    pub head: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrackerRules {
    pub heads: u8,
    /// Two swaps cannot be closer together than this. `None` means no limit is
    /// known, so a hole may hide any number of swaps.
    pub min_swap_s: Option<f64>,
    /// Longer silence than this counts as a hole, even with no lost updates.
    pub max_silence_s: f64,
    /// The sliced order of heads, if the file is known. Only valid while the
    /// printer follows that file; an unplanned refill swap breaks it.
    pub plan: Vec<PlannedStretch>,
}

impl Default for TrackerRules {
    fn default() -> Self {
        Self {
            heads: 4,
            min_swap_s: None,
            max_silence_s: 10.0,
            plan: Vec::new(),
        }
    }
}

/// A stretch of time nobody saw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MissingWindow {
    /// `None` when recording began after the print did.
    pub from_s: Option<f64>,
    pub to_s: f64,
    pub lost_updates: u32,
}

/// Facts every consistent history agrees on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownHistory {
    pub swaps: u32,
    pub head: Option<u8>,
    pub layer: Option<u32>,
    pub state: PrintState,
    /// A pause and resume could still sit inside a missing window.
    pub pause_may_be_hidden: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HistoryVerdict {
    Unambiguous(KnownHistory),
    Ambiguous {
        min_possible_swaps: u32,
        /// `None` means there is no known limit.
        max_possible_swaps: Option<u32>,
        missing_windows: Vec<MissingWindow>,
        /// The print may have ended, or been restarted, without anyone seeing it.
        could_have_stopped_early: bool,
        /// The readings do not fit the sliced file.
        contradicts_plan: bool,
    },
    NoData,
}

/// Fewest and most swaps; `None` for no upper limit.
type Range = (u32, Option<u32>);

fn widen(slot: &mut Option<Range>, add: Range) {
    *slot = Some(match *slot {
        None => add,
        Some((lo, hi)) => (lo.min(add.0), hi.zip(add.1).map(|(a, b)| a.max(b))),
    });
}

fn plus(a: Range, b: Range) -> Range {
    (
        a.0.saturating_add(b.0),
        a.1.zip(b.1).map(|(a, b)| a.saturating_add(b)),
    )
}

/// Swaps possible while going from one head to another with at most `limit`.
fn walk(heads: u8, from: u8, to: u8, limit: Option<u32>) -> Option<Range> {
    let same = from == to;
    let fewest = u32::from(!same);
    if heads < 2 {
        return same.then_some((0, Some(0)));
    }
    let Some(limit) = limit else {
        return Some((fewest, None));
    };
    if limit < fewest {
        return None;
    }
    let most = if heads == 2 {
        // Two heads alternate, so only every other count ends in the right place.
        limit - (limit + fewest) % 2
    } else if same && limit == 1 {
        0
    } else {
        limit
    };
    Some((fewest, Some(most)))
}

pub struct BlackBox {
    rules: TrackerRules,
    /// Planned stretches with repeats merged, and swaps made before each.
    stretches: Vec<(PlannedStretch, u32)>,
    /// Every head the printer could be on, without using the plan.
    by_head: BTreeMap<u8, Range>,
    /// Every place in the plan the printer could be.
    by_plan: BTreeMap<usize, Range>,
    contradicts_plan: bool,
    started: bool,
    last: Option<Observation>,
    layer: Option<u32>,
    missing: Vec<MissingWindow>,
    may_have_ended: bool,
}

fn is_active_print(state: PrintState) -> bool {
    matches!(state, PrintState::Printing | PrintState::Paused)
}

impl BlackBox {
    pub fn new(rules: TrackerRules) -> Self {
        let mut stretches: Vec<(PlannedStretch, u32)> = Vec::new();
        for &stretch in &rules.plan {
            match stretches.last() {
                Some((last, _)) if *last == stretch => {}
                Some((last, swaps)) => {
                    let swaps = swaps + u32::from(last.head != stretch.head);
                    stretches.push((stretch, swaps));
                }
                None => stretches.push((stretch, 0)),
            }
        }
        Self {
            rules,
            stretches,
            by_head: BTreeMap::new(),
            by_plan: BTreeMap::new(),
            contradicts_plan: false,
            started: false,
            last: None,
            layer: None,
            missing: Vec::new(),
            may_have_ended: false,
        }
    }

    pub fn observe(&mut self, now: Observation) {
        if !self.started {
            if !is_active_print(now.print_state) {
                if let Some(before) = self.last {
                    let elapsed = now.t_s - before.t_s;
                    let sane = elapsed.is_finite() && elapsed >= 0.0;
                    let hole = now.seq_gap > 0 || !sane || elapsed > self.rules.max_silence_s;
                    let missed_run = before.print_state == PrintState::Standby
                        && now.print_state != PrintState::Standby;
                    if hole || missed_run {
                        self.missing.push(MissingWindow {
                            from_s: Some(before.t_s),
                            to_s: now.t_s,
                            lost_updates: now.seq_gap,
                        });
                        self.may_have_ended = true;
                        let limit = if self.rules.heads < 2 {
                            Some(0)
                        } else if !sane {
                            None
                        } else {
                            self.rules
                                .min_swap_s
                                .filter(|gap| *gap > 0.0)
                                .map(|gap| (elapsed / gap).floor().min(1e9) as u32 + 1)
                        };
                        let mut next = BTreeMap::new();
                        for head in self.heads_seen(&now) {
                            let mut range = None;
                            for (&from, &so_far) in &self.by_head {
                                if let Some(steps) = walk(self.rules.heads, from, head, limit) {
                                    widen(&mut range, plus(so_far, steps));
                                }
                            }
                            next.insert(head, range.unwrap_or((0, limit)));
                        }
                        self.by_head = next;
                    }
                } else {
                    let clean_standby = now.seq_gap == 0 && now.print_state == PrintState::Standby;
                    if !clean_standby {
                        self.missing.push(MissingWindow {
                            from_s: None,
                            to_s: now.t_s,
                            lost_updates: now.seq_gap,
                        });
                    }
                    let earlier = if clean_standby {
                        (0, Some(0))
                    } else {
                        (0, None)
                    };
                    for head in self.heads_seen(&now) {
                        self.by_head.insert(head, earlier);
                    }
                }
                self.last = Some(now);
                return;
            }
            self.begin_active(now);
            self.layer = now.layer;
            self.last = Some(now);
            return;
        }
        if let Some(before) = self.last {
            self.step(before, now);
        }
        self.layer = now.layer.or(self.layer);
        self.last = Some(now);
    }

    fn heads_seen(&self, now: &Observation) -> Vec<u8> {
        match now.active_head {
            Some(head) => vec![head],
            None => (0..self.rules.heads.max(1)).collect(),
        }
    }

    fn places_seen(&self, now: &Observation) -> Vec<usize> {
        (0..self.stretches.len())
            .filter(|&at| {
                let stretch = self.stretches[at].0;
                now.layer.is_none_or(|layer| layer == stretch.layer)
                    && now.active_head.is_none_or(|head| head == stretch.head)
            })
            .collect()
    }

    fn begin_active(&mut self, now: Observation) {
        self.started = true;
        self.by_head.clear();
        self.by_plan.clear();
        self.missing.clear();
        self.contradicts_plan = false;
        self.may_have_ended = false;

        // Only a pre-print idle reading (`Standby`, `Complete`, `Cancelled` or `Error`) followed
        // without a gap by `Printing` proves the whole print was watched from its start. Klipper
        // stays in `Complete` or `Cancelled` between back-to-back jobs without revisiting `Standby`.
        let earlier = if let Some(before) = self.last {
            let elapsed = now.t_s - before.t_s;
            let sane = elapsed.is_finite() && elapsed >= 0.0;
            let hole = now.seq_gap > 0 || !sane || elapsed > self.rules.max_silence_s;
            if !hole && now.print_state == PrintState::Printing {
                (0, Some(0))
            } else {
                self.missing.push(MissingWindow {
                    from_s: Some(before.t_s),
                    to_s: now.t_s,
                    lost_updates: now.seq_gap,
                });
                let limit = if self.rules.heads < 2 {
                    Some(0)
                } else if !sane {
                    None
                } else {
                    self.rules
                        .min_swap_s
                        .filter(|gap| *gap > 0.0)
                        .map(|gap| (elapsed / gap).floor().min(1e9) as u32 + 1)
                };
                (0, limit)
            }
        } else {
            self.missing.push(MissingWindow {
                from_s: None,
                to_s: now.t_s,
                lost_updates: now.seq_gap,
            });
            (0, None)
        };
        for head in self.heads_seen(&now) {
            self.by_head.insert(head, earlier);
        }
        for at in self.places_seen(&now) {
            let swaps = self.stretches[at].1;
            self.by_plan.insert(at, (swaps, Some(swaps)));
        }
        self.contradicts_plan |= !self.stretches.is_empty() && self.by_plan.is_empty();
    }

    fn step(&mut self, before: Observation, now: Observation) {
        let elapsed = now.t_s - before.t_s;
        // Time running backwards is a fault, so nothing about the span is known.
        let sane = elapsed.is_finite() && elapsed >= 0.0;
        let hole = now.seq_gap > 0 || !sane || elapsed > self.rules.max_silence_s;
        let limit = if !sane {
            None
        } else {
            self.rules
                .min_swap_s
                .filter(|gap| *gap > 0.0)
                .map(|gap| (elapsed / gap).floor().min(1e9) as u32 + 1)
        };
        if hole {
            self.missing.push(MissingWindow {
                from_s: Some(before.t_s),
                to_s: now.t_s,
                lost_updates: now.seq_gap,
            });
        }
        let went_back = matches!((self.layer, now.layer), (Some(a), Some(b)) if b < a);
        let new_job = went_back
            || (matches!(
                before.print_state,
                PrintState::Complete | PrintState::Cancelled | PrintState::Error
            ) && matches!(now.print_state, PrintState::Printing | PrintState::Paused));
        // Back to standby without ever seeing how the print ended.
        let vanished = now.print_state == PrintState::Standby
            && matches!(
                before.print_state,
                PrintState::Printing | PrintState::Paused
            );
        self.may_have_ended |= new_job || vanished;

        let blind_head = hole || now.active_head.is_none() || before.active_head.is_none();
        let mut next = BTreeMap::new();
        for head in self.heads_seen(&now) {
            let mut range = None;
            for (&from, &so_far) in &self.by_head {
                let steps = if blind_head {
                    walk(self.rules.heads, from, head, limit)
                } else {
                    // Seen on both sides with nothing lost in between.
                    let swaps = u32::from(from != head);
                    Some((swaps, Some(swaps)))
                };
                if let Some(steps) = steps {
                    widen(&mut range, plus(so_far, steps));
                }
            }
            if let Some(range) = range {
                next.insert(head, range);
            }
        }
        self.by_head = next;

        if !self.stretches.is_empty() && !self.contradicts_plan {
            let mut next: BTreeMap<usize, Range> = BTreeMap::new();
            for to in self.places_seen(&now) {
                let mut range = None;
                for (&from, &so_far) in self.by_plan.range(..=to) {
                    let swaps = self.stretches[to].1 - self.stretches[from].1;
                    if hole || swaps <= 1 {
                        widen(&mut range, plus(so_far, (swaps, Some(swaps))));
                    }
                }
                if let Some(range) = range {
                    next.insert(to, range);
                }
            }
            self.contradicts_plan = next.is_empty() || new_job;
            self.by_plan = next;
        }
    }

    /// The verdict as of `now_s`. Silence since the last reading counts too.
    pub fn verdict(&self, now_s: f64) -> HistoryVerdict {
        let Some(last) = self.last else {
            return HistoryVerdict::NoData;
        };
        let over = matches!(
            last.print_state,
            PrintState::Complete | PrintState::Cancelled | PrintState::Error
        );
        let silence = now_s - last.t_s;
        let mut missing = self.missing.clone();
        let mut could_have_stopped_early = self.may_have_ended;
        let use_plan = !self.stretches.is_empty() && !self.contradicts_plan;
        let mut total = None;
        if use_plan {
            for &range in self.by_plan.values() {
                widen(&mut total, range);
            }
        } else {
            for &range in self.by_head.values() {
                widen(&mut total, range);
            }
        }
        let (min, mut max) = total.unwrap_or((0, None));
        let trailing = !over && !(0.0..=self.rules.max_silence_s).contains(&silence);
        if trailing {
            missing.push(MissingWindow {
                from_s: Some(last.t_s),
                to_s: now_s,
                lost_updates: 0,
            });
            could_have_stopped_early |=
                matches!(last.print_state, PrintState::Printing | PrintState::Paused);
            let still_to_come = if use_plan {
                let end = self.stretches.last().map_or(0, |s| s.1);
                self.by_plan
                    .keys()
                    .map(|&at| end - self.stretches[at].1)
                    .max()
            } else {
                self.rules
                    .min_swap_s
                    .filter(|gap| *gap > 0.0 && silence.is_finite() && silence >= 0.0)
                    .map(|gap| (silence / gap).floor().min(1e9) as u32 + 1)
            };
            max = max.zip(still_to_come).map(|(a, b)| a.saturating_add(b));
        }
        let agreed = self.started
            && max == Some(min)
            && !trailing
            && !could_have_stopped_early
            && !self.contradicts_plan
            && last.active_head.is_some()
            && last.layer.is_some();
        if agreed {
            return HistoryVerdict::Unambiguous(KnownHistory {
                swaps: min,
                head: last.active_head,
                layer: last.layer,
                state: last.print_state,
                pause_may_be_hidden: !missing.is_empty(),
            });
        }
        HistoryVerdict::Ambiguous {
            min_possible_swaps: min,
            max_possible_swaps: max,
            missing_windows: missing,
            could_have_stopped_early,
            contradicts_plan: self.contradicts_plan,
        }
    }
}

/// Judge a whole recording at once.
pub fn judge_history(
    rules: &TrackerRules,
    observations: &[Observation],
    now_s: f64,
) -> HistoryVerdict {
    let mut tracker = BlackBox::new(rules.clone());
    for &observation in observations {
        tracker.observe(observation);
    }
    tracker.verdict(now_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(t_s: f64, layer: u32, head: u8, seq_gap: u32) -> Observation {
        Observation {
            t_s,
            layer: Some(layer),
            active_head: Some(head),
            print_state: PrintState::Printing,
            seq_gap,
        }
    }

    /// Head 1 is in the carriage and the print has not started.
    fn idle(t_s: f64) -> Observation {
        Observation {
            t_s,
            layer: None,
            active_head: Some(0),
            print_state: PrintState::Standby,
            seq_gap: 0,
        }
    }

    /// Head changes on layer 1 before the first reading are nobody's to deny.
    #[test]
    fn joining_on_the_first_layer_is_not_the_start() {
        let rules = TrackerRules::default();
        let joined = [seen(100.0, 1, 1, 0), seen(105.0, 1, 1, 0)];
        match judge_history(&rules, &joined, 106.0) {
            HistoryVerdict::Ambiguous {
                min_possible_swaps: 0,
                max_possible_swaps: None,
                missing_windows,
                could_have_stopped_early: false,
                contradicts_plan: false,
            } => assert_eq!(
                missing_windows,
                [MissingWindow {
                    from_s: None,
                    to_s: 100.0,
                    lost_updates: 0,
                }]
            ),
            other => panic!("{other:?}"),
        }
        // Layer 0 and a paused print are no better.
        let mut paused = seen(100.0, 0, 1, 0);
        paused.print_state = PrintState::Paused;
        assert!(matches!(
            judge_history(&rules, &[paused], 101.0),
            HistoryVerdict::Ambiguous { .. }
        ));
        // The same print watched from idle is known.
        let watched = [idle(0.0), seen(5.0, 1, 0, 0), seen(10.0, 1, 0, 0)];
        assert_eq!(
            judge_history(&rules, &watched, 11.0),
            HistoryVerdict::Unambiguous(KnownHistory {
                swaps: 0,
                head: Some(0),
                layer: Some(1),
                state: PrintState::Printing,
                pause_may_be_hidden: false,
            })
        );
    }

    #[test]
    fn a_full_recording_is_unambiguous() {
        let log = [
            idle(-5.0),
            seen(0.0, 1, 0, 0),
            seen(5.0, 1, 1, 0),
            seen(10.0, 2, 1, 0),
        ];
        let verdict = judge_history(&TrackerRules::default(), &log, 12.0);
        assert!(matches!(
            verdict,
            HistoryVerdict::Unambiguous(KnownHistory {
                swaps: 1,
                head: Some(1),
                pause_may_be_hidden: false,
                ..
            })
        ));
    }

    #[test]
    fn the_same_head_on_both_sides_of_a_hole_proves_nothing() {
        let log = [idle(-5.0), seen(0.0, 1, 0, 0), seen(60.0, 3, 0, 12)];
        let mut rules = TrackerRules::default();
        match judge_history(&rules, &log, 61.0) {
            HistoryVerdict::Ambiguous {
                min_possible_swaps: 0,
                max_possible_swaps: None,
                missing_windows,
                ..
            } => {
                assert_eq!(missing_windows.len(), 1);
            }
            other => panic!("{other:?}"),
        }
        rules.min_swap_s = Some(9.0);
        assert!(matches!(
            judge_history(&rules, &log, 61.0),
            HistoryVerdict::Ambiguous {
                min_possible_swaps: 0,
                max_possible_swaps: Some(7),
                ..
            }
        ));
        // Two heads alternate: seven swaps would end on the other head.
        rules.heads = 2;
        assert!(matches!(
            judge_history(&rules, &log, 61.0),
            HistoryVerdict::Ambiguous {
                max_possible_swaps: Some(6),
                ..
            }
        ));
    }

    #[test]
    fn the_sliced_order_can_settle_a_hole() {
        let stretch = |layer, head| PlannedStretch { layer, head };
        let rules = TrackerRules {
            plan: vec![
                stretch(1, 0),
                stretch(1, 1),
                stretch(2, 1),
                stretch(2, 0),
                stretch(3, 0),
            ],
            ..TrackerRules::default()
        };
        let log = [seen(0.0, 1, 0, 0), seen(60.0, 3, 0, 12)];
        assert!(matches!(
            judge_history(&rules, &log, 61.0),
            HistoryVerdict::Unambiguous(KnownHistory {
                swaps: 2,
                pause_may_be_hidden: true,
                ..
            })
        ));
        // A head the file never uses there means the file is not the whole story.
        let odd = [seen(0.0, 1, 0, 0), seen(60.0, 3, 2, 12)];
        assert!(matches!(
            judge_history(&rules, &odd, 61.0),
            HistoryVerdict::Ambiguous {
                contradicts_plan: true,
                ..
            }
        ));
    }

    #[test]
    fn silence_and_vanished_prints_may_have_stopped_early() {
        let log = [seen(0.0, 1, 0, 0), seen(5.0, 2, 0, 0)];
        assert!(matches!(
            judge_history(&TrackerRules::default(), &log, 500.0),
            HistoryVerdict::Ambiguous {
                could_have_stopped_early: true,
                ..
            }
        ));
        let mut idle = seen(400.0, 2, 0, 80);
        idle.print_state = PrintState::Standby;
        assert!(matches!(
            judge_history(&TrackerRules::default(), &[log[0], log[1], idle], 401.0),
            HistoryVerdict::Ambiguous {
                could_have_stopped_early: true,
                ..
            }
        ));
        let restarted = seen(400.0, 1, 0, 80);
        assert!(matches!(
            judge_history(
                &TrackerRules::default(),
                &[log[0], log[1], restarted],
                401.0
            ),
            HistoryVerdict::Ambiguous {
                could_have_stopped_early: true,
                ..
            }
        ));
    }

    #[test]
    fn joining_late_leaves_the_beginning_unknown() {
        let verdict = judge_history(&TrackerRules::default(), &[seen(100.0, 40, 2, 0)], 101.0);
        assert!(matches!(
            verdict,
            HistoryVerdict::Ambiguous {
                max_possible_swaps: None,
                ..
            }
        ));
        assert_eq!(
            judge_history(&TrackerRules::default(), &[], 0.0),
            HistoryVerdict::NoData
        );
    }

    #[test]
    fn a_missing_head_reading_is_not_filled_in() {
        let mut blank = seen(5.0, 1, 0, 0);
        blank.active_head = None;
        let log = [idle(-5.0), seen(0.0, 1, 0, 0), blank, seen(10.0, 1, 0, 0)];
        assert!(matches!(
            judge_history(&TrackerRules::default(), &log, 11.0),
            HistoryVerdict::Ambiguous {
                min_possible_swaps: 0,
                ..
            }
        ));
    }

    #[test]
    fn back_to_back_klipper_prints_and_parked_standby_heads_are_handled_cleanly() {
        let rules = TrackerRules::default();
        for prior_state in [
            PrintState::Complete,
            PrintState::Cancelled,
            PrintState::Error,
        ] {
            let prev = Observation {
                t_s: -3.0,
                layer: Some(50),
                active_head: Some(3),
                print_state: prior_state,
                seq_gap: 0,
            };
            let log = [prev, seen(0.0, 1, 0, 0), seen(5.0, 2, 0, 0)];
            assert_eq!(
                judge_history(&rules, &log, 6.0),
                HistoryVerdict::Unambiguous(KnownHistory {
                    swaps: 0,
                    head: Some(0),
                    layer: Some(2),
                    state: PrintState::Printing,
                    pause_may_be_hidden: false,
                }),
                "{prior_state:?}"
            );
        }

        // Pre-print Standby holding Head 3 must not contradict a Head-1-only plan or count a print swap.
        let plan_rules = TrackerRules {
            plan: vec![
                PlannedStretch { layer: 1, head: 0 },
                PlannedStretch { layer: 2, head: 0 },
            ],
            ..TrackerRules::default()
        };
        let standby_h3 = Observation {
            t_s: -2.0,
            layer: None,
            active_head: Some(2),
            print_state: PrintState::Standby,
            seq_gap: 0,
        };
        assert_eq!(
            judge_history(
                &plan_rules,
                &[standby_h3, seen(0.0, 1, 0, 0), seen(4.0, 2, 0, 0)],
                5.0
            ),
            HistoryVerdict::Unambiguous(KnownHistory {
                swaps: 0,
                head: Some(0),
                layer: Some(2),
                state: PrintState::Printing,
                pause_may_be_hidden: false,
            })
        );

        // Connecting only after a job already finished leaves the finished job's swaps unknown.
        let lone_complete = Observation {
            t_s: 100.0,
            layer: Some(40),
            active_head: Some(2),
            print_state: PrintState::Complete,
            seq_gap: 0,
        };
        assert!(matches!(
            judge_history(&rules, &[lone_complete], 101.0),
            HistoryVerdict::Ambiguous {
                max_possible_swaps: None,
                ..
            }
        ));

        // Two active jobs inside one recording flag a job boundary even on a 1-layer print.
        let done_one = Observation {
            t_s: 4.0,
            layer: Some(1),
            active_head: Some(0),
            print_state: PrintState::Complete,
            seq_gap: 0,
        };
        assert!(matches!(
            judge_history(
                &rules,
                &[idle(0.0), seen(2.0, 1, 0, 0), done_one, seen(6.0, 1, 0, 0)],
                7.0
            ),
            HistoryVerdict::Ambiguous {
                could_have_stopped_early: true,
                ..
            }
        ));

        // An entire short print running inside a connection hole between Standby and Complete
        // must never report false certainty (`Unambiguous { swaps: 0 }`).
        let finished_in_hole = Observation {
            t_s: 120.0,
            layer: Some(10),
            active_head: Some(0),
            print_state: PrintState::Complete,
            seq_gap: 50,
        };
        assert!(matches!(
            judge_history(&rules, &[idle(0.0), finished_in_hole], 121.0),
            HistoryVerdict::Ambiguous {
                min_possible_swaps: 0,
                max_possible_swaps: None,
                could_have_stopped_early: true,
                ..
            }
        ));
    }
}
