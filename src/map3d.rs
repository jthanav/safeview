//! The store map: reads a `.vigilmap` file and draws it in 3D with OpenGL inside the egui window.
//!
//! File: "VIGILMAP", u32 length of the JSON details, u32 number of shapes, the JSON, then 54 bytes
//! per shape: kind, on-the-roof flag, r, g, b, a and twelve f32 (three axes and a position, or three corners).
//! Metres; x to the right, z toward the viewer, y up. Numbers are little-endian.
use egui_glow::glow::{self, HasContext};
use serde::Deserialize;
use std::sync::{Arc, Mutex};

pub type V3 = [f32; 3];
pub type M4 = [f32; 16];

const MAGIC: &[u8; 8] = b"VIGILMAP";
const RECORD: usize = 54;
const MAX_SHAPES: usize = 200_000;

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn unit(a: V3) -> V3 {
    scale(a, 1.0 / dot(a, a).sqrt().max(1e-9))
}
fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
}

// ---------------------------------------------------------------- the file

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Details {
    pub name: String,
    pub width: f32,
    pub depth: f32,
    #[serde(default)]
    pub cameras: Vec<PlanCamera>,
    /// Up to three lamps that light the site at night.
    #[serde(default)]
    pub lamps: Vec<V3>,
}

/// Where the plan says a camera is, matched to the recorder by channel.
#[derive(Deserialize, Clone, Debug)]
pub struct PlanCamera {
    pub channel: u32,
    pub zone: String,
    pub x: f32,
    pub z: f32,
    pub height: f32,
    pub dir: f32,
    pub fov: f32,
    pub range: f32,
    /// False when the plan does not know the channel number.
    pub sure: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pos: V3,
    normal: [i8; 4],
    color: [u8; 4],
    /// Place on a box face, 0 or 255; lines are drawn along the edges.
    face: [u8; 2],
    /// 1 = plain colour, no light.
    plain: [u8; 2],
}
const STRIDE: i32 = std::mem::size_of::<Vertex>() as i32;

fn vertex(pos: V3, n: V3, color: [u8; 4], face: [u8; 2], plain: u8) -> Vertex {
    let n = unit(n).map(|v| (v * 127.0) as i8);
    Vertex { pos, normal: [n[0], n[1], n[2], 0], color, face, plain: [plain, 0] }
}

pub struct Model {
    pub details: Details,
    solid: Vec<Vertex>,
    roof: Vec<Vertex>,
    glass: Vec<Vertex>,
}

struct Shape {
    axes: [V3; 3],
    at: V3,
    color: [u8; 4],
}

impl Shape {
    fn point(&self, p: V3) -> V3 {
        add(self.at, add(scale(self.axes[0], p[0]), add(scale(self.axes[1], p[1]), scale(self.axes[2], p[2]))))
    }

    /// Normals turn with the inverse-transpose, which for three axes is their cross products.
    fn normal(&self, n: V3) -> V3 {
        let [a, b, c] = self.axes;
        let s = dot(a, cross(b, c)).signum();
        scale(add(scale(cross(b, c), n[0]), add(scale(cross(c, a), n[1]), scale(cross(a, b), n[2]))), s)
    }

    fn quad(&self, out: &mut Vec<Vertex>, p: [V3; 4], n: V3, edges: bool) {
        let v = |i: usize| {
            let face = if edges { [[0, 0], [255, 0], [255, 255], [0, 255]][i] } else { [128, 128] };
            vertex(self.point(p[i]), self.normal(n), self.color, face, 0)
        };
        out.extend([v(0), v(1), v(2), v(0), v(2), v(3)]);
    }

    /// `top` narrows the upper face (car cabins).
    fn cube(&self, out: &mut Vec<Vertex>, top: [f32; 2]) {
        let c = |x: f32, y: f32, z: f32| {
            let k = if y > 0.0 { top } else { [1.0, 1.0] };
            [x * k[0] * 0.5, y * 0.5, z * k[1] * 0.5]
        };
        for s in [-1.0, 1.0] {
            self.quad(out, [c(s, -1.0, -1.0), c(s, -1.0, 1.0), c(s, 1.0, 1.0), c(s, 1.0, -1.0)], [s, 0.0, 0.0], true);
            self.quad(out, [c(-1.0, s, -1.0), c(1.0, s, -1.0), c(1.0, s, 1.0), c(-1.0, s, 1.0)], [0.0, s, 0.0], true);
            self.quad(out, [c(-1.0, -1.0, s), c(1.0, -1.0, s), c(1.0, 1.0, s), c(-1.0, 1.0, s)], [0.0, 0.0, s], true);
        }
    }

