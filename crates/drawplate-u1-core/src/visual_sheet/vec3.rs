#![forbid(unsafe_code)]

//! Lightweight 3D vector replacing `nalgebra::Vector3<f64>` in `visual_sheet`.

use std::iter::Sum;
use std::ops::{Add, AddAssign, Div, Index, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct V {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl V {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    pub const fn zeros() -> Self {
        Self::new(0.0, 0.0, 0.0)
    }
    pub const fn repeat(v: f64) -> Self {
        Self::new(v, v, v)
    }
    pub const fn x() -> Self {
        Self::new(1.0, 0.0, 0.0)
    }
    pub const fn y() -> Self {
        Self::new(0.0, 1.0, 0.0)
    }
    pub const fn z() -> Self {
        Self::new(0.0, 0.0, 1.0)
    }
    pub fn dot(&self, o: &Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(&self, o: &Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn norm(&self) -> f64 {
        self.dot(self).sqrt()
    }
    pub fn normalize(&self) -> Self {
        let n = self.norm();
        if n > 0.0 { *self / n } else { Self::zeros() }
    }
    pub fn try_normalize(&self, eps: f64) -> Option<Self> {
        let n = self.norm();
        (n > eps).then(|| *self / n)
    }
    pub fn inf(&self, o: &Self) -> Self {
        Self::new(self.x.min(o.x), self.y.min(o.y), self.z.min(o.z))
    }
    pub fn sup(&self, o: &Self) -> Self {
        Self::new(self.x.max(o.x), self.y.max(o.y), self.z.max(o.z))
    }
    pub fn max(&self) -> f64 {
        self.x.max(self.y).max(self.z)
    }
    pub fn min(&self) -> f64 {
        self.x.min(self.y).min(self.z)
    }
    pub fn add_scalar(&self, s: f64) -> Self {
        Self::new(self.x + s, self.y + s, self.z + s)
    }
    pub fn component_mul(&self, o: &Self) -> Self {
        Self::new(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}

impl From<[f64; 3]> for V {
    fn from([x, y, z]: [f64; 3]) -> Self {
        Self { x, y, z }
    }
}

impl From<V> for [f64; 3] {
    fn from(v: V) -> Self {
        [v.x, v.y, v.z]
    }
}

impl Index<usize> for V {
    type Output = f64;
    fn index(&self, i: usize) -> &f64 {
        match i {
            0 => &self.x,
            1 => &self.y,
            _ => &self.z,
        }
    }
}

impl Add for V {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl AddAssign for V {
    fn add_assign(&mut self, o: Self) {
        self.x += o.x;
        self.y += o.y;
        self.z += o.z;
    }
}

impl Sub for V {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl Neg for V {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y, -self.z)
    }
}

impl Mul<f64> for V {
    type Output = Self;
    fn mul(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}

impl Div<f64> for V {
    type Output = Self;
    fn div(self, s: f64) -> Self {
        Self::new(self.x / s, self.y / s, self.z / s)
    }
}

impl Sum for V {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::zeros(), |a, b| a + b)
    }
}
