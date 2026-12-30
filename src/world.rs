//! The "world" effect, CPU side: a low-poly island where every artist listened to is a plant.
use crate::memory::Plant;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// Beyond this the island stops growing (the most listened artists stay).
const MAX_PLANTS: usize = 400;
const SPACING: f32 = 1.08;

type V3 = [f32; 3];
fn add(a: V3, b: V3) -> V3 { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn mul(a: V3, k: f32) -> V3 { [a[0] * k, a[1] * k, a[2] * k] }
fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn norm(a: V3) -> V3 { mul(a, 1.0 / dot(a, a).sqrt().max(1e-6)) }
fn mix(a: V3, b: V3, t: f32) -> V3 { add(a, mul(sub(b, a), t.clamp(0.0, 1.0))) }
fn smooth(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vertex {
    pos: V3,
    nrm: V3,
    col: V3,
    /// sway weight, phase, plant index (-1: none), material (0 ground, 1 plant, 2 crystal, 3 water, 4 flower)
    aux: [f32; 4],
}

/// Second constant buffer of the world shaders (register b1).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct View {
    vp: [[f32; 4]; 4],
    eye: [f32; 4],   // w: island radius
    right: [f32; 4],
    up: [f32; 4],
    fwd: [f32; 4],
    sun: [f32; 4],   // w: daylight 0..1
    moon: [f32; 4],  // w: plant of the artist playing, -1 when there is none
    misc: [f32; 4],  // x: dusk 0..1
}

struct Rng(u32);
impl Rng {
    fn f(&mut self) -> f32 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 17; self.0 ^= self.0 << 5; (self.0 >> 8) as f32 / 16777216.0 }
    fn r(&mut self, a: f32, b: f32) -> f32 { a + (b - a) * self.f() }
}

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4eb2d) ^ (y as u32).wrapping_mul(0x165667b1);
    h = (h ^ (h >> 15)).wrapping_mul(0x85ebca6b);
    ((h ^ (h >> 13)) >> 8) as f32 / 16777216.0
}
fn noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (s(x - ix), s(y - iy));
    let (i, j) = (ix as i32, iy as i32);
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    l(l(hash(i, j), hash(i + 1, j), u), l(hash(i, j + 1), hash(i + 1, j + 1), u), v)
}

fn height(x: f32, z: f32, r: f32) -> f32 {
    let d = ((x * x + z * z).sqrt() + (noise(x * 0.45 + 9.0, z * 0.45) - 0.5) * 2.2) / r;
    let hill = 0.25 * r.sqrt() * smooth(3.0, 11.0, r) * noise(x * 0.16 + 40.0, z * 0.16) * (1.0 - d).max(0.0);
    (0.13 * r).min(1.3) * (1.0 - d.powi(4)).max(-1.5) + hill + 0.25 * (noise(x * 0.9, z * 0.9) - 0.5)
}

