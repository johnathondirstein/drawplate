//! How hot each nozzle is guaranteed to be when a file does not wait for it.
//!
//! The U1 firmware waits for heat on `M109` and on a head's first prime. It does not wait on a
//! later `T` command. Orca 2.4.1 profiles rely on that: they start heating the parked head about
//! 30 s early and send no `M109`. Such a swap is only safe if enough time has really passed, so
//! this module measures it. It never assumes the slicer's own time comments are right.
//!
//! - Time is a lower bound. Every speed here is at least as high as the printer can reach.
//! - Heating is slower than every heat-up in two public U1 logs (17 of them, from 29 to 195 C).
//! - A head earns credit only after a wait has already proven that its heater works.

/// Measured heat-ups came within 15 C of target after 6 to 24 s. This line is slower than all.
const HEAT_LAG_S: f64 = 6.0;
const HEAT_RATE_C_PER_S: f64 = 8.0;
/// Every measured nozzle went from 15 C to 5 C below target within 2 s.
const SETTLE_S: f64 = 4.0;
const AMBIENT_C: f64 = 20.0;
/// Shortest credible dock-to-dock swap. Snapmaker quotes 5 s, and our U1 measured 9 s or more.
const SWAP_S: f64 = 5.0;
/// The firmware heats at most two nozzles at once and queues the rest.
const MAX_HEATING: usize = 2;
/// Stock U1 motion limits, used until the file sets its own.
const STOCK_ACCEL: f64 = 20_000.0;
const STOCK_CORNER_MM_S: f64 = 8.0;

#[derive(Clone, Copy, Default)]
struct Heater {
    target_c: f64,
    /// Coldest the nozzle can be at `since_s`.
    floor_c: f64,
    since_s: f64,
    /// A wait has reached temperature on this head before.
    proven: bool,
}

impl Heater {
    /// Seconds after `since_s` until the nozzle is within 15 C of its target.
    fn near_s(&self) -> f64 {
        HEAT_LAG_S + (self.target_c - 15.0 - self.floor_c).max(0.0) / HEAT_RATE_C_PER_S
    }

    fn done_s(&self) -> f64 {
        if self.target_c <= self.floor_c {
            self.since_s
        } else {
            self.since_s + self.near_s() + SETTLE_S
        }
    }

    /// Coldest the nozzle can be at `now`.
    fn least_c(&self, now: f64) -> f64 {
        let passed = now - self.since_s;
        if self.target_c <= self.floor_c {
            self.target_c.max(AMBIENT_C)
        } else if passed >= self.near_s() + SETTLE_S {
            (self.target_c - 5.0).max(self.floor_c)
        } else {
            let ramp = self.floor_c + (passed - HEAT_LAG_S).max(0.0) * HEAT_RATE_C_PER_S;
            ramp.min((self.target_c - 15.0).max(self.floor_c))
        }
    }
}

/// What limits the speed where two moves meet.
#[derive(Clone, Copy)]
enum Corner {
    Stopped,
    Unlimited,
    From([f64; 3]),
}

/// The latest move. Its end speed depends on the move after it.
#[derive(Clone, Copy)]
struct Pending {
    mm: f64,
    cruise: f64,
    start: f64,
    accel: f64,
}

/// `square.sqrt().min(cap)`. Most moves reach their cap, and then the root is not needed: it is above
/// the cap by far more than its rounding.
#[inline(always)]
fn sqrt_up_to(cap: f64, square: f64) -> f64 {
    if cap * cap * (1.0 + 1e-12) < square {
        cap
    } else {
        square.sqrt().min(cap)
    }
}

impl Pending {
    fn reach(&self) -> f64 {
        sqrt_up_to(self.cruise, self.start * self.start + 2.0 * self.accel * self.mm)
    }

    /// Shortest time for this move if it may end at up to `end` mm/s. `reach` is `self.reach()`.
    fn seconds(&self, end: f64, reach: f64) -> f64 {
        let end = end.min(reach);
        let start = sqrt_up_to(self.start, end * end + 2.0 * self.accel * self.mm);
        let peak = sqrt_up_to(
            self.cruise,
            self.accel * self.mm + (start * start + end * end) / 2.0,
        );
        let ramps = (2.0 * peak * peak - start * start - end * end) / (2.0 * self.accel);
        (2.0 * peak - start - end) / self.accel + (self.mm - ramps).max(0.0) / peak
    }
}