    /// A surface over a grid of (u, v), smooth, with the normal given at each point.
    fn surface(&self, out: &mut Vec<Vertex>, nu: usize, nv: usize, f: impl Fn(f32, f32) -> (V3, V3)) {
        let at = |i: usize, j: usize| {
            let (p, n) = f(i as f32 / nu as f32, j as f32 / nv as f32);
            vertex(self.point(p), self.normal(n), self.color, [128, 128], 0)
        };
        for i in 0..nu {
            for j in 0..nv {
                let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
                out.extend([a, b, c, a, c, d]);
            }
        }
    }

    fn mesh(&self, kind: u8, out: &mut Vec<Vertex>) {
        use std::f32::consts::TAU;
        match kind {
            0 => self.cube(out, [1.0, 1.0]),
            1 => self.cube(out, [0.84, 0.74]),
            2 => {
                let ring = |u: f32| [(u * TAU).cos(), (u * TAU).sin()];
                self.surface(out, 14, 1, |u, v| {
                    let [c, s] = ring(u);
                    ([c, v - 0.5, s], [c, 0.0, s])
                });
                for y in [-0.5, 0.5] {
                    self.surface(out, 14, 1, |u, v| {
                        let [c, s] = ring(u);
                        ([c * v, y, s * v], [0.0, y, 0.0])
                    });
                }
            }
            3 => self.surface(out, 12, 8, |u, v| {
                let (a, b) = (u * TAU, v * TAU / 2.0);
                let p = [a.cos() * b.sin(), b.cos(), a.sin() * b.sin()];
                (p, p)
            }),
            4 => self.surface(out, 18, 6, |u, v| {
                let (a, b) = (u * TAU, v * TAU);
                let n = [a.cos() * b.cos(), a.sin() * b.cos(), b.sin()];
                ([a.cos() + 0.2 * n[0], a.sin() + 0.2 * n[1], 0.2 * n[2]], n)
            }),
            // Three corners of a flat piece of ground.
            _ => {
                let mut n = cross(sub(self.axes[1], self.axes[0]), sub(self.axes[2], self.axes[0]));
                if n[1] < 0.0 {
                    n = scale(n, -1.0);
                }
                out.extend(self.axes.map(|p| vertex(p, n, self.color, [128, 128], 0)));
            }
        }
    }
}

impl Model {
    pub fn read(bytes: &[u8]) -> Result<Model, String> {
        const BAD: &str = "This file is not a Vigil map, or it is damaged.";
        let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        if bytes.get(..8) != Some(MAGIC) {
            return Err(BAD.into());
        }
        let (json, count) = (word(8).ok_or(BAD)?, word(12).ok_or(BAD)?);
        if json > bytes.len() || count > MAX_SHAPES {
            return Err(BAD.into());
        }
        let details: Details = serde_json::from_slice(bytes.get(16..16 + json).ok_or(BAD)?).map_err(|_| BAD)?;
        if !(1.0..=2000.0).contains(&details.width) || !(1.0..=2000.0).contains(&details.depth) {
            return Err(BAD.into());
        }
        let body = &bytes[16 + json..];
        if body.len() != count * RECORD {
            return Err(BAD.into());
        }
        let mut m = Model { details, solid: Vec::new(), roof: Vec::new(), glass: Vec::new() };
        for r in body.chunks_exact(RECORD) {
            let f: [f32; 12] = std::array::from_fn(|i| {
                let at = 6 + i * 4;
                f32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]])
            });
            if f.iter().any(|v| !v.is_finite()) {
                return Err(BAD.into());
            }
            let v = |i: usize| [f[i], f[i + 1], f[i + 2]];
            let shape = Shape { axes: [v(0), v(3), v(6)], at: v(9), color: [r[2], r[3], r[4], r[5]] };
            let out = if r[1] != 0 {
                &mut m.roof
            } else if r[5] < 255 {
                &mut m.glass
            } else {
                &mut m.solid
            };
            shape.mesh(r[0], out);
        }
        Ok(m)
    }

    /// Bare ground with 5 m squares, until a map is imported.
    pub fn blank() -> Model {
        let mut m = Model { details: Details { width: 60.0, depth: 60.0, ..Default::default() }, solid: Vec::new(), roof: Vec::new(), glass: Vec::new() };
        let mut slab = |w: f32, h: f32, d: f32, x: f32, y: f32, z: f32, c: [u8; 4]| {
            Shape { axes: [[w, 0.0, 0.0], [0.0, h, 0.0], [0.0, 0.0, d]], at: [x, y, z], color: c }.mesh(0, &mut m.solid);
        };
        slab(62.0, 0.6, 62.0, 0.0, -0.31, 0.0, [0xE4, 0xE1, 0xD8, 255]);
        for i in -6..=6 {
            let at = i as f32 * 5.0;
            slab(0.07, 0.02, 60.0, at, 0.0, 0.0, [0xC9, 0xC4, 0xB8, 255]);
            slab(60.0, 0.02, 0.07, 0.0, 0.0, at, [0xC9, 0xC4, 0xB8, 255]);
        }
        m
    }
}