struct Mesh { v: Vec<Vertex>, col: V3, aux: [f32; 4] }
impl Mesh {
    /// Flat triangle, its normal pointing away from `from`.
    fn tri(&mut self, a: V3, b: V3, c: V3, from: V3, sway: [f32; 3]) {
        let mut n = norm(cross(sub(b, a), sub(c, a)));
        let mid = mul(add(add(a, b), c), 1.0 / 3.0);
        if dot(n, sub(mid, from)) < 0.0 { n = mul(n, -1.0); }
        for (p, s) in [(a, sway[0]), (b, sway[1]), (c, sway[2])] {
            self.v.push(Vertex { pos: p, nrm: n, col: self.col, aux: [s, self.aux[1], self.aux[2], self.aux[3]] });
        }
    }
    /// Cone frustum (top radius 0: a cone) from `a` to `b`, open at the ends.
    fn tube(&mut self, a: V3, b: V3, ra: f32, rb: f32, sides: usize, turn: f32, sway: (f32, f32)) {
        let mid = mul(add(a, b), 0.5);
        let pt = |c: V3, r: f32, i: usize| { let t = turn + i as f32 / sides as f32 * std::f32::consts::TAU; add(c, [r * t.cos(), 0.0, r * t.sin()]) };
        for i in 0..sides {
            let (p, q, s, t) = (pt(a, ra, i), pt(a, ra, i + 1), pt(b, rb, i), pt(b, rb, i + 1));
            self.tri(p, q, s, mid, [sway.0, sway.0, sway.1]);
            if rb > 0.0 { self.tri(q, t, s, mid, [sway.0, sway.1, sway.1]); }
        }
    }
    /// Uneven icosahedron: a tuft of leaves.
    fn blob(&mut self, c: V3, r: f32, flat: f32, rng: &mut Rng, sway: f32) {
        const T: f32 = 1.618034;
        const P: [V3; 12] = [[-1.0, T, 0.0], [1.0, T, 0.0], [-1.0, -T, 0.0], [1.0, -T, 0.0], [0.0, -1.0, T], [0.0, 1.0, T],
                             [0.0, -1.0, -T], [0.0, 1.0, -T], [T, 0.0, -1.0], [T, 0.0, 1.0], [-T, 0.0, -1.0], [-T, 0.0, 1.0]];
        const F: [[usize; 3]; 20] = [[0, 11, 5], [0, 5, 1], [0, 1, 7], [0, 7, 10], [0, 10, 11], [1, 5, 9], [5, 11, 4], [11, 10, 2], [10, 7, 6], [7, 1, 8],
                                     [3, 9, 4], [3, 4, 2], [3, 2, 6], [3, 6, 8], [3, 8, 9], [4, 9, 5], [2, 4, 11], [6, 2, 10], [8, 6, 7], [9, 8, 1]];
        let turn = rng.r(0.0, 6.28);
        let (sn, cs) = turn.sin_cos();
        let p: Vec<V3> = P.iter().map(|q| {
            let k = r / 1.902 * rng.r(0.82, 1.15);
            add(c, [(q[0] * cs - q[2] * sn) * k, q[1] * k * flat, (q[0] * sn + q[2] * cs) * k])
        }).collect();
        for f in F { self.tri(p[f[0]], p[f[1]], p[f[2]], c, [sway; 3]); }
    }
}

/// 0.75 for a first seedling, about 2.1 after an hour, 3 after a day of listening.
fn size(secs: f32) -> f32 { (0.75 + 0.33 * (1.0 + secs / 60.0).ln()).min(3.8) }

/// Kind of plant, from the sound of the artist compared with the others of the island.
fn species(p: &Plant, mean: V3) -> u32 {
    if p.bass + p.mid + p.treble <= 0.0 { return [0, 1, 3][(p.seed >> 5) as usize % 3]; } // not heard yet: any tree
    let d = [p.bass / mean[0].max(0.01), p.mid / mean[1].max(0.01), p.treble / mean[2].max(0.01)];
    let loud = (d[0] + d[1] + d[2]) / 3.0;
    if loud < 0.8 { 1 }                                  // calm: conifer
    else if d[0] > d[1] * 1.08 && d[0] > d[2] * 1.08 { 2 } // bass: crystals
    else if d[2] > d[1] * 1.05 { 3 }                     // bright: blossom
    else { 0 }                                           // balanced: round tree
}

pub fn radius(n: usize) -> f32 { SPACING * (n.min(MAX_PLANTS) as f32).sqrt() + 2.6 }