/// A straight move the clock has not counted yet: its X, Y and Z, its filament and its speed.
type Waiting = ([f64; 3], f64, f64);
/// Moves counted at one go. A tight loop over them is over twice as fast as one at a time between
/// all the other checks, and gives the same sum.
const BATCH: usize = 256;

pub(in super::super) struct HeatClock {
    waiting: Vec<Waiting>,
    now_s: f64,
    accel: f64,
    corner: f64,
    pending: Option<Pending>,
    meet: Corner,
    heaters: [Heater; 4],
}

impl Default for HeatClock {
    fn default() -> Self {
        Self {
            waiting: Vec::with_capacity(BATCH),
            now_s: 0.0,
            accel: STOCK_ACCEL,
            corner: STOCK_CORNER_MM_S,
            pending: None,
            meet: Corner::Stopped,
            heaters: [Heater {
                floor_c: AMBIENT_C,
                ..Default::default()
            }; 4],
        }
    }
}

impl HeatClock {
    /// Everything that reads or changes the clock counts the waiting moves first.
    fn catch_up(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting);
        for (delta, e_mm, speed) in waiting.drain(..) {
            self.count_line(delta, e_mm, speed);
        }
        self.waiting = waiting;
    }

    fn settle(&mut self, end: f64) {
        if let Some(last) = self.pending.take() {
            self.now_s += last.seconds(end, last.reach());
        }
    }

    /// The toolhead comes to rest.
    pub(in super::super) fn stop(&mut self) {
        self.catch_up();
        self.rest();
    }

    fn rest(&mut self) {
        self.settle(0.0);
        self.meet = Corner::Stopped;
    }

    pub(in super::super) fn dwell(&mut self, seconds: f64) {
        self.catch_up();
        self.stand(seconds);
    }

    fn stand(&mut self, seconds: f64) {
        self.rest();
        self.now_s += seconds.max(0.0);
    }

    pub(in super::super) fn swap(&mut self) {
        self.dwell(SWAP_S);
    }

    pub(in super::super) fn limits(&mut self, accel: Option<f64>, corner: Option<f64>) {
        self.catch_up();
        if let Some(accel) = accel.filter(|a| *a > 0.0) {
            self.accel = accel;
        }
        if let Some(corner) = corner.filter(|c| *c >= 0.0) {
            self.corner = corner;
        }
    }

    #[inline(always)]
    pub(in super::super) fn line(&mut self, delta: [f64; 3], e_mm: f64, speed: f64) {
        self.waiting.push((delta, e_mm, speed));
        if self.waiting.len() == BATCH {
            self.catch_up();
        }
    }

    #[inline(always)]
    fn count_line(&mut self, delta: [f64; 3], e_mm: f64, speed: f64) {
        let mm = delta.iter().map(|d| d * d).sum::<f64>().sqrt();
        if !mm.is_finite() || !speed.is_finite() || speed <= 0.0 {
            return;
        }
        if mm <= 1e-6 {
            if e_mm.abs() > 1e-9 {
                self.stand(e_mm.abs() / speed);
            }
            return;
        }
        let dir = delta.map(|d| d / mm);
        let corner = match self.meet {
            Corner::Stopped => 0.0,
            Corner::Unlimited => f64::INFINITY,
            // Klipper's documented cornering rule: `corner` is the speed for a 90 degree turn.
            Corner::From(prev) => {
                let cos: f64 = dir.iter().zip(prev).map(|(a, b)| a * b).sum();
                let half = ((1.0 + cos).max(0.0) / 2.0).sqrt();
                if half >= 0.999_999 {
                    f64::INFINITY
                } else {
                    self.corner * ((std::f64::consts::SQRT_2 - 1.0) * half / (1.0 - half)).sqrt()
                }
            }
        };
        let mut start = corner.min(speed);
        if let Some(last) = self.pending {
            let reach = last.reach();
            start = start.min(reach);
            self.now_s += last.seconds(start, reach);
        }
        self.pending = Some(Pending {
            mm,
            cruise: speed,
            start,
            accel: self.accel,
        });
        self.meet = Corner::From(dir);
    }

    pub(in super::super) fn arc(&mut self, mm: f64, speed: f64) {
        if mm > 0.0 && mm.is_finite() && speed > 0.0 {
            self.catch_up();
            self.settle(f64::INFINITY);
            self.now_s += mm / speed;
            self.meet = Corner::Unlimited;
        }
    }

    pub(in super::super) fn set_target(&mut self, head: usize, target_c: f64, waited: bool) {
        self.catch_up();
        // Count the move in progress first. It cannot heat a nozzle that was not yet asked to.
        self.settle(f64::INFINITY);
        if let Corner::From(_) = self.meet {
            self.meet = Corner::Unlimited;
        }
        let now = self.now_s;
        let was = self.heaters[head];
        if waited {
            self.heaters[head] = Heater {
                target_c,
                floor_c: target_c.max(AMBIENT_C),
                since_s: now,
                proven: true,
            };
        } else if target_c != was.target_c {
            let floor_c = was.least_c(now).min(target_c.max(AMBIENT_C));
            // With two other nozzles still heating, this one waits for the second to finish.
            let mut busy: Vec<f64> = (0..4)
                .filter(|&h| h != head)
                .map(|h| self.heaters[h].done_s())
                .filter(|&done| done > now)
                .collect();
            busy.sort_by(|a, b| b.total_cmp(a));
            let since_s = busy.get(MAX_HEATING - 1).copied().unwrap_or(now);
            self.heaters[head] = Heater {
                target_c,
                floor_c,
                since_s,
                proven: was.proven,
            };
        }
    }

    /// A sensor wait reached `min_c`, which may still be below the target.
    pub(in super::super) fn reached(&mut self, head: usize, min_c: f64) {
        self.catch_up();
        self.settle(f64::INFINITY);
        let floor_c = self.heaters[head].least_c(self.now_s).max(min_c);
        self.heaters[head] = Heater {
            floor_c,
            since_s: self.now_s,
            proven: true,
            ..self.heaters[head]
        };
    }

    /// The real target is not known, so nothing before this counts.
    pub(in super::super) fn forget(&mut self, head: usize) {
        self.catch_up();
        self.heaters[head] = Heater {
            floor_c: AMBIENT_C,
            since_s: self.now_s,
            ..Default::default()
        };
    }

    /// Coldest a proven head can be now. `None` until a wait has proven its heater.
    pub(in super::super) fn least_c(&mut self, head: usize) -> Option<f64> {
        self.catch_up();
        let heater = &self.heaters[head];
        heater.proven.then(|| heater.least_c(self.now_s))
    }

    /// Seconds since this head's latest change of target.
    pub(in super::super) fn heating_for_s(&mut self, head: usize) -> f64 {
        self.catch_up();
        self.now_s - self.heaters[head].since_s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (start C, target C, seconds until within 15 C) from the klippy.log files attached to
    /// public U1 firmware issues. Each is rounded up to the next 2 s sample.
    const MEASURED: [(f64, f64, f64); 17] = [
        (29.0, 220.0, 22.0),
        (33.9, 220.0, 24.0),
        (36.3, 230.0, 24.0),
        (81.5, 250.0, 20.0),
        (114.7, 250.0, 16.0),
        (129.7, 220.0, 12.0),
        (130.5, 220.0, 12.0),
        (130.8, 220.0, 12.0),
        (139.8, 220.0, 12.0),
        (193.4, 230.0, 6.0),
        (193.5, 230.0, 6.0),
        (193.9, 230.0, 6.0),
        (194.0, 230.0, 6.0),
        (194.2, 230.0, 6.0),
        (194.5, 230.0, 8.0),
        (194.5, 230.0, 6.0),
        (194.8, 230.0, 6.0),
    ];

    #[test]
    fn heating_is_never_faster_than_a_real_u1() {
        for (floor_c, target_c, measured) in MEASURED {
            let heater = Heater {
                target_c,
                floor_c,
                since_s: 0.0,
                proven: true,
            };
            assert!(heater.near_s() > measured, "{floor_c} -> {target_c}");
            assert!(
                heater.least_c(measured) < target_c - 15.0,
                "{floor_c} -> {target_c}"
            );
            assert_eq!(heater.least_c(heater.near_s()), target_c - 15.0);
        }
    }

    #[test]
    fn leaving_a_root_out_never_changes_a_bit() {
        let mut seed = 9_u64;
        let mut pick = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as f64 / u32::MAX as f64
        };
        let check = |cap: f64, square: f64| {
            let plain = square.sqrt().min(cap);
            assert_eq!(sqrt_up_to(cap, square).to_bits(), plain.to_bits(), "{cap} {square}");
        };
        for _ in 0..200_000 {
            let (cap, square) = (pick() * 600.0, pick() * 400_000.0);
            check(cap, square);
            // Right at the cap, where only the last bits differ.
            for near in [cap * cap, (cap * cap).next_up(), (cap * cap).next_down()] {
                check(cap, near);
                check(cap, near * (1.0 + 1e-12));
            }
        }
        for odd in [0.0, f64::MIN_POSITIVE, f64::MAX, f64::INFINITY] {
            check(odd, 0.0);
            check(odd, 1.0);
            check(1.0, odd);
            check(odd, f64::INFINITY);
        }
    }

    #[test]
    fn time_is_a_lower_bound() {
        let mut c = HeatClock::default();
        c.limits(Some(1000.0), None);
        // 100 mm at 100 mm/s from rest to rest is 1 s of cruise plus 0.1 s of ramps.
        c.line([100.0, 0.0, 0.0], 1.0, 100.0);
        c.stop();
        assert!((c.now_s - 1.1).abs() < 1e-9);
        // Splitting that line must never make it look slower. Only the last piece sees the stop.
        let start = c.now_s;
        for _ in 0..100 {
            c.line([1.0, 0.0, 0.0], 0.01, 100.0);
        }
        c.stop();
        assert!(
            (1.0..1.1).contains(&(c.now_s - start)),
            "{}",
            c.now_s - start
        );
        // A reversal stops the head: 20 separate 1 mm moves can never reach 100 mm/s.
        let start = c.now_s;
        for i in 0..20 {
            c.line([if i % 2 == 0 { 1.0 } else { -1.0 }, 0.0, 0.0], 0.01, 100.0);
        }
        c.stop();
        assert!(
            (c.now_s - start - 20.0 * 2.0 * 0.001f64.sqrt()).abs() < 1e-6,
            "{}",
            c.now_s - start
        );
    }

    #[test]
    fn a_third_heater_waits_for_a_free_slot() {
        let mut c = HeatClock::default();
        for h in 0..4 {
            c.set_target(h, 220.0, true);
            c.set_target(h, 70.0, false);
        }
        for h in 0..3 {
            c.set_target(h, 220.0, false);
        }
        c.dwell(26.0);
        assert!(c.least_c(0).unwrap() >= 205.0 && c.least_c(1).unwrap() >= 205.0);
        assert_eq!(c.least_c(2), Some(70.0));
        c.dwell(30.0);
        assert!(c.least_c(2).unwrap() >= 205.0);
    }

    #[test]
    fn repeating_a_target_keeps_the_clock_and_a_new_one_never_adds_heat() {
        let mut c = HeatClock::default();
        c.set_target(1, 220.0, true);
        c.set_target(1, 70.0, false);
        c.set_target(1, 215.0, false);
        c.dwell(20.0);
        let before = c.least_c(1).unwrap();
        c.set_target(1, 215.0, false);
        assert_eq!(c.least_c(1), Some(before));
        // From 70 C, 215 -> 220 is not "almost hot" just because the numbers are close.
        c.set_target(1, 220.0, false);
        assert!(c.least_c(1).unwrap() <= before && before < 205.0);
        c.forget(1);
        assert_eq!(c.least_c(1), None);
    }
}
