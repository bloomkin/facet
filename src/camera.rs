use glam::{Mat3, Mat4, Vec2, Vec3, camera::rh};
use std::{
    f32::consts::{PI, TAU},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

impl View {
    // The order also defines the Command-number shortcuts.
    pub const STANDARD: [(Self, &'static str); 6] = [
        (Self::Top, "Top"),
        (Self::Bottom, "Bottom"),
        (Self::Left, "Left"),
        (Self::Right, "Right"),
        (Self::Front, "Front"),
        (Self::Back, "Back"),
    ];

    pub fn direction(self) -> Vec3 {
        match self {
            Self::Front => -Vec3::Y,
            Self::Back => Vec3::Y,
            Self::Left => -Vec3::X,
            Self::Right => Vec3::X,
            Self::Top => Vec3::Z,
            Self::Bottom => -Vec3::Z,
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    axes: Mat3,
    // Counterclockwise model rotation about the viewing axis, in radians.
    roll: f32,
    pivot: Vec3,
    // XY is the pivot's projection on the target plane, in camera units.
    // Z is its signed distance from that plane. Orbit changes only the axes.
    offset: Vec3,
    scale: f32,
}

fn axes(direction: Vec3) -> Mat3 {
    let back = direction.normalize();
    let right = Vec3::Z.cross(back).try_normalize().unwrap_or(Vec3::X);
    Mat3::from_cols(right, back.cross(right), back)
}

// Keep the right axis horizontal. The sign of up.z distinguishes the two
// sides of a pole, so pitch can continue through a full revolution.
fn pitch(axes: Mat3) -> f32 {
    axes.z_axis.z.atan2(axes.y_axis.z)
}

fn turntable(right: Vec3, yaw: f32, elevation: f32) -> Mat3 {
    let right = (Mat3::from_rotation_z(yaw) * right).normalize();
    let (sin, cos) = elevation.sin_cos();
    let back = right.cross(Vec3::Z) * cos + Vec3::Z * sin;
    Mat3::from_cols(right, back.cross(right), back)
}

impl Pose {
    fn screen_axes(self) -> Mat3 {
        self.axes * Mat3::from_rotation_z(-self.roll)
    }

    fn interpolate(self, to: Self, t: f32) -> Self {
        let right = self.axes.x_axis;
        let target = to.axes.x_axis;
        let yaw = right.cross(target).z.atan2(right.dot(target));
        let elevation = pitch(self.axes);
        let mut tilt = pitch(to.axes) - elevation;
        if tilt.abs() > PI {
            tilt -= TAU.copysign(tilt);
        }
        let scale = self.scale * (to.scale / self.scale).powf(t);
        // Pan in screen space. A tiny face near the cursor should approach
        // the center as we zoom in, never travel offscreen first.
        let travel = if to.scale < self.scale {
            1.0 - (1.0 - t) * scale / self.scale
        } else {
            t * scale / to.scale
        };
        Self {
            axes: turntable(right, yaw * t, elevation + tilt * t),
            roll: self.roll + (to.roll - self.roll) * t,
            pivot: self.pivot.lerp(to.pivot, travel),
            offset: self.offset.lerp(to.offset, travel),
            scale,
        }
    }
}

struct Transition<T> {
    start: Instant,
    from: T,
    to: T,
}

impl<T> Transition<T> {
    fn new(from: T, to: T) -> Self {
        Self {
            start: Instant::now(),
            from,
            to,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / 0.25).min(1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

pub struct FaceFit(Pose);

pub struct Camera {
    pub revision: u64,
    pose: Pose,
    motion: Option<Transition<Pose>>,
    perspective: f32,
    projection: Option<Transition<f32>>,
    pub orthographic: bool,
    restore_perspective: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            revision: 0,
            pose: Pose {
                axes: axes(Vec3::new(1.0, -1.0, 1.0)),
                roll: 0.,
                pivot: Vec3::ZERO,
                offset: Vec3::ZERO,
                scale: Self::FIT,
            },
            motion: None,
            perspective: 1.0,
            projection: None,
            orthographic: false,
            restore_perspective: false,
        }
    }
}

impl Camera {
    // Half the visible span at the target along the shorter viewport axis.
    const FIT: f32 = 1.2;
    const DISTANCE: f32 = 4.0;
    const NEAR: f32 = 0.01;
    const MIN_SCALE: f32 = 0.0001;

    pub fn animating(&self) -> bool {
        self.motion.is_some() || self.projection.is_some()
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        if let Some(motion) = &self.motion {
            let t = motion.progress(now);
            if t >= 1.0 {
                self.pose = motion.to;
                self.motion = None;
            } else {
                self.pose = motion.from.interpolate(motion.to, t);
            }
        }
        if let Some(change) = &self.projection {
            let t = change.progress(now);
            self.perspective = change.from * (1.0 - t) + change.to * t;
            if t >= 1.0 {
                self.projection = None;
            }
        }
        self.animating()
    }

    pub fn finish_animation(&mut self) {
        if let Some(motion) = self.motion.take() {
            self.pose = motion.to;
        }
        if let Some(change) = self.projection.take() {
            self.perspective = change.to;
        }
    }

    pub fn stop(&mut self) {
        self.revision += 1;
        self.motion = None;
    }

    pub fn toggle_projection(&mut self) {
        self.revision += 1;
        self.restore_perspective = false;
        self.orthographic = !self.orthographic;
        self.projection = Some(Transition::new(
            self.perspective,
            if self.orthographic { 0.0 } else { 1.0 },
        ));
    }

    pub fn reset(&mut self) {
        let initial = Self::default();
        self.revision += 1;
        self.motion = Some(Transition::new(self.pose, initial.pose));
        self.projection = Some(Transition::new(self.perspective, initial.perspective));
        self.orthographic = initial.orthographic;
        self.restore_perspective = false;
    }

    pub fn fit(&mut self) {
        self.revision += 1;
        self.motion = Some(Transition::new(
            self.pose,
            Pose {
                pivot: Vec3::ZERO,
                offset: Vec3::ZERO,
                scale: Self::FIT,
                ..self.pose
            },
        ));
    }

    pub fn set_view(&mut self, view: View) {
        self.face(view.direction());
    }

    pub fn face(&mut self, direction: Vec3) {
        self.revision += 1;
        self.motion = Some(Transition::new(
            self.pose,
            Pose {
                axes: axes(direction),
                roll: 0.,
                ..self.pose
            },
        ));
    }

    pub fn face_fit(
        normal: Vec3,
        points: impl Iterator<Item = Vec3>,
        size: Vec2,
    ) -> Option<FaceFit> {
        let axes = axes(normal);
        let local = axes.transpose();
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for point in points {
            let p = local * point;
            min = min.min(p);
            max = max.max(p);
        }
        if !min.is_finite() {
            return None;
        }
        let size = size.max(Vec2::ONE);
        let span = ((max - min).truncate() / size).max_element() * size.min_element();
        Some(FaceFit(Pose {
            axes,
            roll: 0.,
            pivot: axes * ((min + max) * 0.5),
            offset: Vec3::ZERO,
            scale: span * 0.5 * 1.1,
        }))
    }

    pub fn align(&mut self, FaceFit(mut pose): FaceFit) {
        // Keep context when a curved STL surface yields a single tiny triangle.
        pose.scale = pose.scale.max(self.pose.scale / 3.0).max(Self::MIN_SCALE);
        if !self.orthographic {
            self.toggle_projection();
            self.restore_perspective = true;
        }
        self.motion = Some(Transition::new(self.pose, pose));
    }

    pub fn perspective(&self) -> f32 {
        self.perspective
    }

    pub fn back(&self) -> Vec3 {
        self.pose.axes.z_axis
    }

    pub fn right(&self) -> Vec3 {
        self.pose.screen_axes().x_axis
    }

    pub fn up(&self) -> Vec3 {
        self.pose.screen_axes().y_axis
    }

    // Both projection matrices have w = 1 at the target, so the intermediate
    // projections have this same linear depth factor for picking and anchoring.
    fn depth_factor(&self, z: f32) -> f32 {
        1.0 - self.perspective * z / Self::DISTANCE
    }

    pub fn target(&self) -> Vec3 {
        let offset = self.pose.offset;
        let xy = offset.truncate() * self.depth_factor(offset.z);
        self.pose.pivot - self.pose.screen_axes() * xy.extend(offset.z)
    }

    pub fn eye(&self) -> Vec3 {
        self.target() + self.back() * Self::DISTANCE
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let h = self.pose.scale / aspect.min(1.0);
        let w = h * aspect;
        let ortho = rh::proj::directx::orthographic(-w, w, -h, h, Self::NEAR, 100.0);
        let fov = 2.0 * (h / Self::DISTANCE).atan();
        let perspective = rh::proj::directx::perspective(fov, aspect, Self::NEAR, 100.0);
        let projection =
            ortho * (1.0 - self.perspective) + perspective * (self.perspective / Self::DISTANCE);
        projection * rh::view::look_to_mat4(self.eye(), -self.back(), self.up())
    }

    pub fn target_plane(&self, pointer: Vec2, size: Vec2) -> Vec3 {
        let offset = (2.0 * pointer - size) * (self.pose.scale / size.min_element().max(1.0));
        self.target() + self.right() * offset.x - self.up() * offset.y
    }

    pub fn ray(&self, pointer: Vec2, size: Vec2) -> (Vec3, Vec3) {
        let point = self.target_plane(pointer, size);
        let origin = self.eye() + (point - self.target()) * (1.0 - self.perspective);
        // Begin at the clipping plane, including for off-axis perspective rays.
        let ray = point - origin;
        let near = origin + ray * (Self::NEAR / Self::DISTANCE);
        (near, ray.normalize())
    }

    fn anchor(&mut self, pivot: Vec3) {
        if self.pose.pivot != pivot {
            let offset = self.pose.screen_axes().transpose() * (pivot - self.target());
            let depth = self.depth_factor(offset.z);
            if depth < Self::NEAR / Self::DISTANCE {
                return;
            }
            self.pose.offset = (offset.truncate() / depth).extend(offset.z);
            self.pose.pivot = pivot;
        }
    }

    pub fn orbit_at(&mut self, dx: f32, dy: f32, pivot: Vec3) -> bool {
        self.anchor(pivot);
        self.orbit(dx, dy)
    }

    // Return whether free orbit restored the previous projection.
    pub fn orbit(&mut self, dx: f32, dy: f32) -> bool {
        self.stop();
        let restored = self.restore_perspective;
        if restored {
            self.toggle_projection();
        }
        // Map the screen drag back into the turntable's unrolled frame (Y down).
        let Vec2 { x: dx, y: dy } = Vec2::from_angle(self.pose.roll).rotate(Vec2::new(dx, dy));
        let axes = self.pose.axes;
        // Reverse world-axis yaw when inverted so the model still follows the drag.
        let yaw = if axes.y_axis.z < -f32::EPSILON {
            dx
        } else {
            -dx
        };
        self.pose.axes = turntable(axes.x_axis, yaw * TAU, pitch(axes) + dy * TAU);
        restored
    }

    pub fn roll(&mut self, radians: f32) {
        self.stop();
        // Keep the viewport center fixed even after panning or orbiting off-center.
        self.pose.pivot = self.target();
        self.pose.offset = Vec3::ZERO;
        let angle = self.pose.roll + radians;
        self.pose.roll = angle.sin().atan2(angle.cos());
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.stop();
        self.pose.offset += Vec3::new(dx, -dy, 0.0) * (2.0 * self.pose.scale);
    }

    pub fn zoom_at(&mut self, factor: f32, pivot: Vec3) {
        self.stop();
        self.anchor(pivot);
        let scale = (self.pose.scale / factor).clamp(Self::MIN_SCALE, 20.0);
        let ratio = scale / self.pose.scale;
        self.pose.offset.x *= ratio;
        self.pose.offset.y *= ratio;
        self.pose.scale = scale;
    }
}

#[cfg(test)]
mod tests;