/// Builds the island. Plant k of the list keeps index k (Vertex::aux[2]).
pub fn build(plants: &[Plant]) -> Vec<Vertex> {
    // Too many artists: the least listened ones leave, the others keep their order.
    let mut keep: Vec<usize> = (0..plants.len()).collect();
    if keep.len() > MAX_PLANTS {
        keep.sort_by(|a, b| plants[*b].secs.total_cmp(&plants[*a].secs));
        keep.truncate(MAX_PLANTS);
        keep.sort();
    }
    let r = radius(keep.len());
    let spots: Vec<(usize, V3, f32)> = keep.iter().enumerate().map(|(i, &k)| {
        let (a, d) = (i as f32 * 2.399963, SPACING * (i as f32 + 0.35).sqrt());
        let mut rng = Rng(plants[k].seed | 1);
        for _ in 0..4 { rng.f(); }
        let (x, z) = (d * a.cos() + rng.r(-0.25, 0.25), d * a.sin() + rng.r(-0.25, 0.25));
        (k, [x, height(x, z, r) - 0.04, z], size(plants[k].secs))
    }).collect();

    let mut m = Mesh { v: Vec::new(), col: [0.0; 3], aux: [0.0, 0.0, -1.0, 0.0] };
    // Ground
    let n = ((r * 5.0) as i32).clamp(36, 110);
    let step = r * 2.5 / n as f32;
    let at = |i: i32, j: i32| -> V3 {
        let j2 = j as f32 + if i & 1 == 1 { 0.5 } else { 0.0 };
        let (x, z) = ((j2 - n as f32 / 2.0) * step, (i as f32 - n as f32 / 2.0) * step);
        [x, height(x, z, r), z]
    };
    let shade = |p: V3| spots.iter().fold(1.0f32, |s, (_, q, h)| {
        let d2 = (p[0] - q[0]).powi(2) + (p[2] - q[2]).powi(2);
        s * (1.0 - 0.5 * (-d2 / (0.03 + 0.10 * h * h)).exp())
    });
    for i in 0..n {
        for j in 0..n {
            let (a, b, c, d) = (at(i, j), at(i, j + 1), at(i + 1, j), at(i + 1, j + 1));
            for t in if i & 1 == 0 { [[a, b, c], [b, d, c]] } else { [[a, b, d], [a, d, c]] } {
                let mid = mul(add(add(t[0], t[1]), t[2]), 1.0 / 3.0);
                if t.iter().all(|p| p[1] < -0.5) { continue; }
                let g = noise(mid[0] * 0.6 + 3.0, mid[2] * 0.6);
                let grass = mix([0.20, 0.36, 0.17], [0.40, 0.50, 0.20], g);
                let up = norm(cross(sub(t[1], t[0]), sub(t[2], t[0])))[1].abs();
                let land = mix([0.40, 0.37, 0.36], grass, smooth(0.62, 0.80, up));
                m.col = mul(mix([0.78, 0.68, 0.48], land, smooth(0.14, 0.34, mid[1] + 0.12 * (g - 0.5))), shade(mid));
                m.tri(t[0], t[1], t[2], [mid[0], mid[1] - 1.0, mid[2]], [0.0; 3]);
            }
        }
    }
    // Plants
    let heard: Vec<&Plant> = plants.iter().filter(|p| p.bass + p.mid + p.treble > 0.0).collect();
    let k = 1.0 / heard.len().max(1) as f32;
    let mean = heard.iter().fold([0.0; 3], |s, p| add(s, mul([p.bass, p.mid, p.treble], k)));
    for (k, base, h) in &spots {
        let (p, h, base) = (&plants[*k], *h, *base);
        let mut rng = Rng(p.seed | 1);
        for _ in 0..8 { rng.f(); }
        m.aux = [0.0, rng.r(0.0, 6.28), *k as f32, 1.0];
        let up = |y: f32| add(base, [0.0, y, 0.0]);
        // Leaves: a natural colour drawn towards the cover's; they fade when the artist is forgotten.
        let forgotten = smooth(21.0, 120.0, p.idle_days);
        let has = p.color != [0.0; 3];
        let leaf = |natural: V3, k: f32| {
            let mx = p.color.iter().fold(0.05f32, |a, b| a.max(*b));
            let c = if has { mix(natural, mul(p.color, 0.75 / mx), k) } else { natural };
            let grey = dot(c, [0.3, 0.6, 0.1]);
            mix(c, mix([grey; 3], [0.50, 0.38, 0.24], 0.6), forgotten * 0.75)
        };
        let trunk = [0.33, 0.23, 0.17];
        let sp = species(p, mean);
        match sp {
            1 => {
                m.col = trunk;
                m.tube(base, up(h * 0.3), 0.045 * h, 0.035 * h, 5, 0.0, (0.0, 0.1));
                let c = leaf([0.13, 0.34, 0.27], 0.40);
                for i in 0..4 {
                    let f = i as f32 / 4.0;
                    m.col = mul(c, 0.85 + 0.3 * f);
                    let (y, w) = (h * (0.2 + 0.62 * f), h * 0.27 * (1.0 - 0.72 * f));
                    m.tube(up(y), up(y + h * 0.36), w, 0.0, 7, rng.r(0.0, 6.0), (f * f, (f + 0.3).powi(2)));
                }
            }
            2 => {
                m.aux[3] = 2.0;
                let c = leaf([0.40, 0.45, 0.85], 0.8);
                for i in 0..5 {
                    let main = i == 0;
                    let a = i as f32 * 1.4 + rng.r(0.0, 0.8);
                    let len = h * if main { 0.95 } else { rng.r(0.3, 0.6) };
                    let (lean, w) = (if main { 0.05 } else { 0.38 }, h * if main { 0.10 } else { 0.065 });
                    let dir = norm([a.cos() * lean, 1.0, a.sin() * lean]);
                    let b0 = add(base, mul([a.cos(), 0.0, a.sin()], if main { 0.0 } else { 0.10 * h }));
                    m.col = mul(c, rng.r(0.8, 1.15));
                    let (b1, b2) = (add(b0, mul(dir, len * 0.75)), add(b0, mul(dir, len)));
                    m.tube(b0, b1, w * 0.8, w, 6, a, (0.0, 0.0));
                    m.tube(b1, b2, w, 0.0, 6, a, (0.0, 0.0));
                }
            }
            _ => {
                m.col = if sp == 3 { [0.28, 0.19, 0.18] } else { trunk };
                let bend = [rng.r(-0.08, 0.08) * h, h * 0.55, rng.r(-0.08, 0.08) * h];
                let fork = add(base, bend);
                m.tube(base, fork, 0.055 * h, 0.03 * h, 5, 0.0, (0.0, 0.3));
                let (c, tufts) = if sp == 3 { (leaf([0.92, 0.58, 0.70], 0.45), 6) } else { (leaf([0.28, 0.50, 0.20], 0.50), 4) };
                for i in 0..tufts {
                    let a = i as f32 / (tufts - 1) as f32 * 6.28 + rng.r(-0.4, 0.4);
                    let (out, y, s) = if i == 0 { (0.0, 0.16, 0.27) } else if sp == 3 { (0.27, rng.r(-0.02, 0.1), 0.17) } else { (0.17, rng.r(-0.04, 0.08), 0.21) };
                    m.col = mul(c, rng.r(0.82, 1.12));
                    m.blob(add(fork, mul([out * a.cos(), y, out * a.sin()], h)), s * h, if sp == 3 { 0.65 } else { 0.85 }, &mut rng, 0.5 + 0.3 * y);
                }
            }
        }
        // One flower per track played (the first dozen)
        m.aux[3] = 4.0;
        m.col = if has { mix(mul(p.color, 0.9 / p.color.iter().fold(0.05f32, |a, b| a.max(*b))), [1.0; 3], 0.25) } else { [0.95, 0.92, 0.80] };
        for _ in 0..p.plays.min(12) {
            let (a, d) = (rng.r(0.0, 6.28), 0.16 + 0.22 * h + rng.r(0.0, 0.25));
            let (x, z) = (base[0] + d * a.cos(), base[2] + d * a.sin());
            let f = [x, height(x, z, r) + 0.07, z];
            m.tube(add(f, [0.0, -0.10, 0.0]), f, 0.0, 0.035, 4, a, (0.0, 0.1));
            m.tube(f, add(f, [0.0, 0.03, 0.0]), 0.035, 0.0, 4, a, (0.1, 0.1));
        }
    }
    // Sea
    let s = 400.0;
    m.col = [0.0; 3];
    m.aux = [0.0, 0.0, -1.0, 3.0];
    m.tri([-s, 0.0, -s], [s, 0.0, -s], [s, 0.0, s], [0.0, -1.0, 0.0], [0.0; 3]);
    m.tri([-s, 0.0, -s], [s, 0.0, s], [-s, 0.0, s], [0.0, -1.0, 0.0], [0.0; 3]);
    m.v
}

