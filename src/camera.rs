use glam::{Mat4, Vec3, camera::rh};
use std::f32::consts::{FRAC_PI_2, TAU};

pub struct Camera {
    target: Vec3,
    yaw: f32,
    pitch: f32,
    scale: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 35_f32.to_radians(),
            pitch: 25_f32.to_radians(),
            scale: 1.2,
        }
    }
}

impl Camera {
    // Scale is half the visible span at the target along the shorter viewport axis.
    const DISTANCE: f32 = 4.0;

    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        self.target + Vec3::new(sy * cp, -cy * cp, sp) * Self::DISTANCE
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let fov = 2.0 * (self.scale / (Self::DISTANCE * aspect.min(1.0))).atan();
        let view = rh::view::look_at_mat4(self.eye(), self.target, Vec3::Z);
        rh::proj::directx::perspective(fov, aspect, 0.01, 100.0) * view
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        const LIMIT: f32 = FRAC_PI_2 - 0.001;
        self.yaw = (self.yaw - dx * TAU).rem_euclid(TAU);
        self.pitch = (self.pitch + dy * TAU).clamp(-LIMIT, LIMIT);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let back = (self.eye() - self.target).normalize();
        let right = Vec3::Z.cross(back).normalize();
        let up = back.cross(right);
        self.target += (up * dy - right * dx) * (2.0 * self.scale);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.scale = (self.scale / factor).clamp(0.005, 20.0);
    }
}
