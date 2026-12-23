//! A flat picture seen in perspective: where each place in it lies in another, and the other way.

/// From a picture (0..1 across and down) to where it lies, by its corners there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane([[f64; 3]; 3]);

impl Plane {
    /// By where the top-left, top-right, bottom-right and bottom-left corners lie (Heckbert's
    /// square-to-quad projection).
    pub fn new(corners: [[f32; 2]; 4]) -> Self {
        let [p0, p1, p2, p3] = corners.map(|c| c.map(|v| v as f64));
        let (dx1, dx2, dx3) = (p1[0] - p2[0], p3[0] - p2[0], p0[0] - p1[0] + p2[0] - p3[0]);
        let (dy1, dy2, dy3) = (p1[1] - p2[1], p3[1] - p2[1], p0[1] - p1[1] + p2[1] - p3[1]);
        let det = dx1 * dy2 - dx2 * dy1;
        let (g, h) = if det.abs() < 1e-12 { (0.0, 0.0) } else { ((dx3 * dy2 - dx2 * dy3) / det, (dx1 * dy3 - dx3 * dy1) / det) };
        Self([[p1[0] - p0[0] + g * p1[0], p3[0] - p0[0] + h * p3[0], p0[0]], [p1[1] - p0[1] + g * p1[1], p3[1] - p0[1] + h * p3[1], p0[1]], [g, h, 1.0]])
    }

    /// This picture laid in one that itself lies as `outer` does.
    pub fn within(&self, outer: &Plane) -> Self {
        Self(std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| outer.0[r][k] * self.0[k][c]).sum())))
    }

    /// Where a place in the picture lies; none for one behind who looks at it.
    pub fn lies(&self, at: [f32; 2]) -> Option<[f32; 2]> {
        let [x, y, w] = apply(&self.0, at);
        (w > 1e-9).then(|| [(x / w) as f32, (y / w) as f32])
    }

    /// The place in the picture, or past its edges, that lies at `p`; none where it is seen from its
    /// edge, or past its horizon.
    pub fn at(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let m = &self.0;
        let cofactor = |r: usize, c: usize| {
            let (r0, r1) = ((r + 1) % 3, (r + 2) % 3);
            let (c0, c1) = ((c + 1) % 3, (c + 2) % 3);
            m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
        };
        let det = (0..3).map(|c| m[0][c] * cofactor(0, c)).sum::<f64>();
        if det.abs() < 1e-12 {
            return None;
        }
        // The inverse is the transposed cofactors over the determinant.
        let back = std::array::from_fn(|r| std::array::from_fn(|c| cofactor(c, r) / det));
        let [u, v, w] = apply(&back, p);
        (w > 1e-9).then(|| [(u / w) as f32, (v / w) as f32])
    }
}

fn apply(m: &[[f64; 3]; 3], at: [f32; 2]) -> [f64; 3] {
    let p = [at[0] as f64, at[1] as f64, 1.0];
    std::array::from_fn(|r| (0..3).map(|c| m[r][c] * p[c]).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_found_in_a_picture_in_perspective() {
        let flat = Plane::new([[10.0, 20.0], [110.0, 20.0], [110.0, 70.0], [10.0, 70.0]]);
        let at = flat.at([35.0, 45.0]).unwrap();
        assert!((at[0] - 0.25).abs() < 1e-5 && (at[1] - 0.5).abs() < 1e-5, "{at:?}");
        assert!(flat.at([5.0, 45.0]).unwrap()[0] < 0.0, "past its edge");
        // A picture turned away on its right, its far edge shorter: its nearer half takes up more of the screen.
        let turned = Plane::new([[0.0, 0.0], [100.0, 20.0], [100.0, 80.0], [0.0, 100.0]]);
        assert!(turned.at([50.0, 50.0]).unwrap()[0] < 0.5, "the near half looks bigger");
        for at in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.3, 0.8]] {
            let back = turned.at(turned.lies(at).unwrap()).unwrap();
            assert!((back[0] - at[0]).abs() < 1e-4 && (back[1] - at[1]).abs() < 1e-4, "{at:?}: {back:?}");
        }
        // Half as big in the middle of it.
        let within = Plane::new([[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]]).within(&turned);
        assert_eq!(within.lies([0.0, 0.0]).map(|p| p.map(|v| v.round())), turned.lies([0.25, 0.25]).map(|p| p.map(|v| v.round())));
    }
}