// ---------------------------------------------------------------- looking at it

/// A camera looking into the scene, either the map view or a shop camera.
#[derive(Clone, Copy, Debug)]
pub struct Eye {
    pub pos: V3,
    right: V3,
    up: V3,
    ahead: V3,
    /// Half height of the picture one metre away.
    tan: f32,
    aspect: f32,
    near: f32,
    far: f32,
    /// Moves the picture, in half-picture units.
    shift: [f32; 2],
}

impl Eye {
    /// Orbits (x, z) on the ground. `fov` in degrees, top to bottom.
    pub fn orbit(x: f32, z: f32, yaw: f32, pitch: f32, dist: f32, fov: f32, aspect: f32, shift: [f32; 2]) -> Eye {
        let back = [pitch.cos() * yaw.sin(), pitch.sin(), pitch.cos() * yaw.cos()];
        let right = [yaw.cos(), 0.0, -yaw.sin()];
        let ahead = scale(back, -1.0);
        Eye { pos: add([x, 0.0, z], scale(back, dist)), right, up: cross(right, ahead), ahead, tan: (fov.to_radians() / 2.0).tan(), aspect, near: dist * 0.2, far: dist + 400.0, shift }
    }

    /// What a mounted camera sees: `dir` clockwise from +z seen from below, `fov` across the picture.
    pub fn mounted(x: f32, y: f32, z: f32, dir: f32, fov: f32, range: f32) -> Eye {
        let (s, c) = dir.to_radians().sin_cos();
        // Tilted so the middle of the picture meets the ground at its stated range.
        let ahead = unit([s, -(y - 0.6).max(0.1) / range.max(1.0), c]);
        let right = [-c, 0.0, s];
        Eye { pos: [x, y, z], right, up: cross(right, ahead), ahead, tan: (fov.to_radians() / 2.0).tan() * 9.0 / 16.0, aspect: 16.0 / 9.0, near: 0.1, far: 400.0, shift: [0.0; 2] }
    }

    fn matrix(&self) -> M4 {
        let (r, u, a, p) = (self.right, self.up, self.ahead, self.pos);
        let view = [r[0], u[0], -a[0], 0.0, r[1], u[1], -a[1], 0.0, r[2], u[2], -a[2], 0.0, -dot(r, p), -dot(u, p), dot(a, p), 1.0];
        let (n, f) = (self.near, self.far);
        let lens = [1.0 / (self.tan * self.aspect), 0.0, 0.0, 0.0, 0.0, 1.0 / self.tan, 0.0, 0.0, -self.shift[0], -self.shift[1], (f + n) / (n - f), -1.0, 0.0, 0.0, 2.0 * f * n / (n - f), 0.0];
        mul(&lens, &view)
    }

    /// Place in the picture, -1 to 1 both ways with y up; None when behind.
    pub fn project(&self, p: V3) -> Option<[f32; 2]> {
        let d = sub(p, self.pos);
        let w = dot(d, self.ahead);
        (w > 0.01).then(|| [dot(d, self.right) / (w * self.tan * self.aspect) + self.shift[0], dot(d, self.up) / (w * self.tan) + self.shift[1]])
    }

    /// Where a point of the picture meets the level `y`.
    pub fn ground(&self, at: [f32; 2], y: f32) -> Option<[f32; 2]> {
        let (a, b) = ((at[0] - self.shift[0]) * self.tan * self.aspect, (at[1] - self.shift[1]) * self.tan);
        let ray = add(self.ahead, add(scale(self.right, a), scale(self.up, b)));
        let k = (y - self.pos[1]) / ray[1];
        (ray[1].abs() > 1e-5 && k > 0.0).then(|| [self.pos[0] + ray[0] * k, self.pos[2] + ray[2] * k])
    }
}

/// Sky, sun and lamps for an hour of the day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub sky: V3,
    dome: V3,
    sun: V3,
    sun_at: V3,
    lamps: f32,
}

