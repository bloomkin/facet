use glam::{Mat4, Vec3, camera::rh};
use std::f32::consts::{FRAC_PI_2, TAU};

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

pub struct Camera {
    target: Vec3,
    back: Vec3,
    right: Vec3,
    scale: f32,
    pub orthographic: bool,
}

impl Default for Camera {
    fn default() -> Self {
        let mut camera = Self {
            target: Vec3::ZERO,
            back: -Vec3::Y,
            right: Vec3::X,
            scale: Self::FIT,
            orthographic: false,
        };
        camera.face(Vec3::new(1.0, -1.0, 1.0));
        camera
    }
}

impl Camera {
    // Half the visible span at the target along the shorter viewport axis.
    const FIT: f32 = 1.2;
    const DISTANCE: f32 = 4.0;

    pub fn fit(&mut self) {
        self.target = Vec3::ZERO;
        self.scale = Self::FIT;
    }

    pub fn set_view(&mut self, view: View) {
        self.face(view.direction());
    }

    pub fn face(&mut self, direction: Vec3) {
        self.back = direction.normalize();
        // Keep X pointing right for both pole views, where Z cannot define up.
        self.right = Vec3::Z.cross(self.back).try_normalize().unwrap_or(Vec3::X);
    }

    pub fn back(&self) -> Vec3 {
        self.back
    }

    pub fn right(&self) -> Vec3 {
        self.right
    }

    pub fn up(&self) -> Vec3 {
        self.back.cross(self.right)
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.back * Self::DISTANCE
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let h = self.scale / aspect.min(1.0);
        let projection = if self.orthographic {
            let w = h * aspect;
            rh::proj::directx::orthographic(-w, w, -h, h, 0.01, 100.0)
        } else {
            let fov = 2.0 * (h / Self::DISTANCE).atan();
            rh::proj::directx::perspective(fov, aspect, 0.01, 100.0)
        };
        projection * rh::view::look_to_mat4(self.eye(), -self.back, self.up())
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        let yaw = self.right.y.atan2(self.right.x) - dx * TAU;
        let pitch = self.back.z.atan2(self.back.truncate().length());
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = (pitch + dy * TAU).clamp(-FRAC_PI_2, FRAC_PI_2).sin_cos();
        self.right = Vec3::new(cy, sy, 0.0);
        self.back = self.right.cross(Vec3::Z) * cp.max(0.0) + Vec3::Z * sp;
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.target += (self.up() * dy - self.right * dx) * (2.0 * self.scale);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.scale = (self.scale / factor).clamp(0.005, 20.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pole_views_keep_pan_and_fit_stable_in_both_projections() {
        for view in [View::Top, View::Bottom] {
            for orthographic in [false, true] {
                let mut camera = Camera {
                    orthographic,
                    ..Camera::default()
                };
                camera.set_view(view);
                camera.zoom(2.0);
                camera.pan(0.1, 0.2);
                let center = camera.view_projection(2.0).project_point3(Vec3::ZERO);
                assert!(
                    center
                        .truncate()
                        .abs_diff_eq(glam::Vec2::new(0.1, -0.4), 1e-5)
                );

                camera.fit();
                let matrix = camera.view_projection(2.0);
                assert_eq!(camera.back(), view.direction());
                assert_eq!(
                    matrix.project_point3(Vec3::ZERO).truncate(),
                    glam::Vec2::ZERO
                );
                let near = matrix.project_point3(Vec3::X + camera.back());
                let far = matrix.project_point3(Vec3::X - camera.back());
                assert!(near.z < far.z);
                assert_eq!(near.x == far.x, orthographic);
            }
        }
    }
}
