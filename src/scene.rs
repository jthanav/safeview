//! Draws the moving pictures of the demo cameras, pixel by pixel.
use crate::model::{day_plan, hash64, recorded_at, EventKind};
use egui::{Color32, ColorImage};

pub struct SceneParams {
    pub scene: u8,
    pub seed: u64,
    /// Local time in seconds since 1970 (local clock read as if it were UTC).
    pub lsec: f64,
    pub pan: f32,
    pub tilt: f32,
}

type C = [f32; 3];

fn mix(a: C, b: C, t: f32) -> C {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn daylight(hour: f64) -> f32 {
    let h = hour as f32;
    if (7.0..18.0).contains(&h) {
        1.0
    } else if (5.0..7.0).contains(&h) {
        (h - 5.0) / 2.0
    } else if (18.0..20.0).contains(&h) {
        1.0 - (h - 18.0) / 2.0
    } else {
        0.0
    }
}

enum Actor {
    Person { u: f32, ground: f32, size: f32, color: C, phase: f32 },
    Car { u: f32, v: f32, w: f32, h: f32, color: C },
    Animal { u: f32, ground: f32, size: f32, color: C },
}

/// Ground line and person size for each scene.
fn person_place(scene: u8) -> (f32, f32) {
    match scene {
        0 => (0.80, 0.30),
        1 => (0.98, 0.78),
        2 => (0.82, 0.36),
        3 => (0.93, 0.56),
        _ => (0.94, 0.26),
    }
}

fn horizon(scene: u8) -> f32 {
    match scene {
        0 => 0.42,
        2 => 0.45,
        4 => 0.50,
        _ => 0.0,
    }
}

/// Whether the demo camera has a recording at this moment.
pub fn has_recording(seed: u64, scene: u8, lsec: f64) -> bool {
    let day = (lsec / 86400.0).floor() as i64;
    let plan = day_plan(seed, scene, day);
    recorded_at(&plan, lsec - day as f64 * 86400.0)
}

pub fn render(p: &SceneParams, w: usize, h: usize) -> ColorImage {
    let mut img = ColorImage::new([w, h], Color32::BLACK);
    let day = (p.lsec / 86400.0).floor() as i64;
    let sod = p.lsec - day as f64 * 86400.0;
    let plan = day_plan(p.seed, p.scene, day);
    let light = daylight(sod / 3600.0);
    let ir = light < 0.35;
    let t = sod as f32;
    let aspect = h as f32 / w as f32;

    let mut actors = Vec::new();
    for ev in &plan.events {
        let s = ev.start as f64;
        if sod >= s && sod < s + ev.dur as f64 {
            let prog = ((sod - s) / ev.dur as f64) as f32;
            let hsh = hash64(p.seed ^ ev.start as u64);
            let dir = if hsh & 1 == 0 { 1.0 } else { -1.0 };
            let along = if dir > 0.0 { prog } else { 1.0 - prog };
            let palette: [C; 5] = [
                [0.15, 0.18, 0.35],
                [0.45, 0.12, 0.12],
                [0.20, 0.32, 0.20],
                [0.25, 0.25, 0.27],
                [0.55, 0.42, 0.20],
            ];
            let color = palette[(hsh >> 8) as usize % palette.len()];
            match ev.kind {
                EventKind::Human => {
                    let (g, size) = person_place(p.scene);
                    actors.push(Actor::Person {
                        u: -0.2 + 1.4 * along,
                        ground: g,
                        size,
                        color,
                        phase: t * 7.0,
                    });
                }
                EventKind::Vehicle => {
                    let car: [C; 4] = [
                        [0.75, 0.10, 0.10],
                        [0.85, 0.85, 0.88],
                        [0.10, 0.12, 0.16],
                        [0.20, 0.35, 0.65],
                    ];
                    let (v, cw, ch) = if p.scene == 4 { (0.66, 0.30, 0.13) } else { (horizon(p.scene) + 0.045, 0.20, 0.08) };
                    actors.push(Actor::Car {
                        u: -0.35 + 1.7 * along,
                        v,
                        w: cw,
                        h: ch,
                        color: car[(hsh >> 12) as usize % 4],
                    });
                }
                _ => {
                    let (g, size) = person_place(p.scene);
                    actors.push(Actor::Animal {
                        u: -0.1 + 1.2 * along,
                        ground: g - 0.01,
                        size: size * 0.18,
                        color: [0.35, 0.25, 0.15],
                    });
                }
            }
        }
    }

    let frame = (p.lsec * 10.0) as u64;
    for y in 0..h {
        let v = y as f32 / h as f32 + p.tilt;
        for x in 0..w {
            let u = x as f32 / w as f32 + p.pan;
            let mut c = background(p.scene, u, v, t, aspect, light);
            for a in &actors {
                if let Some(ac) = actor_color(a, u, v, aspect) {
                    c = ac;
                }
            }
            let lit = 0.30 + 0.70 * light;
            c = [c[0] * lit, c[1] * lit, c[2] * lit];
            if ir {
                let l = 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
                let g = (l * 2.4 + 0.08).min(1.0);
                c = [g, g, g];
            }
            let n = (hash64(frame ^ ((y * w + x) as u64) << 20) & 0xFF) as f32 / 255.0 - 0.5;
            let k = if ir { 0.07 } else { 0.03 };
            let px = |f: f32| ((f + n * k).clamp(0.0, 1.0) * 255.0) as u8;
            img.pixels[y * w + x] = Color32::from_rgb(px(c[0]), px(c[1]), px(c[2]));
        }
    }
    img
}

fn sky(u: f32, v: f32, t: f32, hz: f32) -> C {
    let k = (v / hz.max(0.01)).clamp(0.0, 1.0);
    let mut c = mix([0.35, 0.58, 0.88], [0.78, 0.87, 0.96], k);
    let cloud = ((u * 5.0 + t * 0.004).sin() * (v * 23.0 + u * 3.0).sin()).max(0.0);
    if v < hz * 0.7 && cloud > 0.55 {
        c = mix(c, [0.97, 0.97, 0.98], (cloud - 0.55) * 2.0);
    }
    c
}

fn background(scene: u8, u: f32, v: f32, t: f32, aspect: f32, light: f32) -> C {
    match scene {
        0 => {
            let hz = 0.42;
            // House
            let roof_top = 0.14;
            if (0.02..0.60).contains(&u) {
                let mid = 0.31;
                let roof = roof_top + (u - mid).abs() * 0.45;
                if v >= roof && v < 0.27 {
                    return [0.40, 0.22, 0.18];
                }
                if (0.05..0.57).contains(&u) && v >= 0.27 && v < hz + 0.02 {
                    if (0.33..0.53).contains(&u) && v > 0.31 {
                        let line = ((v - 0.31) * 60.0).fract() < 0.12;
                        return if line { [0.60, 0.60, 0.62] } else { [0.82, 0.82, 0.84] };
                    }
                    if (0.10..0.18).contains(&u) && (0.30..0.38).contains(&v)
                        || (0.21..0.29).contains(&u) && (0.30..0.38).contains(&v)
                    {
                        let warm = 1.0 - light;
                        return mix([0.30, 0.42, 0.55], [1.0, 0.85, 0.45], warm);
                    }
                    return [0.86, 0.79, 0.66];
                }
            }
            if v < hz {
                return sky(u, v, t, hz);
            }
            if v < hz + 0.09 {
                let dash = (v - hz - 0.045).abs() < 0.004 && (u * 12.0).fract() < 0.5;
                return if dash { [0.9, 0.85, 0.4] } else { [0.36, 0.36, 0.38] };
            }
            // driveway widening toward the camera
            let k = (v - hz - 0.09) / (1.0 - hz);
            let l = 0.36 - 0.22 * k;
            let r = 0.54 + 0.36 * k;
            if u > l && u < r {
                return [0.50, 0.49, 0.47];
            }
            let blade = ((u * 180.0).sin() * (v * 140.0).cos()) * 0.04;
            [0.28 + blade, 0.47 + blade, 0.22]
        }
        1 => {
            // porch: brick wall, door, light, mat
            if v >= 0.84 {
                let k = ((u * 8.0).fract() < 0.02) as i32 as f32;
                return mix([0.62, 0.60, 0.57], [0.45, 0.44, 0.42], k);
            }
            if (0.36..0.64).contains(&u) && v >= 0.18 {
                if (0.59..0.61).contains(&u) && (0.50..0.54).contains(&v) {
                    return [0.85, 0.75, 0.35];
                }
                let panel = ((u - 0.36) / 0.28 * 2.0).fract();
                let edge = panel < 0.06 || panel > 0.94;
                return if edge { [0.25, 0.15, 0.10] } else { [0.36, 0.22, 0.14] };
            }
            if (0.70..0.76).contains(&u) && (0.30..0.40).contains(&v) {
                let glow = 1.0 - light;
                return mix([0.20, 0.20, 0.20], [1.0, 0.95, 0.7], glow);
            }
            let row = (v * 26.0).floor();
            let off = if row as i32 % 2 == 0 { 0.0 } else { 0.5 };
            let mortar = (v * 26.0).fract() < 0.10 || ((u * 9.0 + off).fract() < 0.05);
            let shade = (hash64((row as i64 as u64) << 8 ^ ((u * 9.0 + off).floor() as i64 as u64)) % 100) as f32 / 900.0;
            if mortar {
                [0.70, 0.68, 0.64]
            } else {
                [0.58 + shade, 0.27 + shade, 0.20]
            }
        }
        2 => {
            let hz = 0.45;
            // tree
            let sway = (t * 0.8).sin() * 0.01;
            let (tx, ty, tr) = (0.76 + sway, 0.22, 0.13);
            let du = (u - tx) / aspect;
            let dv = v - ty;
            if (du * du * aspect * aspect + dv * dv).sqrt() < tr && v < 0.38 {
                let leaf = ((u * 70.0).sin() * (v * 60.0).sin()) * 0.05;
                return [0.16 + leaf, 0.40 + leaf, 0.16];
            }
            if (0.745..0.775).contains(&u) && v >= 0.30 && v < hz + 0.05 {
                return [0.36, 0.25, 0.15];
            }
            // shed
            if (0.08..0.30).contains(&u) && (0.26..hz + 0.06).contains(&v) {
                let plank = ((u - 0.08) * 40.0).fract() < 0.1;
                return if plank { [0.40, 0.30, 0.22] } else { [0.55, 0.42, 0.30] };
            }
            if v < hz - 0.10 {
                return sky(u, v, t, hz);
            }
            if v < hz {
                let plank = (u * 45.0).fract() < 0.12;
                return if plank { [0.50, 0.36, 0.24] } else { [0.68, 0.52, 0.35] };
            }
            let stripe = ((v * 18.0).floor() as i32 % 2) as f32 * 0.04;
            [0.30 + stripe, 0.55 + stripe, 0.25]
        }
        3 => {
            if v >= 0.64 {
                let plank = ((v * 30.0).fract() < 0.06) || ((u * 6.0 + (v * 30.0).floor() * 0.37).fract() < 0.01);
                return if plank { [0.45, 0.30, 0.18] } else { [0.62, 0.44, 0.27] };
            }
            // window showing the sky outside
            if (0.08..0.38).contains(&u) && (0.12..0.46).contains(&v) {
                if (0.225..0.235).contains(&u) || (0.285..0.295).contains(&v) {
                    return [0.95, 0.95, 0.95];
                }
                return sky(u, v - 0.12, t, 0.34);
            }
            // sofa
            if (0.50..0.92).contains(&u) && (0.42..0.70).contains(&v) {
                if v < 0.52 {
                    return [0.30, 0.38, 0.55];
                }
                if (0.50..0.54).contains(&u) || (0.88..0.92).contains(&u) {
                    return [0.25, 0.32, 0.48];
                }
                return [0.36, 0.45, 0.63];
            }
            // lamp
            if (0.43..0.46).contains(&u) && (0.30..0.66).contains(&v) {
                return [0.20, 0.20, 0.22];
            }
            if (0.40..0.49).contains(&u) && (0.22..0.30).contains(&v) {
                return mix([0.90, 0.88, 0.80], [1.0, 0.92, 0.6], 1.0 - light);
            }
            [0.90, 0.86, 0.78]
        }
        _ => {
            let hz = 0.50;
            if v < hz {
                // skyline
                let b = (u * 7.0).floor();
                let bh = 0.12 + (hash64(b as i64 as u64 + 77) % 100) as f32 / 400.0;
                if v > hz - bh {
                    let win = ((u * 42.0).fract() < 0.45) && ((v * 40.0).fract() < 0.5);
                    let base = [0.55, 0.55 + (b as i64 % 3) as f32 * 0.04, 0.60];
                    return if win { mix([0.35, 0.45, 0.55], [1.0, 0.85, 0.5], 1.0 - light) } else { base };
                }
                return sky(u, v, t, hz);
            }
            if v < 0.56 || v >= 0.84 {
                let tile = (u * 20.0).fract() < 0.05;
                return if tile { [0.55, 0.55, 0.55] } else { [0.70, 0.70, 0.68] };
            }
            let center = (v - 0.70).abs() < 0.005 && (u * 6.0).fract() < 0.5;
            if center {
                [0.95, 0.95, 0.95]
            } else {
                [0.33, 0.33, 0.35]
            }
        }
    }
}

fn actor_color(a: &Actor, u: f32, v: f32, aspect: f32) -> Option<C> {
    match *a {
        Actor::Person { u: pu, ground, size, color, phase } => {
            let s = size;
            let hw = |k: f32| k * s * aspect;
            // head
            let hu = (u - pu) / aspect;
            let hv = v - (ground - s * 0.88);
            if (hu * hu + hv * hv).sqrt() < s * 0.085 {
                return Some([0.85, 0.66, 0.52]);
            }
            // body
            if (u - pu).abs() < hw(0.12) && v > ground - s * 0.79 && v < ground - s * 0.42 {
                return Some(color);
            }
            // legs
            if v >= ground - s * 0.42 && v < ground {
                let swing = phase.sin() * hw(0.06);
                if (u - (pu - hw(0.05) + swing)).abs() < hw(0.04) || (u - (pu + hw(0.05) - swing)).abs() < hw(0.04) {
                    return Some([0.12, 0.12, 0.16]);
                }
            }
            None
        }
        Actor::Car { u: cu, v: cv, w, h, color } => {
            let du = u - cu;
            let dv = v - cv;
            if du.abs() < w * 0.5 && dv.abs() < h * 0.5 {
                // cabin + windows
                if dv < -h * 0.05 && du.abs() > w * 0.33 {
                    return None;
                }
                if dv < -h * 0.10 && dv > -h * 0.45 && du.abs() < w * 0.30 {
                    return Some([0.55, 0.70, 0.80]);
                }
                return Some(color);
            }
            // wheels
            for wx in [-0.3f32, 0.3] {
                let ddu = (u - (cu + wx * w)) / aspect;
                let ddv = v - (cv + h * 0.5);
                if (ddu * ddu + ddv * ddv).sqrt() < h * 0.22 {
                    return Some([0.08, 0.08, 0.08]);
                }
            }
            None
        }
        Actor::Animal { u: au, ground, size, color } => {
            let du = (u - au) / (size * aspect * 1.6);
            let dv = (v - (ground - size * 0.5)) / (size * 0.5);
            if du * du + dv * dv < 1.0 {
                return Some(color);
            }
            let hu = (u - (au + size * aspect * 1.5)) / aspect;
            let hv = v - (ground - size * 0.95);
            if (hu * hu + hv * hv).sqrt() < size * 0.32 {
                return Some(color);
            }
            None
        }
    }
}