fn hex(c: u32) -> V3 {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// A light of this colour and strength, as the shader adds it up.
fn glow_of(c: u32, strength: f32) -> V3 {
    hex(c).map(|v| v.powf(2.2) * strength)
}

pub fn light_at(hour: f32) -> Light {
    use std::f32::consts::PI;
    // sky, dome light, sunlight, lamps
    let phase = |k: u8| match k {
        0 => (hex(0x1B2233), glow_of(0x8FA6E0, 0.75), glow_of(0x9DB4FF, 0.7), 90.0),
        1 => (hex(0xECCBB4), glow_of(0xFFD9C2, 1.35), glow_of(0xFF9A55, 3.0), 26.0),
        _ => (hex(0xDFE6E8), glow_of(0xFFFFFF, 1.55), glow_of(0xFFF1D8, 2.25), 0.0),
    };
    const DAY: [(f32, u8); 8] = [(0.0, 0), (5.6, 0), (6.4, 1), (7.6, 2), (16.2, 2), (17.7, 1), (18.7, 0), (24.01, 0)];
    let h = hour.clamp(0.0, 24.0);
    let i = DAY.iter().position(|p| p.0 > h).unwrap_or(7).max(1);
    let k = (h - DAY[i - 1].0) / (DAY[i].0 - DAY[i - 1].0);
    let (a, b) = (phase(DAY[i - 1].1), phase(DAY[i].1));
    let mix = |a: V3, b: V3| add(scale(a, 1.0 - k), scale(b, k));
    let up = h > 5.9 && h < 18.2;
    let turn = (h - 5.9) / 12.3 * PI;
    let sun_at = if up { [62.0 * turn.cos(), 14.0 + 60.0 * turn.sin(), 40.0] } else { [34.0, 64.0, 34.0] };
    let rise = 1f32.min((h - 5.9).abs() / 0.3).min((h - 18.2).abs() / 0.3);
    Light { sky: mix(a.0, b.0), dome: mix(a.1, b.1), sun: scale(mix(a.2, b.2), rise), sun_at, lamps: a.3 + (b.3 - a.3) * k }
}

/// Flat marks drawn over the model: camera poles and the ground they see.
#[derive(Default, Clone, PartialEq)]
pub struct Marks(Vec<Vertex>);

impl Marks {
    fn tri(&mut self, p: [V3; 3], color: [u8; 4]) {
        self.0.extend(p.map(|p| vertex(p, [0.0, 1.0, 0.0], color, [128, 128], 255)));
    }

    pub fn pole(&mut self, x: f32, z: f32, top: f32, color: [u8; 4]) {
        let r = 0.06;
        for (a, b) in [([-r, 0.0], [r, 0.0]), ([0.0, -r], [0.0, r])] {
            let (p, q) = ([x + a[0], 0.05, z + a[1]], [x + b[0], 0.05, z + b[1]]);
            let up = |v: V3| [v[0], top, v[2]];
            self.tri([p, q, up(q)], color);
            self.tri([p, up(q), up(p)], color);
        }
        self.ring(x, z, 0.35, 0.55, 0.0, 360.0, 0.12, color);
    }

    /// Ground covered by a camera.
    pub fn cone(&mut self, x: f32, z: f32, dir: f32, fov: f32, range: f32, y: f32, color: [u8; 4]) {
        self.ring(x, z, 0.0, range, dir - fov / 2.0, fov, y, color);
    }

    #[allow(clippy::too_many_arguments)]
    fn ring(&mut self, x: f32, z: f32, r0: f32, r1: f32, from: f32, sweep: f32, y: f32, color: [u8; 4]) {
        let at = |i: u32, r: f32| {
            let (s, c) = (from + sweep * i as f32 / 30.0).to_radians().sin_cos();
            [x + s * r, y, z + c * r]
        };
        for i in 0..30 {
            self.tri([at(i, r0), at(i, r1), at(i + 1, r1)], color);
            if r0 > 0.0 {
                self.tri([at(i, r0), at(i + 1, r1), at(i + 1, r0)], color);
            }
        }
    }
}

// ---------------------------------------------------------------- drawing

const SHADOW: i32 = 2048;

const VERT: &str = "
in vec3 a_pos; in vec4 a_normal; in vec4 a_color; in vec2 a_face; in vec2 a_plain;
uniform mat4 u_eye; uniform mat4 u_sun;
out vec3 v_pos; out vec3 v_normal; out vec4 v_color; out vec2 v_face; out vec4 v_sun; out float v_plain;
void main() {
  v_pos = a_pos; v_normal = a_normal.xyz; v_color = a_color; v_face = a_face; v_plain = a_plain.x;
  v_sun = u_sun * vec4(a_pos + a_normal.xyz * 0.06, 1.0);
  gl_Position = u_eye * vec4(a_pos, 1.0);
}";

const FRAG: &str = "
in vec3 v_pos; in vec3 v_normal; in vec4 v_color; in vec2 v_face; in vec4 v_sun; in float v_plain;
uniform vec3 u_dome; uniform vec3 u_sunlight; uniform vec3 u_sun_dir; uniform float u_lamps; uniform vec3 u_lamp[3]; uniform sampler2D u_shadow;
out vec4 o_color;
vec3 lin(vec3 c) { return pow(c, vec3(2.2)); }
float lit() {
  vec3 p = v_sun.xyz / v_sun.w * 0.5 + 0.5;
  if (p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0 || p.z > 1.0) return 1.0;
  float s = 0.0;
  for (int i = -1; i <= 1; i++) for (int j = -1; j <= 1; j++)
    s += texture(u_shadow, p.xy + vec2(float(i), float(j)) / 2048.0).r < p.z - 0.0012 ? 0.0 : 1.0;
  return s / 9.0;
}
vec3 lamp(vec3 at, vec3 n) {
  vec3 d = at - v_pos; float r = length(d); float w = clamp(1.0 - pow(r / 46.0, 4.0), 0.0, 1.0);
  return vec3(1.0, 0.65, 0.32) * u_lamps * pow(max(r, 0.5), -1.2) * w * w * max(dot(n, d / r), 0.0);
}
void main() {
  if (v_plain > 0.5) { o_color = v_color; return; }
  vec3 n = normalize(v_normal);
  vec3 light = u_dome * mix(vec3(0.48, 0.42, 0.33), vec3(1.0), n.y * 0.5 + 0.5);
  light += u_sunlight * max(dot(n, u_sun_dir), 0.0) * lit();
  if (u_lamps > 0.0) light += lamp(u_lamp[0], n) + lamp(u_lamp[1], n) + lamp(u_lamp[2], n);
  vec3 c = lin(v_color.rgb) * light / 3.14159;
  vec2 w = max(fwidth(v_face), vec2(1e-5));
  vec2 e = min(v_face, 1.0 - v_face) / w;
  // Thin lines along box edges, fading out where a face is only a few pixels wide.
  float line = (1.0 - smoothstep(0.2, 1.1, min(e.x, e.y))) * smoothstep(5.0, 16.0, 1.0 / max(w.x, w.y));
  c = mix(c, c * 0.35, line * 0.6);
  o_color = vec4(pow(c, vec3(1.0 / 2.2)), v_color.a);
}";

const SHADE_FRAG: &str = "void main() {}";

struct Buffer {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    count: i32,
}

/// An off-screen picture with smooth edges. The window needs no special graphics settings this
/// way, and a view that has not changed is copied instead of drawn again.
struct Target {
    smooth: glow::Framebuffer,
    color: glow::Renderbuffer,
    depth: glow::Renderbuffer,
    flat: glow::Framebuffer,
    tex: glow::Texture,
    size: [i32; 2],
    shows: Option<Shown>,
}

/// What a target shows, to tell whether it is still right.
#[derive(PartialEq)]
struct Shown {
    model: usize,
    eye: M4,
    light: Light,
    roof: bool,
    marks: Marks,
}

struct Gpu {
    targets: [Target; 2],
    main: glow::Program,
    shade: glow::Program,
    parts: [Buffer; 3],
    marks: Buffer,
    shadow_fbo: glow::Framebuffer,
    shadow_tex: glow::Texture,
    model: Arc<Model>,
    shaded_for: Option<(V3, bool)>,
}

fn bytes(v: &[Vertex]) -> &[u8] {
    // SAFETY: Vertex is repr(C), made of plain numbers and has no padding (12 + 4 + 4 + 2 + 2 = 24 bytes).
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

fn flat(m: &M4, v: V3) -> V3 {
    std::array::from_fn(|i| m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2])
}

/// Looks along the sun's rays at the whole site.
fn sun_matrix(sun_at: V3) -> M4 {
    let ahead = unit(scale(sun_at, -1.0));
    let right = unit(cross(ahead, [0.0, 1.0, 0.0]));
    let up = cross(right, ahead);
    let k = 1.0 / 52.0;
    let view = [right[0], up[0], -ahead[0], 0.0, right[1], up[1], -ahead[1], 0.0, right[2], up[2], -ahead[2], 0.0, 0.0, 0.0, 0.0, 1.0];
    debug_assert!(flat(&view, ahead)[2] < -0.99);
    mul(&[k, 0.0, 0.0, 0.0, 0.0, k, 0.0, 0.0, 0.0, 0.0, -1.0 / 80.0, 0.0, 0.0, 0.0, 0.0, 1.0], &view)
}

impl Gpu {
    unsafe fn program(gl: &glow::Context, head: &str, frag: &str) -> Result<glow::Program, String> {
        let prog = gl.create_program()?;
        for (i, name) in ["a_pos", "a_normal", "a_color", "a_face", "a_plain"].iter().enumerate() {
            gl.bind_attrib_location(prog, i as u32, name);
        }
        let mut made = Vec::new();
        for (kind, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, frag)] {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, &format!("{head}{src}"));
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(gl.get_shader_info_log(s));
            }
            gl.attach_shader(prog, s);
            made.push(s);
        }
        gl.link_program(prog);
        if !gl.get_program_link_status(prog) {
            return Err(gl.get_program_info_log(prog));
        }
        for s in made {
            gl.delete_shader(s);
        }
        Ok(prog)
    }

    unsafe fn buffer(gl: &glow::Context) -> Result<Buffer, String> {
        let (vao, vbo) = (gl.create_vertex_array()?, gl.create_buffer()?);
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        for (i, (n, kind, norm, at)) in [(3, glow::FLOAT, false, 0), (4, glow::BYTE, true, 12), (4, glow::UNSIGNED_BYTE, true, 16), (2, glow::UNSIGNED_BYTE, true, 20), (2, glow::UNSIGNED_BYTE, true, 22)].into_iter().enumerate() {
            gl.enable_vertex_attrib_array(i as u32);
            gl.vertex_attrib_pointer_f32(i as u32, n, kind, norm, STRIDE, at);
        }
        Ok(Buffer { vao, vbo, count: 0 })
    }

    unsafe fn fill(gl: &glow::Context, b: &mut Buffer, v: &[Vertex], usage: u32) {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(b.vbo));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), usage);
        b.count = v.len() as i32;
    }

    unsafe fn target(gl: &glow::Context) -> Result<Target, String> {
        Ok(Target {
            smooth: gl.create_framebuffer()?,
            color: gl.create_renderbuffer()?,
            depth: gl.create_renderbuffer()?,
            flat: gl.create_framebuffer()?,
            tex: gl.create_texture()?,
            size: [0, 0],
            shows: None,
        })
    }

    unsafe fn resize(gl: &glow::Context, t: &mut Target, size: [i32; 2]) -> Result<(), String> {
        let samples = gl.get_parameter_i32(glow::MAX_SAMPLES).clamp(0, 4);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.smooth));
        for (rb, format, at) in [(t.color, glow::RGBA8, glow::COLOR_ATTACHMENT0), (t.depth, glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)] {
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
            gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, format, size[0], size[1]);
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, at, glow::RENDERBUFFER, Some(rb));
        }
        let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_texture(glow::TEXTURE_2D, Some(t.tex));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size[0], size[1], 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(t.flat));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t.tex), 0);
        let ok = ok && gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        (t.size, t.shows) = (size, None);
        if ok { Ok(()) } else { Err("The graphics driver could not make room for the 3D map.".into()) }
    }

    unsafe fn new(gl: &glow::Context) -> Result<Gpu, String> {
        use egui_glow::ShaderVersion;
        let version = ShaderVersion::get(gl);
        let head = match version {
            // Macs only offer 1.50 and later here; other computers take it too.
            ShaderVersion::Gl140 => "#version 150\n",
            ShaderVersion::Es300 => "#version 300 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n",
            _ => return Err("This computer's graphics driver is too old for the 3D map.".into()),
        };
        let shadow_tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(shadow_tex));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::DEPTH_COMPONENT24 as i32, SHADOW, SHADOW, 0, glow::DEPTH_COMPONENT, glow::UNSIGNED_INT, glow::PixelUnpackData::Slice(None));
        for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        let shadow_fbo = gl.create_framebuffer()?;
        Ok(Gpu {
            targets: [Self::target(gl)?, Self::target(gl)?],
            main: Self::program(gl, head, FRAG)?,
            shade: Self::program(gl, head, SHADE_FRAG)?,
            parts: [Self::buffer(gl)?, Self::buffer(gl)?, Self::buffer(gl)?],
            marks: Self::buffer(gl)?,
            shadow_fbo,
            shadow_tex,
            model: Arc::new(Model::blank()),
            shaded_for: None,
        })
    }

    unsafe fn load(&mut self, gl: &glow::Context, model: &Arc<Model>) {
        for (b, v) in self.parts.iter_mut().zip([&model.solid, &model.roof, &model.glass]) {
            Self::fill(gl, b, v, glow::STATIC_DRAW);
        }
        self.model = model.clone();
        self.shaded_for = None;
    }

    unsafe fn part(&self, gl: &glow::Context, b: &Buffer) {
        if b.count > 0 {
            gl.bind_vertex_array(Some(b.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, b.count);
        }
    }

    unsafe fn shadows(&mut self, gl: &glow::Context, f: &Picture, sun: &M4) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.shadow_fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::DEPTH_ATTACHMENT, glow::TEXTURE_2D, Some(self.shadow_tex), 0);
        gl.draw_buffers(&[glow::NONE]);
        gl.read_buffer(glow::NONE);
        gl.viewport(0, 0, SHADOW, SHADOW);
        gl.clear(glow::DEPTH_BUFFER_BIT);
        gl.use_program(Some(self.shade));
        gl.uniform_matrix_4_f32_slice(gl.get_uniform_location(self.shade, "u_eye").as_ref(), false, sun);
        self.part(gl, &self.parts[0]);
        if f.roof {
            self.part(gl, &self.parts[1]);
        }
        self.shaded_for = Some((f.light.sun_at, f.roof));
    }

    /// Draws view `slot`, if it changed, and copies it to the window.
    unsafe fn draw(&mut self, gl: &glow::Context, slot: usize, f: &Picture, screen: Option<glow::Framebuffer>, view: [i32; 4]) -> Result<(), String> {
        let size = [view[2].max(1), view[3].max(1)];
        let shown = Shown { model: Arc::as_ptr(&f.model) as usize, eye: f.eye.matrix(), light: f.light, roof: f.roof, marks: f.marks.clone() };
        // The copy to the window stays inside egui's scissor box; drawing must not.
        gl.disable(glow::SCISSOR_TEST);
        let mut result = Ok(());
        if self.targets[slot].size != size {
            result = Self::resize(gl, &mut self.targets[slot], size);
        }
        if result.is_ok() && self.targets[slot].shows.as_ref() != Some(&shown) {
            self.redraw(gl, slot, f);
            self.targets[slot].shows = Some(shown);
        }
        gl.enable(glow::SCISSOR_TEST);
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.targets[slot].flat));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, screen);
        gl.blit_framebuffer(0, 0, size[0], size[1], view[0], view[1], view[0] + size[0], view[1] + size[1], glow::COLOR_BUFFER_BIT, glow::NEAREST);
        gl.bind_framebuffer(glow::FRAMEBUFFER, screen);
        gl.viewport(view[0], view[1], view[2], view[3]);
        result
    }

    unsafe fn redraw(&mut self, gl: &glow::Context, slot: usize, f: &Picture) {
        if !Arc::ptr_eq(&self.model, &f.model) || self.parts[0].count == 0 {
            self.load(gl, &f.model);
        }
        gl.enable(glow::DEPTH_TEST);
        gl.depth_func(glow::LEQUAL);
        gl.depth_mask(true);
        gl.disable(glow::BLEND);
        gl.disable(glow::CULL_FACE);
        let sun = sun_matrix(f.light.sun_at);
        let moved = |at: V3| dot(sub(at, f.light.sun_at), sub(at, f.light.sun_at)) > 0.25;
        if self.shaded_for.is_none_or(|(at, roof)| roof != f.roof || moved(at)) {
            self.shadows(gl, f, &sun);
        }
        let size = self.targets[slot].size;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.targets[slot].smooth));
        gl.viewport(0, 0, size[0], size[1]);
        let s = f.light.sky;
        gl.clear_color(s[0], s[1], s[2], 1.0);
        gl.clear_depth_f32(1.0);
        gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

        gl.use_program(Some(self.main));
        let at = |n: &str| gl.get_uniform_location(self.main, n);
        let v3 = |n: &str, v: V3| gl.uniform_3_f32(at(n).as_ref(), v[0], v[1], v[2]);
        gl.uniform_matrix_4_f32_slice(at("u_eye").as_ref(), false, &f.eye.matrix());
        gl.uniform_matrix_4_f32_slice(at("u_sun").as_ref(), false, &sun);
        v3("u_dome", f.light.dome);
        v3("u_sunlight", f.light.sun);
        v3("u_sun_dir", unit(f.light.sun_at));
        gl.uniform_1_f32(at("u_lamps").as_ref(), f.light.lamps);
        let d = &f.model.details;
        for (i, x) in [-0.3, 0.0, 0.3].into_iter().enumerate() {
            v3(&format!("u_lamp[{i}]"), d.lamps.get(i).copied().unwrap_or([d.width * x, 5.4, 0.0]));
        }
        gl.uniform_1_i32(at("u_shadow").as_ref(), 0);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(self.shadow_tex));
        self.part(gl, &self.parts[0]);
        if f.roof {
            self.part(gl, &self.parts[1]);
        }
        gl.enable(glow::BLEND);
        gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        gl.depth_mask(false);
        self.part(gl, &self.parts[2]);
        Self::fill(gl, &mut self.marks, &f.marks.0, glow::STREAM_DRAW);
        self.part(gl, &self.marks);
        gl.depth_mask(true);
        gl.disable(glow::DEPTH_TEST);
        gl.bind_vertex_array(None);
        let t = &self.targets[slot];
        gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(t.smooth));
        gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(t.flat));
        gl.blit_framebuffer(0, 0, size[0], size[1], 0, 0, size[0], size[1], glow::COLOR_BUFFER_BIT, glow::NEAREST);
    }
}