/// Height of the sun (sine) and its hour angle for a local time; mid-latitude, no location needed.
fn sun(hour: f32, day: f32) -> (f32, f32) {
    let decl = -0.409 * ((day + 10.0) / 365.25 * std::f32::consts::TAU).cos();
    let lat = 46.0f32.to_radians();
    let h = (hour - 13.0) / 24.0 * std::f32::consts::TAU;
    (lat.sin() * decl.sin() + lat.cos() * decl.cos() * h.cos(), h)
}

/// Camera and light of the moment. `hour`: forced time (tests).
pub fn view(time: f32, aspect: f32, plants: usize, playing: Option<usize>, distance: f32, hour: Option<f32>) -> View {
    let t = unsafe { GetLocalTime() };
    let hour = hour.unwrap_or(t.wHour as f32 + t.wMinute as f32 / 60.0 + t.wSecond as f32 / 3600.0);
    let (el, h) = sun(hour, (t.wMonth as f32 - 1.0) * 30.44 + t.wDay as f32);
    let r = radius(plants);
    let a = time * 0.012;
    let d = (r * 1.95 + 2.2) * distance * (1.45 / aspect).max(1.0);
    let eye = [d * a.cos(), d * (0.24 + 0.025 * (time * 0.05).sin()), d * a.sin()];
    let look = [0.0, 1.0 + r * 0.24, 0.0];
    let f = norm(sub(look, eye));
    let rt = norm(cross([0.0, 1.0, 0.0], f));
    let up = cross(f, rt);
    let tan = 0.40f32;
    let (sx, sy, near, far) = (1.0 / (tan * aspect), 1.0 / tan, 0.3f32, 900.0f32);
    let q = far / (far - near);
    // The sun turns with the camera's slow orbit left out: it stays in view, to the side of the island.
    let place = |el: f32, side: f32| {
        let flat = (1.0 - el * el).max(0.0).sqrt();
        let ang = (side * 0.75).clamp(-1.1, 1.1);
        let fw = norm([f[0], 0.0, f[2]]);
        add(mul(add(mul(fw, ang.cos()), mul(rt, ang.sin())), flat), [0.0, el, 0.0])
    };
    let night = if h > 0.0 { h - std::f32::consts::PI } else { h + std::f32::consts::PI };
    let v4 = |v: V3, w: f32| [v[0], v[1], v[2], w];
    View {
        vp: [[rt[0] * sx, up[0] * sy, f[0] * q, f[0]], [rt[1] * sx, up[1] * sy, f[1] * q, f[1]], [rt[2] * sx, up[2] * sy, f[2] * q, f[2]],
             [-dot(eye, rt) * sx, -dot(eye, up) * sy, -(dot(eye, f) + near) * q, -dot(eye, f)]],
        eye: v4(eye, r), right: v4(mul(rt, tan * aspect), 0.0), up: v4(mul(up, tan), 0.0), fwd: v4(f, 0.0),
        sun: v4(place(el, h), smooth(-0.12, 0.28, el)),
        moon: v4(place(0.13 + 0.07 * night.cos(), night * 0.7), playing.map_or(-1.0, |i| i as f32)),
        misc: [(-(el / 0.17).powi(2)).exp(), 0.0, 0.0, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plants_stand_on_land_and_stay_in_place() {
        for n in [1, 10, 120, 400, 900] {
            let v = build(&crate::memory::demo(n));
            assert!(v.iter().all(|v| v.pos.iter().chain(&v.nrm).all(|x| x.is_finite())));
            let low = v.iter().filter(|v| v.aux[3] == 1.0 || v.aux[3] == 2.0).map(|v| v.pos[1]).fold(9.0, f32::min);
            assert!(low > -0.05, "{n} plants: {low}");
            assert!(v.len() < 300_000, "{}", v.len());
        }
    }

    #[test]
    fn day_and_night() {
        assert!(sun(13.0, 172.0).0 > 0.85 && sun(13.0, 355.0).0 > 0.2 && sun(1.0, 172.0).0 < 0.0);
    }
}
