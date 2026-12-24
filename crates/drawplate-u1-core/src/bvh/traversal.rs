#![forbid(unsafe_code)]
use super::MeshBvh;

pub(crate) struct Stack<T, const N: usize> {
    local: [T; N],
    len: usize,
    overflow: Vec<T>,
}

impl<T: Copy + Default, const N: usize> Default for Stack<T, N> {
    fn default() -> Self {
        Self {
            local: [T::default(); N],
            len: 0,
            overflow: Vec::new(),
        }
    }
}

impl<T: Copy, const N: usize> Stack<T, N> {
    pub fn push(&mut self, value: T) {
        if self.len == N {
            self.overflow.push(value);
        } else {
            self.local[self.len] = value;
            self.len += 1;
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        if let Some(value) = self.overflow.pop() {
            return Some(value);
        }
        self.len = self.len.checked_sub(1)?;
        Some(self.local[self.len])
    }
}

type Bounds = ([f64; 3], [f64; 3]);

impl MeshBvh {
    #[inline]
    pub(crate) fn triangle(&self, i: usize) -> [[f64; 3]; 3] {
        self.tris[i].map(|v| self.verts[v as usize])
    }

    /// Depth-first product tree. The same conservative predicate prunes nodes
    /// and individual triangle pairs. Returning true from visit ends the query.
    pub(crate) fn visit_pairs<S>(
        &self,
        b: &Self,
        state: &mut S,
        keep: impl Fn(&S, Bounds, Bounds) -> bool,
        mut visit: impl FnMut(&mut S, usize, usize) -> bool,
    ) -> bool {
        if self.is_empty() || b.is_empty() {
            return false;
        }
        let mut stack = Stack::<(usize, usize), 128>::default();
        stack.push((0, 0));
        while let Some((i, j)) = stack.pop() {
            let (u, v) = (&self.nodes[i], &b.nodes[j]);
            if !keep(state, (u.min, u.max), (v.min, v.max)) {
                continue;
            }
            match (u.count, v.count) {
                (0, 0) => {
                    stack.push((u.left, v.left));
                    stack.push((u.left, v.right));
                    stack.push((u.right, v.left));
                    stack.push((u.right, v.right));
                }
                (0, _) => {
                    stack.push((u.left, j));
                    stack.push((u.right, j));
                }
                (_, 0) => {
                    stack.push((i, v.left));
                    stack.push((i, v.right));
                }
                _ => {
                    for &a_id in &self.tri_indices[u.start..u.start + u.count] {
                        for &b_id in &b.tri_indices[v.start..v.start + v.count] {
                            if keep(state, self.tri_aabbs[a_id], b.tri_aabbs[b_id])
                                && visit(state, a_id, b_id)
                            {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        false
    }
}

#[test]
fn overflow_remains_lifo() {
    let mut stack = Stack::<usize, 2>::default();
    for i in 0..300 {
        stack.push(i);
    }
    for i in (0..300).rev() {
        assert_eq!(stack.pop(), Some(i));
    }
    assert_eq!(stack.pop(), None);
}