/// Everything needed to draw one view.
pub struct Picture {
    pub model: Arc<Model>,
    pub eye: Eye,
    pub light: Light,
    pub roof: bool,
    pub marks: Marks,
}

/// Draws the map. Kept by the app; the graphics side is made at the first picture.
#[derive(Clone, Default)]
pub struct Renderer(Arc<Mutex<Option<Result<Gpu, String>>>>);

impl Renderer {
    /// Why the map cannot be drawn here, if it cannot.
    pub fn error(&self) -> Option<String> {
        self.0.lock().ok()?.as_ref()?.as_ref().err().cloned()
    }

    /// `slot` 0 = the map, 1 = the small camera preview.
    pub fn paint(&self, rect: egui::Rect, slot: usize, f: Picture) -> egui::PaintCallback {
        let gpu = self.0.clone();
        let draw = move |info: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let gl = painter.gl();
            let Ok(mut gpu) = gpu.lock() else { return };
            let v = info.viewport_in_pixels();
            // SAFETY: called on the window's thread with its context current; only objects made here are used.
            unsafe {
                let made = gpu.get_or_insert_with(|| Gpu::new(gl));
                if let Ok(g) = made {
                    if let Err(e) = g.draw(gl, slot, &f, painter.intermediate_fbo(), [v.left_px, v.from_bottom_px, v.width_px, v.height_px]) {
                        *made = Err(e);
                    }
                }
            }
        };
        egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(draw)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(shapes: usize, kind: u8, value: f32) -> Vec<u8> {
        let json = br#"{"name":"Test","width":50,"depth":40}"#;
        let mut b = MAGIC.to_vec();
        b.extend((json.len() as u32).to_le_bytes());
        b.extend((shapes as u32).to_le_bytes());
        b.extend(json);
        for _ in 0..shapes {
            b.extend([kind, 0, 10, 20, 30, 255]);
            for i in 0..12 {
                b.extend((if [0, 4, 8].contains(&i) { value } else { 0.0 }).to_le_bytes());
            }
        }
        b
    }

