//! Camera around a board in space: X and Y are the board's, Z points up from its top side,
//! zero in its middle. Millimetres.

pub type Vec3 = [f64; 3];

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a + b * k`
fn add(a: Vec3, b: Vec3, k: f64) -> Vec3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// Looks at `target` from `distance`. `elevation` is the angle over the board plane (90°:
/// straight from above, -90°: from below, beyond them it leans the other way), `yaw` turns around the board's Z axis (0:
/// Y points away from the viewer). Radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub yaw: f64,
    pub elevation: f64,
    pub distance: f64,
    /// The board turned over sideways by this much (a flip on its way).
    pub turn: f64,
}

impl OrbitCamera {
    /// Vertical field of view.
    pub const FOV: f64 = 0.45;
    const MIN_DISTANCE: f64 = 1.0;
    const MAX_DISTANCE: f64 = 20_000.0;

    pub fn new(yaw: f64, elevation: f64) -> OrbitCamera {
        OrbitCamera { target: [0.0; 3], yaw, elevation, distance: 100.0, turn: 0.0 }
    }

    /// Straight from above.
    pub fn top() -> OrbitCamera {
        OrbitCamera::new(0.0, std::f64::consts::FRAC_PI_2)
    }

    /// Straight from below, as the board looks turned over sideways.
    pub fn bottom() -> OrbitCamera {
        OrbitCamera::new(std::f64::consts::PI, -std::f64::consts::FRAC_PI_2)
    }

    /// From above at an angle.
    pub fn angled() -> OrbitCamera {
        OrbitCamera::new(0.42, 0.86)
    }

    /// The camera's right, up and back (towards the viewer) directions.
    pub fn axes(&self) -> [Vec3; 3] {
        let ((sy, cy), (se, ce), (st, ct)) = (self.yaw.sin_cos(), self.elevation.sin_cos(), self.turn.sin_cos());
        // Along the board: to the right, and away from the viewer (which `turn` turns
        // around); and its Z axis.
        let away = [-sy, cy, 0.0];
        let right = [cy * ct, sy * ct, -st];
        let z = [cy * st, sy * st, ct];
        let mix = |a: f64, b: f64| add(add([0.0; 3], away, a), z, b);
        [right, mix(se, ce), mix(-ce, se)]
    }

    pub fn eye(&self) -> Vec3 {
        add(self.target, self.axes()[2], self.distance)
    }

    /// Does it look at the top side?
    pub fn sees_top(&self) -> bool {
        self.eye()[2] >= 0.0
    }

    /// The other side, leaning as this one does: what `turn` = π shows.
    pub fn flipped(&self) -> OrbitCamera {
        use std::f64::consts::{PI, TAU};
        let yaw = (self.yaw + PI).rem_euclid(TAU);
        OrbitCamera { yaw, elevation: self.elevation - PI, turn: 0.0, ..*self }
    }

    /// Pixels per mm at distance 1.
    fn focal(viewport: [f64; 2]) -> f64 {
        viewport[1] * 0.5 / (Self::FOV * 0.5).tan()
    }

    /// Pixels per mm at depth `depth`.
    pub fn scale_at(depth: f64, viewport: [f64; 2]) -> f64 {
        Self::focal(viewport) / depth
    }

    /// The direction through a screen position (from the viewport's top left corner).
    pub fn ray(&self, screen: [f64; 2], viewport: [f64; 2]) -> Vec3 {
        let f = Self::focal(viewport);
        let [right, up, back] = self.axes();
        let d = add(add([0.0; 3], right, (screen[0] - viewport[0] * 0.5) / f), up, (viewport[1] * 0.5 - screen[1]) / f);
        add(d, back, -1.0)
    }

    /// Where the ray through `screen` meets the plane at height `z`.
    pub fn pick(&self, screen: [f64; 2], viewport: [f64; 2], z: f64) -> Option<[f64; 2]> {
        let (eye, d) = (self.eye(), self.ray(screen, viewport));
        let t = (z - eye[2]) / d[2];
        (t.is_finite() && t > 0.0).then(|| [eye[0] + d[0] * t, eye[1] + d[1] * t])
    }

    /// World → screen, and the depth in front of the camera.
    pub fn project(&self, p: Vec3, viewport: [f64; 2]) -> ([f64; 2], f64) {
        let [right, up, back] = self.axes();
        let q = add(p, self.eye(), -1.0);
        let depth = -dot(q, back);
        let f = Self::focal(viewport) / depth;
        ([viewport[0] * 0.5 + dot(q, right) * f, viewport[1] * 0.5 - dot(q, up) * f], depth)
    }

    /// Turn by a drag in points, over the edges too.
    pub fn orbit(&mut self, delta: [f64; 2]) {
        const SPEED: f64 = 0.008;
        self.yaw -= delta[0] * SPEED;
        self.elevation += delta[1] * SPEED;
    }

    /// Move along the board by a drag in points.
    pub fn pan(&mut self, delta: [f64; 2], viewport: [f64; 2]) {
        let k = self.distance / Self::focal(viewport);
        let [right, up, _] = self.axes();
        // Along the plane: up on the screen is foreshortened there.
        let flat = (up[0].hypot(up[1])).max(0.3);
        let len = up[0].hypot(up[1]).max(1e-9);
        let away = [up[0] / len, up[1] / len, 0.0];
        self.target = add(add(self.target, right, -delta[0] * k), away, delta[1] * k / flat);
        self.target[2] = 0.0;
    }

    /// Come closer by `factor`, keeping what `screen` shows at height `z` in place.
    pub fn zoom_at(&mut self, factor: f64, screen: [f64; 2], viewport: [f64; 2], z: f64) {
        let distance = (self.distance / factor).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        let k = distance / self.distance;
        // Far off (grazing views): towards the target instead.
        let far = self.distance * 3.0;
        let p = self.pick(screen, viewport, z).filter(|p| (p[0] - self.target[0]).hypot(p[1] - self.target[1]) < far);
        if let Some([x, y]) = p {
            let p = [x, y, z];
            self.target = add(p, add(self.target, p, -1.0), k);
        }
        self.distance = distance;
    }

    /// See a board of `half` size (mm, with its thickness) around `center` whole.
    pub fn fit(&mut self, center: [f64; 2], half: [f64; 3], viewport: [f64; 2]) {
        self.target = [center[0], center[1], 0.0];
        let [right, up, back] = self.axes();
        let f = Self::focal(viewport);
        let margin = 40f64.min(viewport[0] * 0.08).min(viewport[1] * 0.08);
        let room = [(viewport[0] * 0.5 - margin) / f, (viewport[1] * 0.5 - margin) / f];
        self.distance = 0.0;
        for i in 0..8 {
            let s = |bit: usize| if i >> bit & 1 == 1 { 1.0 } else { -1.0 };
            let p = [half[0] * s(0), half[1] * s(1), half[2] * s(2)];
            let need = (dot(p, right).abs() / room[0]).max(dot(p, up).abs() / room[1]);
            self.distance = self.distance.max(need + dot(p, back));
        }
        self.distance = self.distance.clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
    }

    /// Column-major clip matrix for positions relative to `origin`; `radius` is how far
    /// from it things reach.
    pub fn matrix(&self, origin: [f64; 2], radius: f64, viewport: [f64; 2]) -> [[f32; 4]; 4] {
        let [r, u, b] = self.axes();
        let eye = add(self.eye(), [origin[0], origin[1], 0.0], -1.0);
        let fy = 1.0 / (Self::FOV * 0.5).tan();
        let fx = fy * viewport[1] / viewport[0].max(1.0);
        let center_depth = dot(eye, b);
        let far = center_depth + radius * 1.1 + 1.0;
        let near = (center_depth - radius * 1.1 - 1.0).max(self.distance * 0.02).min(far * 0.5);
        let (za, zb) = (far / (far - near), near * far / (far - near));
        let (er, eu, eb) = (dot(eye, r), dot(eye, u), dot(eye, b));
        // Depth in front of the camera: eb - b·p.
        let col = |i: usize| [(fx * r[i]) as f32, (fy * u[i]) as f32, (-za * b[i]) as f32, (-b[i]) as f32];
        [col(0), col(1), col(2), [(-fx * er) as f32, (-fy * eu) as f32, (za * eb - zb) as f32, eb as f32]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: [f64; 2] = [800.0, 600.0];

    fn close(a: &[f64], b: &[f64]) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6), "{a:?} {b:?}");
    }

    #[test]
    fn from_above_x_is_right_and_y_up() {
        let mut c = OrbitCamera::top();
        c.fit([10.0, 20.0], [5.0, 5.0, 0.8], VP);
        let (mid, _) = c.project([10.0, 20.0, 0.0], VP);
        close(&mid, &[400.0, 300.0]);
        let (p, _) = c.project([12.0, 23.0, 0.0], VP);
        assert!(p[0] > 400.0 && p[1] < 300.0);
        // From below, turned over sideways: X mirrored, Y still up.
        let mut c = OrbitCamera::bottom();
        c.fit([10.0, 20.0], [5.0, 5.0, 0.8], VP);
        let (p, _) = c.project([12.0, 23.0, 0.0], VP);
        assert!(p[0] < 400.0 && p[1] < 300.0);
        assert!(!c.sees_top());
    }

    #[test]
    fn picking_reverses_projecting() {
        let mut c = OrbitCamera::angled();
        c.fit([10.0, 20.0], [50.0, 30.0, 0.8], VP);
        let (s, depth) = c.project([17.0, -3.0, 0.8], VP);
        assert!(depth > 0.0);
        close(&c.pick(s, VP, 0.8).unwrap(), &[17.0, -3.0]);
        // The matrix agrees.
        let m = c.matrix([10.0, 20.0], 60.0, VP);
        let p = [7.0, -23.0, 0.8, 1.0f32];
        let clip: Vec<f32> = (0..4).map(|row| (0..4).map(|k| m[k][row] * p[k]).sum()).collect();
        let x = (clip[0] / clip[3] * 0.5 + 0.5) as f64 * VP[0];
        let y = (0.5 - clip[1] / clip[3] * 0.5) as f64 * VP[1];
        assert!((x - s[0]).abs() < 0.01 && (y - s[1]).abs() < 0.01, "{x} {y} {s:?}");
        assert!((0.0..=1.0).contains(&(clip[2] / clip[3])));
    }

    #[test]
    fn zooming_keeps_the_point_and_fitting_shows_all() {
        for mut c in [OrbitCamera::angled(), OrbitCamera::bottom(), OrbitCamera::top()] {
            c.fit([0.0, 0.0], [50.0, 30.0, 0.8], VP);
            for (x, y) in [(-50.0, -30.0), (50.0, -30.0), (50.0, 30.0), (-50.0, 30.0)] {
                let ([sx, sy], _) = c.project([x, y, 0.8], VP);
                assert!((0.0..=VP[0]).contains(&sx) && (0.0..=VP[1]).contains(&sy), "{sx} {sy}");
            }
            let z = if c.sees_top() { 0.8 } else { -0.8 };
            let before = c.pick([500.0, 350.0], VP, z).unwrap();
            c.zoom_at(1.7, [500.0, 350.0], VP, z);
            close(&c.pick([500.0, 350.0], VP, z).unwrap(), &before);
        }
    }

    #[test]
    fn the_flipped_board_leans_the_same_way() {
        let c = OrbitCamera::angled();
        // Towards the viewer and up on the screen: the normal of the side seen.
        let lean = |c: &OrbitCamera, z: f64| c.axes().map(|a| a[2] * z);
        assert!(c.sees_top() && !c.flipped().sees_top());
        close(&lean(&c, 1.0), &lean(&c.flipped(), -1.0));
        for (a, b) in OrbitCamera::top().flipped().axes().iter().zip(OrbitCamera::bottom().axes()) {
            close(a, &b);
        }
    }

    #[test]
    fn a_half_turn_is_the_flipped_view() {
        let mut c = OrbitCamera::angled();
        let flipped = c.flipped();
        c.turn = std::f64::consts::PI;
        for (a, b) in c.axes().iter().zip(flipped.axes()) {
            close(a, &b);
        }
    }
}