    #[test]
    fn reads_a_map() {
        let m = Model::read(&file(2, 0, 1.0)).unwrap();
        assert_eq!((m.details.name.as_str(), m.solid.len(), m.roof.len()), ("Test", 72, 0));
        assert!(m.solid.iter().all(|v| v.pos.iter().all(|p| p.abs() == 0.5)));
        // Every normal points away from the middle of the box.
        assert!(m.solid.iter().all(|v| dot(v.pos, [v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32]) > 0.0));
    }

    #[test]
    fn refuses_damaged_files() {
        let good = file(2, 0, 1.0);
        assert!(Model::read(&good[..good.len() - 1]).is_err());
        assert!(Model::read(b"VIGILMAP").is_err());
        assert!(Model::read(b"PK\x03\x04 something else").is_err());
        assert!(Model::read(&file(1, 0, f32::NAN)).is_err());
        let mut huge = good.clone();
        huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Model::read(&huge).is_err());
    }

    #[test]
    fn a_click_lands_where_the_pin_is() {
        for (pitch, fov, dist) in [(0.66, 32.0, 122.0), (1.5706, 5.0, 800.0)] {
            let eye = Eye::orbit(2.0, 3.0, 0.52, pitch, dist, fov, 1.6, [-0.2, 0.05]);
            let at = eye.project([10.0, 4.0, -7.0]).unwrap();
            let [x, z] = eye.ground(at, 4.0).unwrap();
            assert!((x - 10.0).abs() < 0.05 && (z + 7.0).abs() < 0.05, "{x} {z}");
        }
    }

    #[test]
    fn the_matrix_agrees_with_project() {
        let eye = Eye::orbit(2.0, 3.0, 0.52, 0.66, 122.0, 32.0, 1.6, [-0.2, 0.05]);
        let (m, p) = (eye.matrix(), [10.0, 4.0, -7.0]);
        let c = flat(&m, p);
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        let got = [(c[0] + m[12]) / w, (c[1] + m[13]) / w];
        let want = eye.project(p).unwrap();
        assert!((got[0] - want[0]).abs() < 1e-3 && (got[1] - want[1]).abs() < 1e-3, "{got:?} {want:?}");
    }

    #[test]
    fn a_mounted_camera_sees_what_is_ahead() {
        // Direction 0 looks along +z; its right-hand side is then -x.
        let eye = Eye::mounted(0.0, 4.0, 0.0, 0.0, 90.0, 12.0);
        let mid = eye.project([0.0, 0.6, 12.0]).unwrap();
        assert!(mid[0].abs() < 1e-3 && mid[1].abs() < 0.05, "{mid:?}");
        assert!(eye.project([-3.0, 0.6, 12.0]).unwrap()[0] > 0.0);
        assert!(eye.project([0.0, 0.6, -12.0]).is_none());
    }

    #[test]
    fn light_follows_the_clock() {
        let l = |h| light_at(h);
        assert!(l(12.0).lamps == 0.0 && l(23.0).lamps > 80.0);
        assert!(l(12.0).sky[0] > l(0.0).sky[0]);
        for h in 0..=24 {
            assert!(l(h as f32).sky.iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }
}
